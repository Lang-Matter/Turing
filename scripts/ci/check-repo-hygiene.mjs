import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = fs.realpathSync(path.resolve(__dirname, "../.."));
const STRICT = process.argv.includes("--strict") || process.argv.includes("--strict-windows-spawn");
const JSON_OUT = process.argv.includes("--json");

const SECRET_PATTERNS = [
  { name: "openrouter_key", rx: /sk-or-v1-[A-Za-z0-9]{10,}/ },
  { name: "anthropic_key", rx: /sk-ant-[A-Za-z0-9_-]{10,}/ },
  { name: "openai_project_key", rx: /sk-proj-[A-Za-z0-9_-]{10,}/ },
  { name: "google_api_key", rx: /AIza[0-9A-Za-z_-]{16,}/ },
  { name: "github_pat_classic", rx: /ghp_[A-Za-z0-9]{20,}/ },
  { name: "github_pat_fine", rx: /github_pat_[A-Za-z0-9_]{20,}/ },
  { name: "github_oauth", rx: /gho_[A-Za-z0-9]{20,}/ },
  { name: "github_app", rx: /ghs_[A-Za-z0-9]{20,}/ },
  { name: "slack_token", rx: /xox[baprs]-[A-Za-z0-9-]{10,}/ },
  { name: "jwt", rx: /eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}/ },
  { name: "aws_access_key", rx: /AKIA[0-9A-Z]{16}/ },
  { name: "private_key_pem", rx: /BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY/ },
];

// Placeholder credential literals used inside unit-test fixtures (e.g. crates/omo-core/src/util.rs
// and crates/omo-desktop/tests/combinatorial_desktop_tests.rs redaction matrix).
const SECRET_FIXTURE_ALLOWLIST = new Set([
  "sk-or-v1-1234567890",
  "sk-or-v1-abcdef1234567890xyz",
  "sk-ant-api03-1234567890abcdef",
  "sk-proj-9876543210abcdef",
  "AIzaSyA1234567890abcdef",
  "AIzaSyABCDEFGHIJK",
  "ghp_1234567890abcdefghijklmnop",
  "ghp_ABCDEFGHIJKLMNOP",
  "gho_ABCDEFGHIJKLMNOP",
  "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
]);

const BINARY_EXTENSIONS = new Set([
  ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".woff", ".woff2",
  ".ttf", ".otf", ".pdf", ".zip", ".gz", ".mp4", ".webm", ".wasm",
]);

// Expressions that must never be interpolated into a `run:` shell block (script injection).
const UNSAFE_EXPR_RX = /\$\{\{\s*(?:github\.event\.|github\.head_ref\b|inputs\.)/;

function walkFiles(dir, extFilter, skipNames = new Set(["target", "node_modules", ".git", "artifacts"])) {
  const out = [];
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isSymbolicLink()) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (skipNames.has(entry.name)) continue;
      out.push(...walkFiles(full, extFilter, skipNames));
    } else if (!extFilter || extFilter.some((e) => entry.name.endsWith(e))) {
      out.push(full);
    }
  }
  return out;
}

function rel(p) {
  return path.relative(REPO_ROOT, p).replace(/\\/g, "/");
}

// Strip Rust comments while preserving string literals and line numbers, so checks never
// match commented-out code and never truncate `https://...` inside string literals.
function stripRustComments(source) {
  let out = "";
  let state = "code";
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    const n = source[i + 1];
    if (state === "code") {
      if (c === "/" && n === "/") { state = "line"; out += "  "; i++; continue; }
      if (c === "/" && n === "*") { state = "block"; out += "  "; i++; continue; }
      if (c === '"') { state = "string"; out += c; continue; }
      if (c === "'") {
        const m = source.slice(i).match(/^'(?:\\.|[^'\\\n])'/);
        if (m) { out += m[0]; i += m[0].length - 1; continue; }
      }
      out += c;
      continue;
    }
    if (state === "line") {
      if (c === "\n") { state = "code"; out += "\n"; } else { out += " "; }
      continue;
    }
    if (state === "block") {
      if (c === "*" && n === "/") { state = "code"; out += "  "; i++; continue; }
      out += c === "\n" ? "\n" : " ";
      continue;
    }
    if (state === "string") {
      out += c;
      if (c === "\\") {
        if (i + 1 < source.length) { out += source[i + 1]; i++; }
      } else if (c === '"') {
        state = "code";
      }
    }
  }
  return out;
}

