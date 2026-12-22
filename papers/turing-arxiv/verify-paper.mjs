#!/usr/bin/env bun
import fs from "node:fs";
import path from "node:path";

const PAPER_DIR = path.dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"));
const REQUIRED_AUTHORS = [
  "LangMatter Contributors",
  "Antigravity (Gemini Models used)",
  "DeepSeek (deepseek-v4.1-flash-1214:tee)",
  "Oh My OpenCode",
];
const FORBIDDEN_PHRASES = [
  /\bdelve\b/i,
  /\btapestry\b/i,
  /\bgroundbreaking\b/i,
  /\brevolutionary\b/i,
  /\bgame-changing\b/i,
  /\bunprecedented\b/i,
  /\bsynergy\b/i,
  /\bparadigm shift\b/i,
  /\bcutting-edge\b/i,
  /\bstate-of-the-art\b/i,
  /\bseamless(?:ly)?\b/i,
  /\bunlock(?:s|ing)? the power\b/i,
  /\b\d+(?:\.\d+)?%\s*(?:faster|speedup|reduction|improvement|higher accuracy)\b/i,
  /\b\d+(?:\.\d+)?x\s*(?:faster|speedup|improvement)\b/i,
];

const errors = [];
const warnings = [];

function readText(rel) {
  return fs.readFileSync(path.join(PAPER_DIR, rel), "utf8");
}

function collectTexFiles() {
  const mainTex = path.join(PAPER_DIR, "main.tex");
  if (!fs.existsSync(mainTex)) {
    errors.push("Missing main.tex");
    return [];
  }
  const files = ["main.tex"];
  const sectionsDir = path.join(PAPER_DIR, "sections");
  if (fs.existsSync(sectionsDir)) {
    for (const entry of fs.readdirSync(sectionsDir).sort()) {
      if (entry.endsWith(".tex")) files.push(path.join("sections", entry));
    }
  }
  return files;
}

function stripComments(tex) {
  return tex
    .split(/\r?\n/)
    .map((line) => line.replace(/(?<!\\)%.*$/, ""))
    .join("\n");
}

function checkBalancedEnvs(rel, content) {
  const clean = stripComments(content);
  const stack = [];
  const tokenRe = /\\(begin|end)\{([^}]+)\}/g;
  let m;
  while ((m = tokenRe.exec(clean)) !== null) {
    const [, kind, env] = m;
    if (kind === "begin") {
      stack.push(env);
    } else {
      const top = stack.pop();
      if (top !== env) {
        errors.push(`${rel}: mismatched \\end{${env}} (expected \\end{${top ?? "NONE"}})`);
      }
    }
  }
  if (stack.length > 0) {
    errors.push(`${rel}: unclosed \\begin environment(s): ${stack.join(", ")}`);
  }
}

function parseBibKeys(bibText) {
  const keys = new Set();
  const entryRe = /@[A-Za-z]+\s*\{\s*([^,\s]+)\s*,/g;
  let m;
  while ((m = entryRe.exec(bibText)) !== null) {
    keys.add(m[1]);
  }
  return keys;
}

function checkBibNoPlaceholderIds(bibText) {
  if (/10\.9999\/|arXiv:\d{4}\.\d{5}|todo-doi|fake-arxiv/i.test(bibText)) {
    errors.push("refs.bib: contains placeholder or suspicious fabricated DOI/arXiv ID");
  }
}

const texFiles = collectTexFiles();
const bibPath = path.join(PAPER_DIR, "refs.bib");
const mapPath = path.join(PAPER_DIR, "CLAIM_EVIDENCE_MAP.md");

if (!fs.existsSync(bibPath)) errors.push("Missing refs.bib");
if (!fs.existsSync(mapPath)) errors.push("Missing CLAIM_EVIDENCE_MAP.md");

const bibText = fs.existsSync(bibPath) ? fs.readFileSync(bibPath, "utf8") : "";
const bibKeys = parseBibKeys(bibText);
checkBibNoPlaceholderIds(bibText);

const citedKeys = new Set();
let mainText = "";

for (const rel of texFiles) {
  const raw = readText(rel);
  if (rel === "main.tex") mainText = raw;
  checkBalancedEnvs(rel, raw);
  const clean = stripComments(raw);

  // Verify \input{} targets exist
  const inputRe = /\\input\{([^}]+)\}/g;
  let im;
  while ((im = inputRe.exec(clean)) !== null) {
    const target = im[1].endsWith(".tex") ? im[1] : `${im[1]}.tex`;
    if (!fs.existsSync(path.join(PAPER_DIR, target))) {
      errors.push(`${rel}: missing \\input target ${target}`);
    }
  }

  // Verify all \cite{} keys exist in refs.bib
  const citeRe = /\\cite[a-zA-Z]*\{([^}]+)\}/g;
  let cm;
  while ((cm = citeRe.exec(clean)) !== null) {
    for (const k of cm[1].split(",").map((s) => s.trim()).filter(Boolean)) {
      citedKeys.add(k);
      if (!bibKeys.has(k)) {
        errors.push(`${rel}: missing BibTeX entry for \\cite{${k}}`);
      }
    }
  }

  // Check forbidden uncalibrated superlatives / fabricated benchmark phrases
  for (const re of FORBIDDEN_PHRASES) {
    const match = clean.match(re);
    if (match) {
      errors.push(`${rel}: forbidden hype or unverified quantitative claim "${match[0]}"`);
    }
  }

  // Check suspicious inline arXiv/DOI claims not in refs.bib
  if (/arXiv:\d{4}\.\d{4,5}/i.test(clean)) {
    errors.push(`${rel}: raw inline arXiv ID found; keep verified identifiers in refs.bib`);
  }
}

for (const author of REQUIRED_AUTHORS) {
  if (!mainText.includes(author)) {
    errors.push(`main.tex: missing exact required author "${author}"`);
  }
}

for (const key of bibKeys) {
  if (!citedKeys.has(key)) {
    warnings.push(`refs.bib: uncited entry "${key}"`);
  }
}

let verifiedCount = 0;
let pendingCount = 0;
if (fs.existsSync(mapPath)) {
  const mapText = fs.readFileSync(mapPath, "utf8");
  for (const line of mapText.split(/\r?\n/)) {
    if (!line.startsWith("|") || line.startsWith("| ---") || line.startsWith("| Claim |")) continue;
    const cols = line.split("|").map((c) => c.trim()).filter(Boolean);
    if (cols.length < 3) continue;
    const status = cols[cols.length - 1];
    if (status === "Verified") verifiedCount += 1;
    else if (status.includes("NEEDS MEASUREMENT")) pendingCount += 1;
    else errors.push(`CLAIM_EVIDENCE_MAP.md: invalid status "${status}"`);
  }
  if (verifiedCount === 0) errors.push("CLAIM_EVIDENCE_MAP.md: zero Verified rows");
}

const report = {
  paper: path.basename(PAPER_DIR),
  texFiles: texFiles.length,
  bibEntries: bibKeys.size,
  citedKeys: citedKeys.size,
  authorsVerified: REQUIRED_AUTHORS.length,
  claimsVerified: verifiedCount,
  claimsPendingMeasurement: pendingCount,
  warnings,
  errors,
  ok: errors.length === 0,
};

console.log(JSON.stringify(report, null, 2));
if (!report.ok) process.exit(1);