function listTrackedFiles() {
  try {
    const raw = execFileSync("git", ["ls-files", "-z"], {
      cwd: REPO_ROOT,
      encoding: "buffer",
      maxBuffer: 64 * 1024 * 1024,
    });
    return raw
      .toString("utf8")
      .split("\0")
      .filter(Boolean)
      .map((p) => path.join(REPO_ROOT, p));
  } catch (err) {
    if (STRICT) {
      throw new Error(`git ls-files failed in strict mode; refusing to fall back to filesystem walk: ${err instanceof Error ? err.message : String(err)}`);
    }
    return walkFiles(REPO_ROOT);
  }
}

function findMatchingBrace(source, openIndex) {
  let depth = 0;
  let state = "code";
  for (let i = openIndex; i < source.length; i++) {
    const c = source[i];
    if (state === "string") {
      if (c === "\\") i++;
      else if (c === '"') state = "code";
      continue;
    }
    if (c === '"') { state = "string"; continue; }
    if (c === "{") depth++;
    else if (c === "}") {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

// Count tests generated by local macros that expand to `#[test] fn ...` (e.g. table_tests!,
// routing_table!). Those entries have no literal `#[test]` line for the line scanner to see.
function countMacroExpandedTests(code) {
  let count = 0;
  const testMacros = new Set();
  const defRx = /macro_rules!\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{/g;
  let m;
  while ((m = defRx.exec(code))) {
    const open = code.indexOf("{", m.index);
    const close = findMatchingBrace(code, open);
    if (close === -1) continue;
    const body = code.slice(open, close + 1);
    if (/#\[test\]/.test(body)) testMacros.add(m[1]);
    defRx.lastIndex = close + 1;
  }
  for (const name of testMacros) {
    const invRx = new RegExp(`\\b${name}!\\s*\\{`, "g");
    let inv;
    while ((inv = invRx.exec(code))) {
      const open = invRx.lastIndex - 1;
      const close = findMatchingBrace(code, open);
      if (close === -1) continue;
      const body = code.slice(open + 1, close);
      const fns = body.match(/\bfn\s+[A-Za-z_][A-Za-z0-9_]*\s*\(/g) || [];
      count += fns.length;
      invRx.lastIndex = close + 1;
    }
  }
  return count;
}

function auditWorkflows() {
  const wfDir = path.join(REPO_ROOT, ".github", "workflows");
  const files = walkFiles(wfDir, [".yml", ".yaml"]);
  const results = [];
  const failures = [];

  if (files.length === 0) {
    failures.push("No workflow files found under .github/workflows/");
  }

  for (const file of files) {
    const content = fs.readFileSync(file, "utf8");
    const lines = content.split(/\r?\n/);

    const hasTopLevelEmptyPerms = /^permissions:\s*\{\s*\}\s*$/m.test(content);
    const jobReadPermMatches = content.match(/^\s{4}permissions:\s*\r?\n\s{6}contents:\s*read\b/gm) || [];
    const writeGrants = content.match(/^\s+[a-z-]+:\s*write\b/gm) || [];
    const hasWriteAll = /permissions:\s*write-all/i.test(content) || writeGrants.length > 0;
    const hasConcurrency = /^concurrency:\s*/m.test(content);

    // Count top-level job definitions under `jobs:` and verify timeout-minutes on each
    const jobsMatch = content.match(/^jobs:\s*\r?\n([\s\S]*)/m);
    let jobCount = 0;
    let timeoutCount = 0;
    if (jobsMatch) {
      for (const l of jobsMatch[1].split(/\r?\n/)) {
        if (/^\s{2}[a-zA-Z0-9_-]+:\s*$/.test(l)) jobCount += 1;
        if (/^\s{4}timeout-minutes:\s*\d+/.test(l)) timeoutCount += 1;
      }
    }
    const hasJobReadPerms = jobCount > 0 && jobReadPermMatches.length >= jobCount;

    // Validate all non-local action references are pinned to a full 40-char commit SHA
    const unpinnedUses = [];
    for (let i = 0; i < lines.length; i++) {
      const m = lines[i].match(/^\s*(?:-\s*)?uses:\s*([^\s#]+)/);
      if (m) {
        const ref = m[1];
        if (!ref.startsWith("./") && !/^[^@]+@[0-9a-f]{40}$/.test(ref)) {
          unpinnedUses.push(`${rel(file)}:${i + 1} (${ref})`);
        }
      }
    }

    // Check unsafe ${{ github.event.* }}/head_ref/inputs.* interpolation inside run: blocks
    // (both inline `run:` and YAML list-item `- run:` forms)
    const eventInjections = [];
    let inRunBlock = false;
    let runIndent = 0;
    for (let i = 0; i < lines.length; i++) {
      const l = lines[i];
      const runInline = l.match(/^(\s*(?:-\s+)?)run:\s*(.*)$/);
      if (runInline) {
        const indent = runInline[1].length;
        const rest = runInline[2].trim();
        if (rest.startsWith("|") || rest.startsWith(">")) {
          inRunBlock = true;
          runIndent = indent;
        } else if (UNSAFE_EXPR_RX.test(rest)) {
          eventInjections.push(`${rel(file)}:${i + 1}`);
        }
        continue;
      }
      if (inRunBlock) {
        const trimmed = l.trim();
        if (trimmed && l.search(/\S/) <= runIndent) {
          inRunBlock = false;
        } else if (UNSAFE_EXPR_RX.test(l)) {
          eventInjections.push(`${rel(file)}:${i + 1}`);
        }
      }
    }

    // pull_request_target runs with base-repo secrets/permissions and is forbidden unless audited.
    const pullRequestTargetLines = [];
    for (let i = 0; i < lines.length; i++) {
      const trimmed = lines[i].trim();
      if (!trimmed.startsWith("#") && /\bpull_request_target\b/.test(trimmed)) {
        pullRequestTargetLines.push(`${rel(file)}:${i + 1}`);
      }
    }

    if (hasWriteAll || (!hasTopLevelEmptyPerms && !/^\s*permissions:/m.test(content))) {
      failures.push(`${rel(file)}: missing least-privilege permissions block or contains write grant`);
    }
    if (!hasTopLevelEmptyPerms || !hasJobReadPerms) {
      failures.push(`${rel(file)}: require top-level 'permissions: {}' and job-level 'contents: read' on all ${jobCount} job(s) (${jobReadPermMatches.length}/${jobCount})`);
    }
    if (unpinnedUses.length > 0) {
      failures.push(`${rel(file)}: unpinned action uses ref (${unpinnedUses.join(", ")})`);
    }
    if (jobCount === 0 || timeoutCount < jobCount) {
      failures.push(`${rel(file)}: every job must declare timeout-minutes (${timeoutCount}/${jobCount})`);
    }
    if (!hasConcurrency) {
      failures.push(`${rel(file)}: missing concurrency cancel-in-progress guard`);
    }
    if (eventInjections.length > 0) {
      failures.push(`${rel(file)}: unsafe expression interpolation in run block (${eventInjections.join(", ")})`);
    }
    if (pullRequestTargetLines.length > 0) {
      failures.push(`${rel(file)}: forbidden pull_request_target trigger (${pullRequestTargetLines.join(", ")})`);
    }

    results.push({
      file: rel(file),
      hasTopLevelEmptyPerms,
      hasJobReadPerms,
      jobReadPermCount: jobReadPermMatches.length,
      writeGrantsCount: writeGrants.length,
      unpinnedUses,
      hasWriteAll,
      hasConcurrency,
      jobCount,
      timeoutCount,
      eventInjections,
      pullRequestTargetLines,
    });
  }

  return { files: results, failures };
}

function scanScopedSecrets() {
  const hits = [];
  for (const file of listTrackedFiles()) {
    const name = path.basename(file);
    const relPath = rel(file);
    if (name === "package-lock.json") continue;
    if (relPath === "scripts/ci/check-repo-hygiene.mjs") continue;
    if (BINARY_EXTENSIONS.has(path.extname(name).toLowerCase())) continue;
    let stat;
    try {
      stat = fs.statSync(file);
    } catch {
      continue;
    }
    if (!stat.isFile() || stat.size > 2 * 1024 * 1024) continue;
    const content = fs.readFileSync(file, "utf8");
    for (const p of SECRET_PATTERNS) {
      const rx = new RegExp(p.rx.source, p.rx.flags.includes("g") ? p.rx.flags : `${p.rx.flags}g`);
      for (const match of content.matchAll(rx)) {
        if (SECRET_FIXTURE_ALLOWLIST.has(match[0])) continue;
        const line = content.slice(0, match.index).split(/\r?\n/).length;
        hits.push({ file: relPath, line, pattern: p.name });
      }
    }
  }
  return hits;
}

function auditRustSpawnsAndTests() {
  const cratesDir = path.join(REPO_ROOT, "crates");
  const rsFiles = walkFiles(cratesDir, [".rs"]);

  const sites = [];
  let totalRustTests = 0;
  let macroRustTests = 0;
  const testsByCrate = {};

  for (const file of rsFiles) {
    const content = fs.readFileSync(file, "utf8");
    const stripped = stripRustComments(content);
    const lines = stripped.split(/\r?\n/);
    const crateMatch = rel(file).match(/^crates\/([^/]+)\//);
    const crateName = crateMatch ? crateMatch[1] : "unknown";

    let pendingCfgTest = false;
    let inCfgTest = false;
    let cfgTestBraceDepth = 0;

    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      const codeOnly = line;

      if (/^\s*#\[cfg\(test\)\]/.test(codeOnly)) {
        pendingCfgTest = true;
      }
      if (pendingCfgTest || inCfgTest) {
        for (const ch of codeOnly) {
          if (ch === "{") {
            if (pendingCfgTest) {
              inCfgTest = true;
              pendingCfgTest = false;
            }
            cfgTestBraceDepth += 1;
          } else if (ch === "}" && inCfgTest) {
            cfgTestBraceDepth -= 1;
            if (cfgTestBraceDepth <= 0) {
              inCfgTest = false;
              cfgTestBraceDepth = 0;
            }
          }
        }
      }

      if (/^\s*#\[test\]/.test(codeOnly)) {
        totalRustTests += 1;
        testsByCrate[crateName] = (testsByCrate[crateName] || 0) + 1;
      }

      if (/(?:std::process::)?Command::new\s*\(/.test(codeOnly)) {
        const windowSlice = lines
          .slice(i, Math.min(lines.length, i + 18))
          .join("\n");
        const hasCreateNoWindow =
          /CREATE_NO_WINDOW|0x0800_?0000|creation_flags\s*\(/.test(windowSlice) ||
          (/apply_no_window\s*\(/.test(windowSlice) &&
            /fn\s+apply_no_window[\s\S]*?(?:CREATE_NO_WINDOW|0x0800_?0000)/.test(stripped));
        const isTestFile = rel(file).includes("/tests/") || inCfgTest;
        sites.push({
          file: rel(file),
          line: i + 1,
          snippet: codeOnly.trim(),
          isTestFile,
          hasCreateNoWindow,
        });
      }
    }

    const expanded = countMacroExpandedTests(stripped);
    if (expanded > 0) {
      totalRustTests += expanded;
      testsByCrate[crateName] = (testsByCrate[crateName] || 0) + expanded;
      macroRustTests += expanded;
    }
  }

  const prodSites = sites.filter((s) => !s.isTestFile);
  const missingCreateNoWindow = prodSites.filter((s) => !s.hasCreateNoWindow);
  const guarded = prodSites.length - missingCreateNoWindow.length;

  return {
    rustFileCount: rsFiles.length,
    totalRustTests,
    macroRustTests,
    testsByCrate,
    windowsSpawn: {
      guarded,
      unguarded: missingCreateNoWindow.length,
      total: prodSites.length,
      sites: prodSites,
    },
    missingCreateNoWindow,
  };
}

function auditLoggingHygiene() {
  const loggingPath = path.join(REPO_ROOT, "crates", "omo-core", "src", "logging.rs");
  const appPath = path.join(REPO_ROOT, "crates", "omo-agent", "src", "app.rs");
  const findings = [];

  if (!fs.existsSync(loggingPath)) {
    return { exists: false, hasSecretRedactorInLogging: false, findings: [{ id: "OBS-LOG-MISSING", severity: "blocker", file: "crates/omo-core/src/logging.rs", detail: "missing" }] };
  }
  const loggingSrc = fs.readFileSync(loggingPath, "utf8");
  const loggingCode = stripRustComments(loggingSrc);
  const hasSecretRedactorInLogging =
    /\b(?:redact_secrets|redact_json_value)\s*\(/.test(loggingCode);
  if (!hasSecretRedactorInLogging) {
    findings.push({
      id: "OBS-LOG-NO-REDACTION",
      severity: "major",
      file: "crates/omo-core/src/logging.rs",
      detail: "logging::log() writes raw msg strings to ring buffer and omo.log without token/secret redaction",
    });
  }

  if (fs.existsSync(appPath)) {
    const appSrc = fs.readFileSync(appPath, "utf8");
    const appCode = stripRustComments(appSrc);
    const bugTranscriptIdx = appCode.indexOf("Recent transcript (redacted)");
    if (bugTranscriptIdx !== -1) {
      const snippet = appCode.slice(bugTranscriptIdx, bugTranscriptIdx + 400);
      if (!/\b(?:redact_secrets|redact_json_value)\s*\(/.test(snippet)) {
        findings.push({
          id: "OBS-BUG-REPORT-UNREDACTED",
          severity: "major",
          file: "crates/omo-agent/src/app.rs",
          detail: "/bug report prints 'Recent transcript (redacted)' header without calling redact_secrets()",
        });
      }
    }
  }

  return { exists: true, hasSecretRedactorInLogging, findings };
}

function auditIconParity() {
  const iconsPath = path.join(REPO_ROOT, "crates", "omo-desktop", "assets", "icons.json");
  const previewPath = path.join(REPO_ROOT, "docs", "ui-review", "preview", "index.html");
  if (!fs.existsSync(iconsPath) || !fs.existsSync(previewPath)) {
    return { ok: false, failures: ["Missing icons.json or preview/index.html"], puzzle: null };
  }
  const icons = JSON.parse(fs.readFileSync(iconsPath, "utf8"));
  const previewHtml = fs.readFileSync(previewPath, "utf8");
  const match = previewHtml.match(/const ICONS = (\{[\s\S]*?\});\r?\n/);
  const previewIcons = match ? JSON.parse(match[1]) : {};
  const jsonNames = Object.keys(icons);
  const previewNames = Object.keys(previewIcons);
  const failures = [];
  const bodyDrift = [];
  const norm = (s) => (s || "").replace(/\s+/g, " ").trim();

  // Validate every canonical icon entry (not just puzzle).
  for (const name of jsonNames) {
    const entry = icons[name];
    if (typeof entry.viewBox !== "string" || typeof entry.body !== "string") {
      failures.push(`icons.json '${name}' missing viewBox/body`);
    }
  }
  // The static preview is a subset mock surface: every preview icon must exist in the
  // canonical catalog with the same viewBox, and every preview glyph reference must resolve.
  for (const name of previewNames) {
    const entry = icons[name];
    const preview = previewIcons[name];
    if (!entry) {
      failures.push(`icons.json missing preview icon '${name}'`);
      continue;
    }
    if (preview.vb !== entry.viewBox) {
      failures.push(`preview/index.html ICONS.${name} viewBox drift (${preview.vb} != ${entry.viewBox})`);
    }
    if (norm(entry.body) !== norm(preview.body)) {
      bodyDrift.push(name);
    }
  }
  for (const match of previewHtml.matchAll(/data-i="([^"]+)"/g)) {
    const ref = match[1];
    if (!/^[A-Za-z0-9_-]+$/.test(ref)) continue; // skip runtime template placeholders
    if (!previewIcons[ref]) {
      failures.push(`preview/index.html references missing ICONS.${ref}`);
    }
  }
  const jsonPuzzle = icons.puzzle;
  const htmlPuzzle = previewIcons.puzzle;
  const parityMatches = Boolean(
    jsonPuzzle && htmlPuzzle && jsonPuzzle.viewBox === htmlPuzzle.vb && norm(jsonPuzzle.body) === norm(htmlPuzzle.body)
  );
  const d = ((jsonPuzzle?.body || "").match(/d="([^"]+)"/) || [])[1] || "";
  const cmds = d.match(/[A-Za-z]/g) || [];
  const bezierCount = cmds.filter((c) => "CcQqSs".includes(c)).length;
  const arcCount = cmds.filter((c) => "Aa".includes(c)).length;
  const orthoCount = cmds.filter((c) => "HhVvLl".includes(c)).length;

  return {
    ok: failures.length === 0,
    failures,
    iconsCompared: jsonNames.length,
    previewIconsCompared: previewNames.length,
    previewBodyDrift: bodyDrift,
    puzzle: {
      viewBox: jsonPuzzle?.viewBox || null,
      parityMatches,
      bezierCount,
      arcCount,
      orthoCount,
      hasSmoothBezierJigsaw: bezierCount >= 4,
    },
  };
}

function main() {
  const workflows = auditWorkflows();
  const secretHits = scanScopedSecrets();
  const rust = auditRustSpawnsAndTests();
  const logging = auditLoggingHygiene();
  const iconParity = auditIconParity();

  const hardFailures = [...workflows.failures, ...iconParity.failures];
  for (const hit of secretHits) {
    hardFailures.push(`Hardcoded secret (${hit.pattern}) in ${hit.file}`);
  }
  if (rust.totalRustTests < 500) {
    hardFailures.push(
      `Rust test count ${rust.totalRustTests} (including macro-expanded) below expected baseline (>= 500)`
    );
  }
  if (!logging.exists) {
    hardFailures.push("crates/omo-core/src/logging.rs not found");
  }
  if (STRICT && rust.windowsSpawn.unguarded > 0) {
    hardFailures.push(`${rust.windowsSpawn.unguarded} production Command::new site(s) missing CREATE_NO_WINDOW`);
  }
  if (STRICT && logging.findings.length > 0) {
    hardFailures.push(`${logging.findings.length} unredacted logging/report finding(s)`);
  }

  const wfScore = workflows.failures.length === 0 && secretHits.length === 0 ? 100 : 0;
  const iconScore = iconParity.ok ? 100 : 0;
  const spawnScore = rust.windowsSpawn.total > 0
    ? Number(((rust.windowsSpawn.guarded / rust.windowsSpawn.total) * 100).toFixed(2))
    : 100;
  const loggingScore = logging.findings.length === 0 ? 100 : 0;
  const score0to100 = Number(
    (wfScore * 0.4 + iconScore * 0.3 + spawnScore * 0.15 + loggingScore * 0.15).toFixed(2)
  );
  const digest = crypto
    .createHash("sha256")
    .update(
      JSON.stringify({
        wfFailures: workflows.failures,
        secretHits,
        totalRustTests: rust.totalRustTests,
        windowsSpawn: { guarded: rust.windowsSpawn.guarded, unguarded: rust.windowsSpawn.unguarded, total: rust.windowsSpawn.total },
        loggingFindings: logging.findings.map((f) => f.id).sort(),
        iconParity: iconParity.puzzle,
      })
    )
    .digest("hex");

  const scorecard = {
    schema: "omo-eval-scorecard/v1",
    alignedWith: [
      "Agentic-Resources/moore-automata-evals",
      "langmatter/antigravity-orchestrator-backlog-plugin",
      "Agentic-Resources/oh-my-openagent-pi@234637d",
    ],
    score_0_100: score0to100,
    score_0_10: Number((score0to100 / 10).toFixed(2)),
    deterministic_digest: digest,
    dimensions: {
      workflow_security: wfScore,
      icon_parity: iconScore,
      windows_spawn_hygiene: spawnScore,
      logging_redaction_hygiene: loggingScore,
    },
    gate_passed: hardFailures.length === 0,
  };

  const report = {
    generatedAt: new Date().toISOString(),
    strictMode: STRICT,
    workflows,
    secretHits,
    rust: {
      rustFileCount: rust.rustFileCount,
      totalRustTests: rust.totalRustTests,
      macroRustTests: rust.macroRustTests,
      testsByCrate: rust.testsByCrate,
      windowsSpawn: rust.windowsSpawn,
    },
    logging,
    iconParity,
    scorecard,
    hardFailures,
  };

  if (process.env.HYGIENE_REPORT_PATH) {
    const outPath = path.resolve(process.env.HYGIENE_REPORT_PATH);
    fs.mkdirSync(path.dirname(outPath), { recursive: true });
    fs.writeFileSync(outPath, JSON.stringify(report, null, 2) + "\n", "utf8");
  }

  if (JSON_OUT) {
    console.log(JSON.stringify(report, null, 2));
  } else {
    console.log("=== Repo Hygiene & Observability Audit ===");
    console.log(`Workflows audited: ${workflows.files.length} (secretHits=${secretHits.length})`);
    console.log(
      `Rust tests discovered (#[test] + macro-expanded=${rust.macroRustTests}): ${rust.totalRustTests} (${JSON.stringify(rust.testsByCrate)})`
    );
    console.log(
      `Windows CREATE_NO_WINDOW coverage: ${rust.windowsSpawn.guarded}/${rust.windowsSpawn.total} production Command::new sites guarded`
    );
    for (const miss of rust.missingCreateNoWindow) {
      console.log(`  [WARN] unguarded Command::new -> ${miss.file}:${miss.line} (${miss.snippet})`);
    }
    for (const f of logging.findings) {
      console.log(`  [OBS] ${f.id} (${f.severity}) -> ${f.file}: ${f.detail}`);
    }
    if (iconParity.puzzle) {
      console.log(
        `Icon parity: ${iconParity.iconsCompared} canonical icons validated, ${iconParity.previewIconsCompared} preview icons checked, ` +
          `match=${iconParity.ok} previewBodyDrift=${iconParity.previewBodyDrift.length} ` +
          `puzzle: match=${iconParity.puzzle.parityMatches} viewBox=${iconParity.puzzle.viewBox} ` +
          `bezier=${iconParity.puzzle.bezierCount} arcs=${iconParity.puzzle.arcCount} ortho=${iconParity.puzzle.orthoCount}`
      );
    }
    console.log(`Scorecard: ${scorecard.score_0_100}/100 (${scorecard.score_0_10}/10) digest=${digest.slice(0, 16)}`);
  }

  if (hardFailures.length > 0) {
    if (!JSON_OUT) {
      console.error("Hygiene check FAILED:");
      for (const err of hardFailures) console.error(`  - ${err}`);
    }
    process.exit(1);
  }
  if (!JSON_OUT) {
    console.log("Repo hygiene check PASSED (0 hard failures).");
  }
}

main();
