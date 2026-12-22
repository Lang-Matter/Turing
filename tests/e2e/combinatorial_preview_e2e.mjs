import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = fs.realpathSync(path.resolve(__dirname, "../.."));
const PREVIEW_PATH = "/docs/ui-review/preview/index.html";
const ICONS_JSON_PATH = path.join(REPO_ROOT, "crates", "omo-desktop", "assets", "icons.json");
const PREVIEW_FILE_PATH = path.join(REPO_ROOT, "docs", "ui-review", "preview", "index.html");

const SHOTS_DIR = process.env.SHOTS_DIR
  ? path.resolve(process.env.SHOTS_DIR)
  : path.join(__dirname, "artifacts", "shots");
const REPORT_PATH = process.env.REPORT_PATH
  ? path.resolve(process.env.REPORT_PATH)
  : path.join(__dirname, "artifacts", "e2e-report.json");
const RECORD_VIDEO = process.argv.includes("--record-video") || process.env.RECORD_VIDEO === "1";
const VIDEOS_DIR = process.env.VIDEOS_DIR
  ? path.resolve(process.env.VIDEOS_DIR)
  : path.join(__dirname, "artifacts", "videos");

const THEMES = ["light", "dark"];
const VIEWPORTS = [
  { name: "390x844", width: 390, height: 844 },
  { name: "800x600", width: 800, height: 600 },
  { name: "960x720", width: 960, height: 720 },
  { name: "1024x768", width: 1024, height: 768 },
  { name: "1280x800", width: 1280, height: 800 },
  { name: "1440x900", width: 1440, height: 900 },
  { name: "1920x1080", width: 1920, height: 1080 },
];
const STATES = [
  { name: "default", query: "state=default" },
  { name: "empty", query: "state=empty" },
  { name: "threads-collapsed", query: "state=threads-collapsed" },
  { name: "threads-expanded", query: "state=threads-expanded" },
  { name: "replying", query: "state=replying" },
  { name: "streaming", query: "state=streaming" },
  { name: "running", query: "state=running" },
  { name: "tab-overflow", query: "state=tab-overflow" },
  { name: "slash", query: "state=slash" },
  { name: "goal", query: "state=goal" },
  { name: "error", query: "state=error" },
  { name: "confirm", query: "state=confirm" },
  { name: "search", query: "state=search" },
  { name: "inspector-plugins", query: "state=inspector-plugins" },
  { name: "empty-slash", query: "empty=1&state=slash" },
  { name: "empty-confirm", query: "empty=1&state=confirm" },
];

const HARNESS_LETTER_MAP = {
  "harness-google": "G",
  "harness-anthropic": "A",
  "harness-codex": "C",
  "harness-opencode": "O",
  "harness-moore": "M",
};

const SCREENSHOT_TARGETS = new Map([
  ["light|1440x900|default", "team3-light-1440x900.png"],
  ["dark|1440x900|default", "team3-dark-1440x900.png"],
  ["light|1280x800|default", "team3-light-1280x800.png"],
  ["light|390x844|default", "team3-narrow-390x844.png"],
  ["light|1280x800|slash", "team3-slash-1280x800.png"],
  ["light|1280x800|confirm", "team3-confirm-1280x800.png"],
  ["light|1280x800|error", "team3-error-1280x800.png"],
  ["dark|1920x1080|streaming", "team3-streaming-1920x1080.png"],
  ["light|1280x800|goal", "team3-goal-1280x800.png"],
  ["light|1024x768|empty", "team3-empty-1024x768.png"],
  ["light|1440x900|tab-overflow", "d18-tab-overflow-1440x900.png"],
  ["light|1440x900|replying", "d18-replying-1440x900.png"],
  ["light|1280x800|inspector-plugins", "d18-plugins-1280x800.png"],
  ["dark|1440x900|search", "d18-search-dark-1440x900.png"],
  ["light|390x844|tab-overflow", "d18-tab-overflow-390x844.png"],
  ["dark|1280x800|threads-collapsed", "d18-collapsed-dark-1280x800.png"],
  ["dark|1280x800|default", "d18-dark-1280x800.png"],
  ["dark|390x844|default", "d18-dark-390x844.png"],
  ["light|800x600|default", "d18-light-800x600.png"],
  ["light|960x720|default", "d18-light-960x720.png"],
]);

const MIME_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ttf": "font/ttf",
  ".woff2": "font/woff2",
};

async function loadPlaywright() {
  const nodePathDirs = (process.env.NODE_PATH || "").split(path.delimiter).filter(Boolean);
  const candidates = [
    process.env.PLAYWRIGHT_CORE_PATH,
    path.join(__dirname, "node_modules", "playwright-core", "index.mjs"),
    path.join(__dirname, "node_modules", "playwright-core", "index.js"),
    ...nodePathDirs.flatMap((dir) => [
      path.join(dir, "playwright-core", "index.mjs"),
      path.join(dir, "playwright-core", "index.js"),
    ]),
  ].filter(Boolean);

  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      const mod = await import(pathToFileURL(candidate).href);
      return mod.default ?? mod;
    }
  }

  const req = createRequire(import.meta.url);
  return req("playwright-core");
}

function resolveExecutablePath() {
  if (process.env.USE_PLAYWRIGHT_BUNDLED === "1") {
    return undefined;
  }
  const candidates = [
    process.env.CHROME_PATH,
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ].filter(Boolean);

  for (const p of candidates) {
    if (fs.existsSync(p)) {
      return p;
    }
  }
  return undefined;
}

function startStaticServer() {
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      try {
        const rawUrl = (req.url || "/").split("?")[0];
        const decoded = decodeURIComponent(rawUrl);
        if (decoded === "/favicon.ico") {
          res.writeHead(204);
          res.end();
          return;
        }
        const relPath = decoded === "/" ? PREVIEW_PATH.slice(1) : decoded.replace(/^\/+/, "");
        const absPath = path.resolve(REPO_ROOT, relPath);
        if (!absPath.startsWith(REPO_ROOT + path.sep) && absPath !== REPO_ROOT) {
          res.writeHead(403);
          res.end("Forbidden");
          return;
        }
        if (!fs.existsSync(absPath)) {
          res.writeHead(404);
          res.end("Not found");
          return;
        }
        const realPath = fs.realpathSync(absPath);
        if (realPath !== REPO_ROOT && !realPath.startsWith(REPO_ROOT + path.sep)) {
          res.writeHead(403);
          res.end("Forbidden");
          return;
        }
        const stat = fs.statSync(realPath);
        if (stat.isDirectory()) {
          res.writeHead(404);
          res.end("Not found");
          return;
        }
        const ext = path.extname(realPath).toLowerCase();
        const cache = ext === ".ttf" || ext === ".woff2" ? "public, max-age=300" : "no-cache";
        res.writeHead(200, {
          "Content-Type": MIME_TYPES[ext] || "application/octet-stream",
          "Content-Length": stat.size,
          "Cache-Control": cache,
        });
        fs.createReadStream(realPath).pipe(res);
      } catch (err) {
        res.writeHead(500);
        res.end(String(err));
      }
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({ server, port: addr.port });
    });
  });
}

function percentile(values, p) {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil((p / 100) * sorted.length) - 1));
  return Number(sorted[idx].toFixed(2));
}

function extractPreviewIcons(htmlText) {
  const match = htmlText.match(/const ICONS = (\{[\s\S]*?\});\r?\n/);
  if (!match) return {};
  return JSON.parse(match[1]);
}

function analyzeSvgPathGeometry(d) {
  const cmds = (d || "").match(/[A-Za-z]/g) || [];
  const counts = {};
  for (const c of cmds) counts[c] = (counts[c] || 0) + 1;
  const bezierCurves = (counts.C || 0) + (counts.c || 0) + (counts.Q || 0) + (counts.q || 0) + (counts.S || 0) + (counts.s || 0);
  const arcs = (counts.A || 0) + (counts.a || 0);
  const orthogonalSegments = (counts.H || 0) + (counts.h || 0) + (counts.V || 0) + (counts.v || 0) + (counts.L || 0) + (counts.l || 0);
  return {
    totalCommands: cmds.length,
    bezierCurves,
    arcs,
    orthogonalSegments,
    hasSmoothBezierJigsaw: bezierCurves >= 4,
  };
}

function buildUrl(port, theme, stateQuery) {
  const params = [`theme=${encodeURIComponent(theme)}`];
  if (stateQuery) params.push(stateQuery);
  return `http://127.0.0.1:${port}${PREVIEW_PATH}?${params.join("&")}`;
}

async function attachLoopbackOnlyRoute(ctx) {
  await ctx.route("**/*", (route) => {
    const urlStr = route.request().url();
    if (urlStr.startsWith("data:") || urlStr.startsWith("blob:")) {
      return route.continue();
    }
    try {
      const u = new URL(urlStr);
      if (u.hostname === "127.0.0.1" || u.hostname === "localhost" || u.hostname === "::1") {
        return route.continue();
      }
    } catch {
      // fall through to abort
    }
    return route.abort("blockedbyclient");
  });
}

async function recordWalkthroughVideo(browser, port) {
  fs.mkdirSync(VIDEOS_DIR, { recursive: true });
  const vCtx = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    recordVideo: { dir: VIDEOS_DIR, size: { width: 1280, height: 800 } },
  });
  let videoHandle;

  try {
    await attachLoopbackOnlyRoute(vCtx);
    const vPage = await vCtx.newPage();
    videoHandle = vPage.video();

    const scenes = [
      ["light", ""],
      ["dark", ""],
      ["light", "state=goal"],
      ["light", "state=running"],
      ["dark", "state=streaming"],
      ["light", "state=slash"],
      ["light", "state=confirm"],
      ["light", "state=error"],
      ["light", "empty=1"],
      ["light", ""],
    ];

    for (let i = 0; i < scenes.length; i++) {
      const [theme, query] = scenes[i];
      await vPage.goto(buildUrl(port, theme, query), { waitUntil: "networkidle" });
      await vPage.evaluate(async () => {
        if (document.fonts && document.fonts.ready) await document.fonts.ready;
      });
      if (i === scenes.length - 1) {
        // Highlight Plugins puzzle icon and Moore Automaton right panel for final inspection frame
        await vPage.evaluate(() => {
          const puzzlePill = document.querySelector('.rhead .pill[title="Plugins"]');
          const rightCard = document.querySelector(".rightcard");
          if (puzzlePill) {
            puzzlePill.style.outline = "2px solid #3b5cf6";
            puzzlePill.style.outlineOffset = "2px";
          }
          if (rightCard) {
            rightCard.style.boxShadow = "inset 0 0 0 2px rgba(59, 92, 246, 0.35)";
          }
        });
      }
      await vPage.waitForTimeout(550);
    }
  } finally {
    await vCtx.close();
  }

  const rawVideoPath = await videoHandle.path();
  const targetPath = path.join(VIDEOS_DIR, "team3-preview-walkthrough-1280x800.webm");
  if (fs.existsSync(targetPath)) fs.unlinkSync(targetPath);
  fs.renameSync(rawVideoPath, targetPath);
  const stat = fs.statSync(targetPath);
  return {
    path: targetPath,
    sizeBytes: stat.size,
    sizeMB: Number((stat.size / (1024 * 1024)).toFixed(3)),
  };
}

async function run() {
  const startedAt = Date.now();
  fs.mkdirSync(SHOTS_DIR, { recursive: true });
  fs.mkdirSync(path.dirname(REPORT_PATH), { recursive: true });

  const pw = await loadPlaywright();
  const executablePath = resolveExecutablePath();
  const { server, port } = await startStaticServer();

  const allowNoSandbox = process.env.CI === "true" || process.env.PW_NO_SANDBOX === "1";
  const launchOpts = {
    headless: true,
    args: [
      ...(allowNoSandbox ? ["--no-sandbox"] : []),
      "--disable-dev-shm-usage",
      "--disable-background-networking",
      "--disable-breakpad",
      "--disable-metrics-reporting",
      "--disable-component-update",
      "--disable-sync",
      "--no-pings",
    ],
  };
  if (executablePath) {
    launchOpts.executablePath = executablePath;
  }

  let browser;
  const assertions = [];
  const reproducedDefects = new Map();
  const uxAuditFindings = [];
  const cellTimings = [];
  const screenshots = [];

  function recordAssertion(cell, name, passed, detail = "") {
    assertions.push({ cell, name, passed, detail });
    if (!passed) {
      console.error(`FAIL [${cell}] ${name}: ${detail}`);
    }
  }

  function recordDefect(id, severity, cell, summary, evidence) {
    if (!reproducedDefects.has(id)) {
      reproducedDefects.set(id, {
        id,
        severity,
        summary,
        firstCell: cell,
        occurrences: 1,
        sampleEvidence: evidence,
      });
    } else {
      reproducedDefects.get(id).occurrences += 1;
    }
  }

  try {
    browser = await pw.chromium.launch(launchOpts);
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await attachLoopbackOnlyRoute(context);
    const page = await context.newPage();

    let consoleErrors = [];
    let pageErrors = [];
    let failedRequests = [];
    let httpErrors = [];
    const seenFont200 = new Set();

    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });
    page.on("pageerror", (err) => {
      pageErrors.push(String(err));
    });
    page.on("requestfailed", (req) => {
      failedRequests.push(`${req.url()} (${req.failure()?.errorText || "failed"})`);
    });
    page.on("response", (res) => {
      if (res.status() >= 400) {
        httpErrors.push(`${res.status()} ${res.url()}`);
      } else if (res.status() === 200 && res.url().includes("/assets/fonts/") && res.url().endsWith(".ttf")) {
        seenFont200.add(path.basename(res.url().split("?")[0]));
      }
    });

    for (const theme of THEMES) {
      for (const vp of VIEWPORTS) {
        await page.goto("about:blank");
        await page.setViewportSize({ width: vp.width, height: vp.height });

        for (const state of STATES) {
          const cellId = `${theme}|${vp.name}|${state.name}`;
          consoleErrors = [];
          pageErrors = [];
          failedRequests = [];
          httpErrors = [];

          const t0 = performance.now();
          await page.goto(buildUrl(port, theme, state.query), { waitUntil: "networkidle" });
          await page.evaluate(async () => {
            if (document.fonts && document.fonts.ready) {
              await document.fonts.ready;
            }
          });
          const loadMs = Number((performance.now() - t0).toFixed(2));
          cellTimings.push(loadMs);

          const shotName = SCREENSHOT_TARGETS.get(cellId);
          if (shotName) {
            const shotPath = path.join(SHOTS_DIR, shotName);
            await page.screenshot({ path: shotPath, fullPage: false });
            screenshots.push(shotPath);
          }

          const metrics = await page.evaluate((expected) => {
            const vw = window.innerWidth;
            const vh = window.innerHeight;

            function parseColor(str) {
              if (!str || str === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
              const m = str.match(/rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/);
              if (!m) return { r: 0, g: 0, b: 0, a: 1 };
              return {
                r: Number(m[1]),
                g: Number(m[2]),
                b: Number(m[3]),
                a: m[4] !== undefined ? Number(m[4]) : 1,
              };
            }

            function blend(fg, bg) {
              const a = fg.a;
              return {
                r: fg.r * a + bg.r * (1 - a),
                g: fg.g * a + bg.g * (1 - a),
                b: fg.b * a + bg.b * (1 - a),
                a: 1,
              };
            }

            function effectiveBg(el) {
              const stack = [];
              let cur = el;
              while (cur && cur.nodeType === 1) {
                stack.unshift(parseColor(getComputedStyle(cur).backgroundColor));
                cur = cur.parentElement;
              }
              let acc = { r: 255, g: 255, b: 255, a: 1 };
              for (const layer of stack) {
                if (layer.a > 0) acc = blend(layer, acc);
              }
              return acc;
            }

            function relLum(c) {
              const norm = [c.r, c.g, c.b].map((v) => {
                const s = v / 255;
                return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
              });
              return 0.2126 * norm[0] + 0.7152 * norm[1] + 0.0722 * norm[2];
            }

            function contrast(fg, bg) {
              const l1 = relLum(fg);
              const l2 = relLum(bg);
              const hi = Math.max(l1, l2);
              const lo = Math.min(l1, l2);
              return (hi + 0.05) / (lo + 0.05);
            }

            function box(sel) {
              const el = document.querySelector(sel);
              if (!el) return null;
              const cs = getComputedStyle(el);
              const r = el.getBoundingClientRect();
              return {
                display: cs.display,
                visibility: cs.visibility,
                fontSize: parseFloat(cs.fontSize || "0"),
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
                width: r.width,
                height: r.height,
                scrollWidth: el.scrollWidth,
                clientWidth: el.clientWidth,
                scrollHeight: el.scrollHeight,
                clientHeight: el.clientHeight,
                overflowY: cs.overflowY,
                text: (el.textContent || "").trim(),
              };
            }

            function isVisible(b) {
              return Boolean(b && b.display !== "none" && b.visibility !== "hidden" && b.width > 0 && b.height > 0);
            }

            function overlaps(a, b, tol = 0.5) {
              if (!isVisible(a) || !isVisible(b)) return false;
              const x = Math.min(a.right, b.right) - Math.max(a.left, b.left);
              const y = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
              return x > tol && y > tol;
            }

            const contrastProbes = [];
            const probeSelectors = [
              ".tab.active",
              ".tab:not(.active)",
              ".uprompt",
              ".prose",
              ".think-body",
              ".toolrow",
              ".nmeta",
              ".smeta",
              ".shead .harness-badge",
              ".sfoot",
              ".srow2 .sm",
              ".ctitle",
              ".crumb",
              "#composer .ghost:not(.ic)",
              "#composer .model",
              ".queuedbar",
              ".runrow",
              "#statelabel",
              ".btn.primary",
              ".btn:not(.primary)",
              ".err .et",
              ".err .em",
              ".trow",
            ];

            for (const sel of probeSelectors) {
              const els = [...document.querySelectorAll(sel)];
              for (const el of els) {
                const cs = getComputedStyle(el);
                const r = el.getBoundingClientRect();
                const fs = parseFloat(cs.fontSize || "0");
                if (cs.display === "none" || cs.visibility === "hidden" || r.width === 0 || r.height === 0 || fs <= 0) {
                  continue;
                }
                const bg = effectiveBg(el);
                const fg = blend(parseColor(cs.color), bg);
                const ratio = Number(contrast(fg, bg).toFixed(2));
                contrastProbes.push({
                  selector: sel,
                  ratio,
                  fontSize: fs,
                  text: (el.textContent || "").trim().slice(0, 40),
                });
              }
            }

            const pills = [...document.querySelectorAll(".rhead .pill")].map((el) => {
              const cs = getComputedStyle(el);
              const r = el.getBoundingClientRect();
              const pl = el.querySelector(".plbl");
              return {
                title: el.getAttribute("title"),
                text: (el.textContent || "").trim(),
                active: el.classList.contains("active"),
                fontSize: parseFloat(cs.fontSize || "0"),
                left: r.left,
                right: r.right,
                top: r.top,
                bottom: r.bottom,
                width: r.width,
                plblVisible: Boolean(pl && getComputedStyle(pl).display !== "none"),
              };
            });

            const ctoolChildren = [...document.querySelectorAll("#composer .ctool > *")].map((el) => {
              const r = el.getBoundingClientRect();
              return { cls: el.className, left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width };
            });

            const navbtns = [...document.querySelectorAll(".titlebar .navbtn")].map((el) => {
              const r = el.getBoundingClientRect();
              return { left: r.left, right: r.right, width: r.width };
            });

            const puzzleSvg = document.querySelector('.rhead .pill[title="Plugins"] svg');
            const puzzlePath = puzzleSvg?.querySelector("path");
            let puzzleMetrics = null;
            if (puzzleSvg && puzzlePath) {
              const pr = puzzleSvg.getBoundingClientRect();
              const bb = puzzlePath.getBBox();
              puzzleMetrics = {
                viewBox: puzzleSvg.getAttribute("viewBox"),
                width: Number(pr.width.toFixed(2)),
                height: Number(pr.height.toFixed(2)),
                stroke: puzzlePath.getAttribute("stroke"),
                bbox: {
                  x: Number(bb.x.toFixed(2)),
                  y: Number(bb.y.toFixed(2)),
                  width: Number(bb.width.toFixed(2)),
                  height: Number(bb.height.toFixed(2)),
                },
                totalLength: Number(puzzlePath.getTotalLength().toFixed(2)),
              };
            }

            return {
              vw,
              vh,
              bodyDark: document.body.classList.contains("dark"),
              docScrollW: document.documentElement.scrollWidth,
              docClientW: document.documentElement.clientWidth,
              svgCount: document.querySelectorAll("[data-i] svg").length,
              dataICount: document.querySelectorAll("[data-i]").length,
              puzzleMetrics,
              titlebar: box(".titlebar"),
              tabs: box(".tabs"),
              plusBtn: box("#newtabbtn"),
              caption: box(".caption"),
              sidebar: box(".sidebar"),
              sidebarExists: Boolean(document.querySelector(".sidebar")),
              chatcard: box(".chatcard"),
              rightcard: box(".rightcard"),
              rhead: box(".rhead"),
              scroll: box(".scroll"),
              col: box(".col"),
              composer: box("#composer"),
              prompt: box("#cinput"),
              promptValue: document.getElementById("cinput")?.value || "",
              send: box("#send"),
              sendHasOn: document.getElementById("send")?.classList.contains("on") || false,
              sendSvgStop: Boolean(document.querySelector('#send svg path[d*="M13 3H3V13H13V3Z"]')),
              composerFocused: document.getElementById("composer")?.classList.contains("focused") || false,
              slashpop: box("#slashpop"),
              goal: box("#goal"),
              err: box(".err"),
              runrow: box("#runrow"),
              queuedbar: box("#queuedbar"),
              livemsg: box("#livemsg"),
              hspin: box("#hspin"),
              scrim: box("#scrim"),
              confirmdlg: box("#confirmdlg"),
              statelabel: document.getElementById("statelabel")?.textContent?.trim() || "",
              stateout: document.getElementById("stateout")?.textContent?.trim() || "",
              mooreBtnLabels: [...document.querySelectorAll(".rightcard .btnrow .btn")].map((b) =>
                (b.textContent || "").trim()
              ),
              mooreTransitions: [...document.querySelectorAll(".rightcard .trans .trow")].map((t) =>
                (t.textContent || "").trim()
              ),
              userMsgCount: document.querySelectorAll(".uprompt").length,
              promptCount: document.querySelectorAll(".uprompt").length,
              sessionCardCount: document.querySelectorAll('[data-testid="session-card"]').length,
              collapsedCardCount: document.querySelectorAll('.scard[data-expanded="0"]').length,
              expandedCardCount: document.querySelectorAll('.scard[data-expanded="1"]').length,
              nodeCount: document.querySelectorAll(".nnode").length,
              nprevCount: document.querySelectorAll(".nprev").length,
              harnessBadgeEntries: [...document.querySelectorAll('[data-testid="harness-letter-badge"]')].map((el) => {
                const cs = getComputedStyle(el);
                const r = el.getBoundingClientRect();
                return {
                  letter: (el.textContent || "").trim(),
                  harness: el.getAttribute("data-harness") || "",
                  width: Number(r.width.toFixed(2)),
                  height: Number(r.height.toFixed(2)),
                  borderRadius: cs.borderTopLeftRadius,
                  borderWidth: cs.borderTopWidth,
                  borderColor: cs.borderTopColor,
                  background: cs.backgroundColor,
                  color: cs.color,
                  fontFamily: cs.fontFamily,
                  fontSize: parseFloat(cs.fontSize || "0"),
                  hasSvg: Boolean(el.querySelector("svg")),
                };
              }),
              harnessIconTestIdCount: document.querySelectorAll('[data-testid="harness-icon"]').length,
              legacyLetterBadgeCount: document.querySelectorAll(".chip, .monogram, .letter-badge").length,
              replyShelf: box("#rshelf"),
              replyTargetCount: document.querySelectorAll(".nrow.target, .scard.target").length,
              tabsCount: document.querySelectorAll(".tabs .tab").length,
              overflowBtn: box("#overflowbtn"),
              overflowText: document.getElementById("overflowbtn")?.textContent?.trim() || "",
              overflowHasRun: document.getElementById("overflowbtn")?.classList.contains("has-run") || false,
              overflowMenu: box("#overflowmenu"),
              overflowMenuItems: document.querySelectorAll("#overflowmenu .sitem").length,
              searchModal: box("#searchmodal"),
              searchHitsCount: document.querySelectorAll("#searchhits .sitem").length,
              searchModalText: document.getElementById("searchmodal")?.textContent || "",
              rightTabActive: document.querySelector(".rhead .pill.active")?.getAttribute("data-rtab") || "",
              rbodyText: document.getElementById("rbody")?.textContent || "",
              pluginsRows: document.querySelectorAll("#rbody [data-plugin]").length,
              cueHasAccent: document.getElementById("cuebtn")?.classList.contains("accent") || false,
              emptyHeadingVisible: (document.querySelector(".col")?.textContent || "").includes("What are you working on?"),
              fontsLoaded: {
                inter: document.fonts.check("14px Inter"),
                inter530: document.fonts.check("530 13px Inter530"),
                inter670: document.fonts.check("670 15px Inter670"),
                openMono: document.fonts.check("12px OpenMono"),
              },
              pills,
              ctoolChildren,
              navbtns,
              contrastProbes,
              overlaps: {
                tabsAndPlus: overlaps(box(".tabs"), box("#newtabbtn")),
                plusAndCaption: overlaps(box("#newtabbtn"), box(".caption")),
                overflowAndPlus: overlaps(box("#overflowbtn"), box("#newtabbtn")),
                sidebarAndChat: overlaps(box(".sidebar"), box(".chatcard")),
                chatAndRight: overlaps(box(".chatcard"), box(".rightcard")),
                slashAndComposer: overlaps(box("#slashpop"), box("#composer")),
                queuedAndComposer: overlaps(box("#queuedbar"), box("#composer")),
              },
              expected,
            };
          }, { theme, vp, state: state.name });

          // 1. Runtime & network hygiene
          const cleanRuntime =
            consoleErrors.length === 0 &&
            pageErrors.length === 0 &&
            failedRequests.length === 0 &&
            httpErrors.length === 0;
          recordAssertion(
            cellId,
            "zero_console_page_network_404",
            cleanRuntime,
            cleanRuntime
              ? ""
              : `console=[${consoleErrors.join(" | ")}] pageErr=[${pageErrors.join(" | ")}] netFail=[${failedRequests.join(" | ")}] httpErr=[${httpErrors.join(" | ")}]`
          );

          // 2. Theme class & icon injection
          recordAssertion(
            cellId,
            "theme_class_and_icons",
            metrics.bodyDark === (theme === "dark") && metrics.svgCount >= metrics.dataICount,
            `bodyDark=${metrics.bodyDark} svg=${metrics.svgCount}/${metrics.dataICount}`
          );

          // 3. Horizontal viewport overflow
          const noHorizOverflow = metrics.docScrollW <= metrics.vw + 1;
          recordAssertion(
            cellId,
            "no_horizontal_overflow",
            noHorizOverflow,
            `scrollWidth=${metrics.docScrollW} vw=${metrics.vw}`
          );

          // 4. Titlebar alignment & non-overlap
          const titlebarOk =
            metrics.titlebar &&
            metrics.titlebar.right <= metrics.vw + 1 &&
            !metrics.overlaps.tabsAndPlus &&
            !metrics.overlaps.plusAndCaption &&
            !metrics.overlaps.overflowAndPlus;
          recordAssertion(
            cellId,
            "titlebar_bounds_and_non_overlap",
            Boolean(titlebarOk),
            `tbRight=${metrics.titlebar?.right} tabs+plus=${metrics.overlaps.tabsAndPlus} plus+cap=${metrics.overlaps.plusAndCaption} ov+plus=${metrics.overlaps.overflowAndPlus}`
          );

          // 5. Chatcard bounds & scrollability check (capture scroll clipping as defect if hidden!)
          const chatOk =
            metrics.chatcard &&
            metrics.chatcard.width >= 250 &&
            metrics.chatcard.right <= metrics.vw + 1 &&
            metrics.chatcard.bottom <= metrics.vh + 1;
          recordAssertion(
            cellId,
            "chatcard_within_viewport",
            Boolean(chatOk),
            `chat=${JSON.stringify(metrics.chatcard)}`
          );

          recordAssertion(
            cellId,
            "zero_left_sidebar",
            metrics.sidebarExists === false,
            `sidebar=${metrics.sidebarExists}`
          );
          recordAssertion(
            cellId,
            "scroll_overflow_y_auto",
            Boolean(metrics.scroll && metrics.scroll.overflowY === "auto"),
            `overflowY=${metrics.scroll?.overflowY}`
          );

          if (
            metrics.scroll &&
            metrics.scroll.scrollHeight > metrics.scroll.clientHeight + 2 &&
            metrics.scroll.overflowY === "hidden"
          ) {
            recordDefect(
              "DEF-PREVIEW-SCROLL-HIDDEN",
              "major",
              cellId,
              ".scroll uses overflow:hidden so messages below the fold cannot scroll on compact viewports",
              `scrollHeight=${metrics.scroll.scrollHeight} > clientHeight=${metrics.scroll.clientHeight}, overflowY=${metrics.scroll.overflowY}`
            );
          }

          // 6. Responsive panels: zero sidebar; right panel docks >=960px and hides <960px
          let panelsOk = false;
          let panelsDetail = "";
          if (vp.width < 960) {
            panelsOk = !metrics.sidebarExists && metrics.rightcard?.display === "none";
            panelsDetail = `sidebar=${metrics.sidebarExists} rightcard=${metrics.rightcard?.display}`;
          } else {
            const rcVis =
              metrics.rightcard &&
              metrics.rightcard.display !== "none" &&
              metrics.rightcard.right <= metrics.vw + 1 &&
              metrics.rightcard.bottom <= metrics.vh + 1;
            const rheadNoClip = metrics.rhead && metrics.rhead.scrollWidth <= metrics.rhead.clientWidth + 1;
            panelsOk =
              !metrics.sidebarExists &&
              Boolean(rcVis) &&
              Boolean(rheadNoClip) &&
              !metrics.overlaps.chatAndRight;
            panelsDetail = `sidebar=${metrics.sidebarExists} rc=${rcVis} rhead=${metrics.rhead?.scrollWidth}/${metrics.rhead?.clientWidth} overlap=${metrics.overlaps.chatAndRight}`;
          }
          recordAssertion(cellId, "responsive_panels_and_no_clipping", panelsOk, panelsDetail);

          // 6b. Right-panel pill header includes the Subagents pill alongside Moore/Plugins/Inspector
          const expectedPillLabels = ["Moore Automaton", "Subagents", "Plugins", "Inspector"];
          const pillLabelsMatch =
            metrics.pills.length === expectedPillLabels.length &&
            expectedPillLabels.every(
              (label, i) =>
                metrics.pills[i]?.title === label && metrics.pills[i]?.text === label
            );
          const pillContainmentOk =
            vp.width < 960 ||
            expectedPillLabels.every((_, i) => {
              const p = metrics.pills[i];
              return (
                p.width > 0 &&
                p.left >= metrics.rhead.left - 1 &&
                p.right <= metrics.rhead.right + 1 &&
                p.top >= metrics.rhead.top - 1 &&
                p.bottom <= metrics.rhead.bottom + 1
              );
            });
          const pillHeaderOk = pillLabelsMatch && pillContainmentOk;
          recordAssertion(
            cellId,
            "right_panel_pill_header_includes_subagents",
            Boolean(pillHeaderOk),
            `pills=${JSON.stringify(metrics.pills.map((p) => p.title))} labels=${JSON.stringify(metrics.pills.map((p) => p.text))}`
          );

          // 7. Composer & send controls stay inside chatcard
          const lastCtool = metrics.ctoolChildren[metrics.ctoolChildren.length - 1];
          const composerOk =
            metrics.composer &&
            metrics.send &&
            metrics.composer.right <= metrics.chatcard.right + 1 &&
            metrics.composer.bottom <= metrics.chatcard.bottom + 1 &&
            metrics.send.right <= metrics.composer.right + 1 &&
            lastCtool &&
            lastCtool.right <= metrics.composer.right + 1;
          recordAssertion(
            cellId,
            "composer_and_send_aligned",
            Boolean(composerOk),
            `compR=${metrics.composer?.right} chatR=${metrics.chatcard?.right} sendR=${metrics.send?.right}`
          );

          // 8. State-specific DOM & interaction assertions
          let stateOk = false;
          let stateDetail = "";
          const vis = (b) => Boolean(b && b.display !== "none" && b.width > 0 && b.height > 0);
          switch (state.name) {
            case "default":
              stateOk =
                metrics.sessionCardCount === 3 &&
                metrics.promptCount === 3 &&
                metrics.rightTabActive === "moore" &&
                !vis(metrics.goal) &&
                !vis(metrics.slashpop) &&
                !vis(metrics.err) &&
                !vis(metrics.confirmdlg) &&
                !vis(metrics.replyShelf);
              stateDetail = `cards=${metrics.sessionCardCount} prompts=${metrics.promptCount}`;
              break;
            case "empty":
              stateOk = metrics.emptyHeadingVisible && metrics.sessionCardCount === 0;
              stateDetail = `emptyHeading=${metrics.emptyHeadingVisible} cards=${metrics.sessionCardCount}`;
              break;
            case "threads-collapsed":
              stateOk =
                metrics.sessionCardCount === 3 &&
                metrics.collapsedCardCount === 3 &&
                metrics.nodeCount === 0 &&
                metrics.nprevCount === 0 &&
                metrics.emptyHeadingVisible === false;
              stateDetail = `cards=${metrics.sessionCardCount} collapsed=${metrics.collapsedCardCount} nodes=${metrics.nodeCount}`;
              break;
            case "threads-expanded":
              stateOk =
                metrics.sessionCardCount === 3 &&
                metrics.expandedCardCount === 3 &&
                metrics.nodeCount >= 8 &&
                metrics.nprevCount >= 5 &&
                metrics.promptCount === 3;
              stateDetail = `nodes=${metrics.nodeCount} prev=${metrics.nprevCount}`;
              break;
            case "replying":
              stateOk =
                vis(metrics.replyShelf) &&
                metrics.replyShelf.text.includes("Replying to") &&
                metrics.replyTargetCount >= 1 &&
                metrics.cueHasAccent;
              stateDetail = `shelf=${vis(metrics.replyShelf)} target=${metrics.replyTargetCount} shelfText=${metrics.replyShelf?.text}`;
              break;
            case "goal":
              stateOk =
                vis(metrics.goal) &&
                metrics.goal.right <= metrics.chatcard.right + 1 &&
                metrics.goal.text.includes("Pause");
              stateDetail = `goalVis=${vis(metrics.goal)}`;
              break;
            case "running":
              stateOk =
                vis(metrics.hspin) &&
                vis(metrics.runrow) &&
                vis(metrics.queuedbar) &&
                metrics.sendHasOn &&
                metrics.sendSvgStop &&
                !metrics.overlaps.queuedAndComposer &&
                (vp.width < 960 || (metrics.statelabel === "calling_tool" && metrics.stateout === "/ tool_call"));
              stateDetail = `spin=${vis(metrics.hspin)} run=${vis(metrics.runrow)} q=${vis(metrics.queuedbar)} stop=${metrics.sendSvgStop} state=${metrics.statelabel}/${metrics.stateout}`;
              break;
            case "streaming":
              stateOk =
                vis(metrics.livemsg) &&
                vis(metrics.hspin) &&
                vis(metrics.runrow) &&
                metrics.runrow.text.includes("Thinking with DeepSeek") &&
                metrics.sendSvgStop &&
                (vp.width < 960 || (metrics.statelabel === "thinking" && metrics.stateout === "/ reasoning"));
              stateDetail = `live=${vis(metrics.livemsg)} run=${metrics.runrow?.text} state=${metrics.statelabel}/${metrics.stateout}`;
              break;
            case "tab-overflow":
              stateOk =
                metrics.tabsCount === 4 &&
                vis(metrics.overflowBtn) &&
                metrics.overflowText.includes("+2") &&
                metrics.overflowHasRun;
              stateDetail = `tabs=${metrics.tabsCount} overflow=${metrics.overflowText} hasRun=${metrics.overflowHasRun}`;
              break;
            case "slash":
              stateOk =
                vis(metrics.slashpop) &&
                metrics.composerFocused &&
                metrics.sendHasOn &&
                metrics.promptValue === "/" &&
                metrics.slashpop.right <= metrics.chatcard.right + 1 &&
                !metrics.overlaps.slashAndComposer;
              stateDetail = `slash=${vis(metrics.slashpop)} focused=${metrics.composerFocused} value=${metrics.promptValue}`;
              break;
            case "error":
              stateOk =
                vis(metrics.err) &&
                metrics.err.text.includes("Request failed") &&
                metrics.err.text.includes("Retry") &&
                metrics.err.right <= metrics.chatcard.right + 1;
              stateDetail = `errVis=${vis(metrics.err)}`;
              break;
            case "confirm":
              stateOk =
                vis(metrics.scrim) &&
                vis(metrics.confirmdlg) &&
                metrics.confirmdlg.left >= 0 &&
                metrics.confirmdlg.right <= metrics.vw + 1 &&
                metrics.confirmdlg.top >= 0 &&
                metrics.confirmdlg.bottom <= metrics.vh + 1 &&
                metrics.confirmdlg.text.includes("Clear transcript");
              stateDetail = `dlg=${JSON.stringify(metrics.confirmdlg)}`;
              break;
            case "search":
              stateOk =
                vis(metrics.scrim) &&
                vis(metrics.searchModal) &&
                metrics.searchModal.left >= 0 &&
                metrics.searchModal.right <= metrics.vw + 1 &&
                metrics.searchModal.top >= 0 &&
                metrics.searchModal.bottom <= metrics.vh + 1 &&
                metrics.searchHitsCount > 0 &&
                metrics.searchModalText.includes("Search threads");
              stateDetail = `search=${vis(metrics.searchModal)} hits=${metrics.searchHitsCount}`;
              break;
            case "inspector-plugins":
              stateOk =
                metrics.rightTabActive === "plugins" &&
                metrics.pluginsRows >= 4 &&
                (vp.width < 960 || (vis(metrics.rightcard) && metrics.rbodyText.includes("Plugins")));
              stateDetail = `tab=${metrics.rightTabActive} rows=${metrics.pluginsRows} right=${vis(metrics.rightcard)}`;
              break;
            case "empty-slash":
              stateOk =
                metrics.emptyHeadingVisible &&
                vis(metrics.slashpop) &&
                metrics.composerFocused &&
                !metrics.overlaps.slashAndComposer;
              stateDetail = `empty=${metrics.emptyHeadingVisible} slash=${vis(metrics.slashpop)}`;
              break;
            case "empty-confirm":
              stateOk =
                metrics.emptyHeadingVisible &&
                vis(metrics.scrim) &&
                vis(metrics.confirmdlg) &&
                metrics.confirmdlg.right <= metrics.vw + 1;
              stateDetail = `empty=${metrics.emptyHeadingVisible} dlg=${vis(metrics.confirmdlg)}`;
              break;
          }
          recordAssertion(cellId, "state_specific_invariants", stateOk, stateDetail);

          const isEmptyCell = state.name === "empty" || state.name === "empty-slash" || state.name === "empty-confirm";
          const expectedHarnessBadges = isEmptyCell ? 0 : 3;
          const expectedBadgeTokens = theme === "dark"
            ? { bg: "rgb(38, 35, 31)", border: "rgb(51, 47, 41)", color: "rgb(239, 234, 224)" }
            : { bg: "rgb(239, 236, 227)", border: "rgb(223, 217, 204)", color: "rgb(31, 29, 26)" };
          const harnessBadgeMappingOk =
            metrics.legacyLetterBadgeCount === 0 &&
            metrics.harnessIconTestIdCount === 0 &&
            metrics.harnessBadgeEntries.length === expectedHarnessBadges &&
            metrics.harnessBadgeEntries.every(
              (b) => HARNESS_LETTER_MAP[b.harness] === b.letter && b.letter.length === 1
            );
          recordAssertion(
            cellId,
            "harness_letter_badges_mapping",
            harnessBadgeMappingOk,
            `badges=${JSON.stringify(metrics.harnessBadgeEntries.map((b) => `${b.harness}:${b.letter}`))} legacy=${metrics.legacyLetterBadgeCount} iconTestIds=${metrics.harnessIconTestIdCount}`
          );
          const harnessBadgeStyleOk = metrics.harnessBadgeEntries.every(
            (b) =>
              b.hasSvg === false &&
              b.width === 16 &&
              b.height === 16 &&
              b.borderRadius === "4px" &&
              b.borderWidth === "1px" &&
              Math.abs(b.fontSize - 9.5) < 0.01 &&
              String(b.fontFamily).includes("Inter670") &&
              b.background === expectedBadgeTokens.bg &&
              b.borderColor === expectedBadgeTokens.border &&
              b.color === expectedBadgeTokens.color
          );
          recordAssertion(
            cellId,
            "harness_badge_paper_pencil_style",
            harnessBadgeStyleOk,
            metrics.harnessBadgeEntries
              .map((b) => `${b.letter}:${b.width}x${b.height}/${b.borderRadius}/${b.fontSize}/${b.background}/${b.borderColor}/${b.color}`)
              .join("; ")
          );

          // 9. WCAG AA contrast on primary interactive/content text (and log weaker decorative tokens as defects)
          const strictContrastFailures = [];
          const strictContrastSeen = new Set();
          for (const probe of metrics.contrastProbes) {
            const isIconOnly = probe.selector === "#composer .ghost.ic";
            const minRatio = isIconOnly || probe.fontSize >= 18 ? 3.0 : 4.5;
            if (probe.ratio < minRatio) {
              if (probe.selector === ".crumb") {
                recordDefect(
                  "DEF-CONTRAST-CRUMB",
                  "minor",
                  cellId,
                  `Header breadcrumb '/' (--text-weaker) contrast ${probe.ratio}:1 < 4.5:1`,
                  `${theme} ratio=${probe.ratio}`
                );
              } else {
                const key = `${probe.selector}=${probe.ratio}`;
                if (!strictContrastSeen.has(key)) {
                  strictContrastSeen.add(key);
                  strictContrastFailures.push(key);
                }
              }
            }
          }
          recordAssertion(
            cellId,
            "wcag_aa_text_contrast",
            strictContrastFailures.length === 0,
            strictContrastFailures.join(", ")
          );

          // 10. Plugins "puzzle" SVG geometry assertion on desktop viewports (>= 960px)
          if (vp.width >= 960) {
            const pm = metrics.puzzleMetrics;
            const puzzleOk = Boolean(
              pm &&
                pm.viewBox === "0 0 16 16" &&
                pm.width >= 14 &&
                pm.height >= 14 &&
                pm.stroke === "currentColor" &&
                pm.totalLength > 20 &&
                pm.bbox.x >= 0.5 &&
                pm.bbox.y >= 0.5 &&
                pm.bbox.x + pm.bbox.width <= 15.5 &&
                pm.bbox.y + pm.bbox.height <= 15.5
            );
            recordAssertion(
              cellId,
              "plugins_puzzle_svg_geometry",
              puzzleOk,
              JSON.stringify(pm)
            );

            if (state.name === "inspector-plugins") {
              const pluginsOk =
                metrics.rightTabActive === "plugins" &&
                metrics.pluginsRows >= 4 &&
                metrics.rbodyText.includes("Plugins");
              recordAssertion(
                cellId,
                "plugins_tab_observability",
                pluginsOk,
                `tab=${metrics.rightTabActive} rows=${metrics.pluginsRows}`
              );
            } else {
              const seqs = metrics.mooreTransitions
                .map((line) => {
                  const m = line.match(/^#(\d+)\s+\S+\s+--\S+-->\s+\S+\s+\([^)]+\)$/);
                  return m ? Number(m[1]) : null;
                })
                .filter((n) => n !== null);
              const monotonicDesc =
                seqs.length === 8 && seqs.every((n, i) => i === 0 || n === seqs[i - 1] - 1);
              const expectedBtns = ["Snapshot", "Freeze", "Rewind", "Replay", "Diagram"];
              const btnsMatch =
                metrics.mooreBtnLabels.length === 5 &&
                expectedBtns.every((label, i) => metrics.mooreBtnLabels[i] === label);
              recordAssertion(
                cellId,
                "moore_automaton_panel_and_causal_log",
                btnsMatch && monotonicDesc,
                `btns=${JSON.stringify(metrics.mooreBtnLabels)} seqs=${JSON.stringify(seqs)}`
              );
            }
          }
        }
      }
    }

    // Interactive DOM & keyboard transition checks (node-env simulation + real browser events)
    for (const theme of THEMES) {
      for (const vp of [
        { name: "1280x800", width: 1280, height: 800 },
        { name: "1440x900", width: 1440, height: 900 },
      ]) {
        const cellId = `interactive|${theme}|${vp.name}`;
        await page.setViewportSize({ width: vp.width, height: vp.height });
        await page.goto(buildUrl(port, theme, ""), { waitUntil: "load" });
        await page.evaluate(async () => {
          if (document.fonts && document.fonts.ready) {
            await document.fonts.ready;
          }
        });

        // Font-face availability check
        const fontStats = await page.evaluate(() => ({
          inter: document.fonts.check("14px Inter"),
          inter530: document.fonts.check("530 13px Inter530"),
          inter670: document.fonts.check("670 15px Inter670"),
          openMono: document.fonts.check("12px OpenMono"),
        }));
        recordAssertion(
          cellId,
          "bundled_fonts_loaded",
          fontStats.inter && fontStats.inter530 && fontStats.inter670 && fontStats.openMono,
          JSON.stringify(fontStats)
        );

        const beforeBg = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
        await page.click("#themebtn");
        const flippedBg = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
        const expectedDarkAfterFlip = theme === "light";
        const bgIsDark = flippedBg === "rgb(22, 21, 19)";
        recordAssertion(
          cellId,
          "css_dark_theme_token_reactivity",
          bgIsDark === expectedDarkAfterFlip && beforeBg !== flippedBg,
          `before=${beforeBg} flippedBg=${flippedBg} expectedDark=${expectedDarkAfterFlip}`
        );
        await page.click("#themebtn");

        await page.evaluate(() => { const t = [...document.querySelectorAll(".tabs .tab")][1]; if (t) t.click(); });
        const activeTid = await page.evaluate(() =>
          document.querySelector(".tabs .tab.active")?.getAttribute("data-tid") || ""
        );
        recordAssertion(
          cellId,
          "interactive_tab_click_switches_active",
          activeTid === "t2",
          `activeTid=${activeTid}`
        );

        await page.evaluate(() => document.querySelector('[data-testid="reply-btn"][data-reply-depth="1"]')?.click());
        const replyState = await page.evaluate(() => ({
          vis: !document.getElementById("rshelf").classList.contains("hidden"),
          text: document.getElementById("rshelf-txt").textContent || "",
          cue: document.getElementById("cuebtn").classList.contains("accent"),
        }));
        await page.click("#rshelf-x");
        const replyCleared = await page.evaluate(() => document.getElementById("rshelf").classList.contains("hidden"));
        recordAssertion(
          cellId,
          "interactive_reply_shelf_target_and_clear",
          replyState.vis && replyState.text.includes("Replying to") && replyState.cue && replyCleared,
          JSON.stringify({ ...replyState, replyCleared })
        );

        await page.evaluate(() => document.querySelector('[data-testid="reply-btn"][data-reply-depth="1"]')?.click());
        await page.keyboard.press("Escape");
        const escClearedReply = await page.evaluate(() => document.getElementById("rshelf").classList.contains("hidden"));
        recordAssertion(
          cellId,
          "interactive_escape_clears_reply_target",
          escClearedReply,
          `cleared=${escClearedReply}`
        );

        await page.click("#cinput");
        await page.keyboard.type("/");
        const slashVis = await page.evaluate(() =>
          !document.getElementById("slashpop").classList.contains("hidden") &&
          document.querySelectorAll("#slashpop [data-slash]").length >= 3
        );
        await page.keyboard.press("Escape");
        const slashHiddenAfterEsc = await page.evaluate(() =>
          document.getElementById("slashpop").classList.contains("hidden")
        );
        recordAssertion(
          cellId,
          "interactive_slash_popup_and_escape",
          slashVis && slashHiddenAfterEsc,
          `vis=${slashVis} hiddenAfterEsc=${slashHiddenAfterEsc}`
        );

        await page.keyboard.press("Control+k");
        const searchVis = await page.evaluate(() =>
          !document.getElementById("searchmodal").classList.contains("hidden") &&
          document.querySelectorAll("#searchhits .sitem").length > 0
        );
        await page.keyboard.press("Escape");
        const searchClosed = await page.evaluate(() =>
          document.getElementById("searchmodal").classList.contains("hidden")
        );
        recordAssertion(
          cellId,
          "interactive_ctrl_k_search_modal",
          searchVis && searchClosed,
          `vis=${searchVis} closed=${searchClosed}`
        );

        const projBefore = await page.evaluate(() => document.querySelectorAll('[data-testid="project-chip"]').length);
        await page.click("#addprojbtn");
        await page.waitForSelector("#projinput");
        await page.fill("#projinput", "moore-demo-proj");
        await page.press("#projinput", "Enter");
        const projAfterAdd = await page.evaluate(() => document.querySelectorAll('[data-testid="project-chip"]').length);
        await page.evaluate(() => document.querySelector('[data-unlink="moore-demo-proj"]')?.click());
        const projAfterUnlink = await page.evaluate(() => document.querySelectorAll('[data-testid="project-chip"]').length);
        recordAssertion(
          cellId,
          "interactive_linked_project_add_unlink",
          projAfterAdd === projBefore + 1 && projAfterUnlink === projBefore,
          `before=${projBefore} add=${projAfterAdd} unlink=${projAfterUnlink}`
        );

        await page.click('[data-rtab="subagents"]');
        const subText = await page.evaluate(() => document.getElementById("rbody").textContent || "");
        await page.click('[data-rtab="moore"]');
        const mooreText = await page.evaluate(() => document.getElementById("rbody").textContent || "");
        recordAssertion(
          cellId,
          "interactive_right_panel_tabs",
          subText.includes("explore") && mooreText.includes("Snapshot"),
          `sub=${subText.includes("explore")} moore=${mooreText.includes("Snapshot")}`
        );

        const pillModeOk = await page.evaluate(() => {
          const active = document.querySelector(".rhead .pill.active");
          const inactive = [...document.querySelectorAll(".rhead .pill:not(.active)")];
          const activeLabel = active?.querySelector(".plbl");
          return Boolean(activeLabel && getComputedStyle(activeLabel).display !== "none") &&
            inactive.every((p) => {
              const l = p.querySelector(".plbl");
              return !l || getComputedStyle(l).display === "none";
            });
        });
        recordAssertion(cellId, "compact_right_panel_pills_below_1505", pillModeOk, `pillModeOk=${pillModeOk}`);
      }
    }

    // Wide viewport expanded pill check (1920x1080)
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto(buildUrl(port, "light", "state=default"), { waitUntil: "load" });
    const widePills = await page.evaluate(() => {
      const pills = [...document.querySelectorAll(".rhead .pill")];
      const rheadEl = document.querySelector(".rhead");
      const rhead = rheadEl.getBoundingClientRect();
      const titles = pills.map((p) => p.getAttribute("title"));
      const labels = pills.map((p) => (p.textContent || "").trim());
      const expected = ["Moore Automaton", "Subagents", "Plugins", "Inspector"];
      const ok =
        pills.length === expected.length &&
        expected.every((label, i) => titles[i] === label && labels[i] === label) &&
        pills.every((p) => parseFloat(getComputedStyle(p).fontSize) >= 12.5) &&
        pills.every((p) => {
          const l = p.querySelector(".plbl");
          const rr = p.getBoundingClientRect();
          return (
            Boolean(l && getComputedStyle(l).display !== "none") &&
            rr.left >= rhead.left - 1 &&
            rr.right <= rhead.right + 1 &&
            rr.top >= rhead.top - 1 &&
            rr.bottom <= rhead.bottom + 1
          );
        }) &&
        rheadEl.scrollWidth <= rheadEl.clientWidth + 1;
      return { ok, titles, labels, rhead: `${rheadEl.scrollWidth}/${rheadEl.clientWidth}` };
    });
    recordAssertion(
      "wide|light|1920x1080",
      "expanded_right_panel_pills_above_1505",
      widePills.ok,
      `titles=${JSON.stringify(widePills.titles)} labels=${JSON.stringify(widePills.labels)} rhead=${widePills.rhead}`
    );

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(buildUrl(port, "light", "state=tab-overflow"), { waitUntil: "load" });
    const overflowBefore = await page.evaluate(() => ({
      tabs: document.querySelectorAll(".tabs .tab").length,
      text: (document.getElementById("overflowbtn")?.textContent || "").trim(),
      menuHidden: document.getElementById("overflowmenu").classList.contains("hidden"),
    }));
    await page.click("#overflowbtn");
    const overflowAfter = await page.evaluate(() => ({
      menuOpen: !document.getElementById("overflowmenu").classList.contains("hidden"),
      items: document.querySelectorAll("#overflowmenu .sitem").length,
    }));
    await page.evaluate(() => document.querySelector("#overflowmenu .sitem")?.click());
    const overflowPicked = await page.evaluate(() => ({
      menuHidden: document.getElementById("overflowmenu").classList.contains("hidden"),
      activeTid: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid") || "",
    }));
    recordAssertion(
      "interactive|states",
      "interactive_tab_overflow_menu",
      overflowBefore.tabs === 4 &&
        overflowBefore.text.includes("+2") &&
        overflowBefore.menuHidden &&
        overflowAfter.menuOpen &&
        overflowAfter.items === 2 &&
        overflowPicked.menuHidden &&
        overflowPicked.activeTid === "t5",
      JSON.stringify({ overflowBefore, overflowAfter, overflowPicked })
    );

    await page.goto(buildUrl(port, "light", "state=default"), { waitUntil: "load" });
    const pinBefore = await page.evaluate(() => document.querySelectorAll(".tabs .tab.pinned").length);
    await page.evaluate(() => {
      const t = [...document.querySelectorAll(".tabs .tab")].find((x) => x.getAttribute("data-tid") === "t2");
      if (t) t.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    const pinAfter = await page.evaluate(() => document.querySelectorAll(".tabs .tab.pinned").length);
    await page.evaluate(() => {
      const t = [...document.querySelectorAll(".tabs .tab")].find((x) => x.getAttribute("data-tid") === "t2");
      if (t) t.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    const tabsBeforeClose = await page.evaluate(() => document.querySelectorAll(".tabs .tab").length);
    await page.evaluate(() => document.querySelector('.tabwrap .xbtn[data-close="t3"]')?.click());
    const tabsAfterClose = await page.evaluate(() => document.querySelectorAll(".tabs .tab").length);
    recordAssertion(
      "interactive|states",
      "interactive_pin_and_close_tabs",
      pinBefore === 1 && pinAfter === 2 && tabsAfterClose === tabsBeforeClose - 1,
      `pinBefore=${pinBefore} pinAfter=${pinAfter} tabs ${tabsBeforeClose}->${tabsAfterClose}`
    );

    await page.goto(buildUrl(port, "light", "state=default"), { waitUntil: "load" });
    const cardsBefore = await page.evaluate(() => document.querySelectorAll('[data-testid="session-card"]').length);
    await page.fill("#cinput", "Spawn a new orchestrator session");
    await page.press("#cinput", "Enter");
    const cardsAfterSpawn = await page.evaluate(() => document.querySelectorAll('[data-testid="session-card"]').length);
    await page.evaluate(() => document.querySelector('[data-testid="reply-btn"][data-reply-depth="1"]')?.click());
    await page.fill("#cinput", "follow up inline");
    await page.press("#cinput", "Enter");
    const optCount = await page.evaluate(() => document.querySelectorAll(".optreply").length);
    recordAssertion(
      "interactive|states",
      "interactive_optimistic_inline_reply",
      cardsAfterSpawn === cardsBefore + 1 && optCount >= 1,
      `cards ${cardsBefore}->${cardsAfterSpawn} opt=${optCount}`
    );

    // UX Spec Audit Probes (non-blocking audit recorded into JSON)
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(buildUrl(port, "light", ""), { waitUntil: "networkidle" });
    const uxSnapshot = await page.evaluate(() => {
      const sidebar = document.querySelector(".sidebar");
      const sidebarStyle = sidebar ? getComputedStyle(sidebar) : null;
      const sidebarItems = [...document.querySelectorAll(".sidebar .srow .t, .sidebar > div")]
        .map((d) => d.textContent.trim())
        .filter(Boolean);
      const topNavIcons = [...document.querySelectorAll(".titlebar .navbtn [data-i]")].map((el) =>
        el.getAttribute("data-i")
      );
      const hasPlusInTopbar = Boolean(document.querySelector('#newtabbtn [data-i="plus"]'));
      const topTabs = [...document.querySelectorAll(".titlebar .tabs .tab")].map((t) => t.textContent.trim());
      const hasDepth0SessionCards = Boolean(document.querySelector('[data-testid="session-card"]'));
      const hasNestedSubagentThreads = Boolean(document.querySelector('[data-testid="slack-rail"]'));
      const hasReplyControls = Boolean(document.querySelector('[data-testid="reply-btn"], [data-testid="reply-shelf"]'));
      const linkedProjects = [...document.querySelectorAll('[data-testid="linked-projects"] .pchip')].map((c) => c.textContent.replace("×", "").trim());
      const harnessBadges = [...document.querySelectorAll('[data-testid="harness-letter-badge"]')].map((el) => ({
        letter: (el.textContent || "").trim(),
        harness: el.getAttribute("data-harness") || "",
      }));
      const legacyLetterBadges = document.querySelectorAll(".chip, .monogram, .letter-badge").length;
      const harnessIconTestIds = document.querySelectorAll('[data-testid="harness-icon"]').length;
      return {
        linkedProjects,
        harnessBadges,
        legacyLetterBadges,
        harnessIconTestIds,
        sidebarPresent: Boolean(sidebar),
        sidebarVisibleAt1440: Boolean(sidebarStyle && sidebarStyle.display !== "none"),
        sidebarNavItems: sidebarItems,
        topNavIcons,
        hasPlusInTopbar,
        openCodeTopbarControlsPresent:
          topNavIcons.includes("menu") &&
          topNavIcons.includes("grid-plus") &&
          topNavIcons.includes("magnifying-glass") &&
          hasPlusInTopbar,
        topTabsCount: topTabs.length,
        topTabs,
        hasDepth0SessionCards,
        hasNestedSubagentThreads,
        hasReplyControls,
      };
    });

    const harnessBadgeMappingOk =
      uxSnapshot.harnessBadges.length >= 3 &&
      uxSnapshot.harnessBadges.every((b) => HARNESS_LETTER_MAP[b.harness] === b.letter) &&
      uxSnapshot.legacyLetterBadges === 0 &&
      uxSnapshot.harnessIconTestIds === 0;
    uxAuditFindings.push({
      id: "UX-AUDIT-01",
      directive:
        "Top Tabs = Threads (collection of linked_projects, zero stale 'Sessions' sidebar pane); use OpenCode default top bar controls (menu, home/grid, search, Thread tabs + '+') aligned 390px-1920px",
      status:
        !uxSnapshot.sidebarVisibleAt1440 &&
        uxSnapshot.openCodeTopbarControlsPresent &&
        uxSnapshot.linkedProjects.length >= 3 &&
        harnessBadgeMappingOk
          ? "COMPLIANT"
          : "GAP_DETECTED",
      evidence: {
        ...uxSnapshot,
        harnessBadgeMappingOk,
        terminologyInvariant:
          "Top Tabs='Threads' (linked_projects); Vertical Depth-0='Sessions' (every Session is always an Orchestrator); companion branch dev-feat-harness-badge-letters renders paper-pencil G/A/C/O/M letter badges on Session headers while harness-* SVG definitions stay in ICONS",
      },
    });
    uxAuditFindings.push({
      id: "UX-AUDIT-02",
      directive:
        "3-level hierarchy: Vertical Stack inside Thread = Depth-0 Orchestrator Sessions (every Session is an Orchestrator) -> expandable Depth 1..N Slack-style nested subagent threads + clickable chains / Reply targeting",
      status:
        uxSnapshot.hasDepth0SessionCards && uxSnapshot.hasNestedSubagentThreads && uxSnapshot.hasReplyControls
          ? "COMPLIANT"
          : "GAP_DETECTED",
      evidence: {
        hasDepth0SessionCards: uxSnapshot.hasDepth0SessionCards,
        hasNestedSubagentThreads: uxSnapshot.hasNestedSubagentThreads,
        hasReplyControls: uxSnapshot.hasReplyControls,
        harnessBadges: uxSnapshot.harnessBadges,
        harnessBadgeMappingOk,
        harnessIconTestIds: uxSnapshot.harnessIconTestIds,
      },
    });

    // Plugins "puzzle" icon parity check: icons.json vs preview/index.html
    const iconsJson = JSON.parse(fs.readFileSync(ICONS_JSON_PATH, "utf8"));
    const previewHtml = fs.readFileSync(PREVIEW_FILE_PATH, "utf8");
    const previewIcons = extractPreviewIcons(previewHtml);
    const jsonPuzzle = iconsJson.puzzle;
    const htmlPuzzle = previewIcons.puzzle;
    const puzzleValidInJson = Boolean(
      jsonPuzzle && typeof jsonPuzzle.viewBox === "string" && typeof jsonPuzzle.body === "string" && jsonPuzzle.body.includes("<path")
    );
    recordAssertion(
      "parity|icons",
      "icons_json_has_valid_puzzle",
      puzzleValidInJson,
      JSON.stringify(jsonPuzzle || null)
    );
    const puzzleParityMatches = Boolean(
      puzzleValidInJson &&
        htmlPuzzle &&
        jsonPuzzle.viewBox === htmlPuzzle.vb &&
        jsonPuzzle.body.replace(/\s+/g, " ").trim() === htmlPuzzle.body.replace(/\s+/g, " ").trim()
    );
    recordAssertion(
      "parity|icons",
      "preview_puzzle_matches_icons_json",
      puzzleParityMatches,
      puzzleParityMatches ? "exact match" : `json=${JSON.stringify(jsonPuzzle)} html=${JSON.stringify(htmlPuzzle)}`
    );

    for (const iconName of ["harness-google", "harness-anthropic", "harness-codex", "harness-opencode", "harness-moore"]) {
      const j = iconsJson[iconName];
      const h = previewIcons[iconName];
      const jOk = Boolean(
        j &&
          j.viewBox === "0 0 16 16" &&
          typeof j.body === "string" &&
          j.body.includes('stroke="currentColor"') &&
          (j.body.includes("<path") || j.body.includes("<rect") || j.body.includes("<circle"))
      );
      recordAssertion("parity|icons", `icon_${iconName}_json_thin_stroke`, jOk, JSON.stringify(j || null));
      const parityOk = Boolean(
        jOk &&
          h &&
          j.viewBox === h.vb &&
          j.body.replace(/\s+/g, " ").trim() === h.body.replace(/\s+/g, " ").trim()
      );
      recordAssertion(
        "parity|icons",
        `icon_${iconName}_preview_parity`,
        parityOk,
        parityOk ? "exact match" : `json=${JSON.stringify(j)} html=${JSON.stringify(h)}`
      );
    }
    const allHarnessIconsOk = ["harness-google", "harness-anthropic", "harness-codex", "harness-opencode", "harness-moore"].every(
      (n) => Boolean(iconsJson[n] && previewIcons[n])
    );
    recordAssertion("parity|icons", "all_5_harness_icons_present", allHarnessIconsOk, "");
    const secretsOk =
      !/sk-or-v1-[A-Za-z0-9]{8,}/.test(previewHtml) &&
      !previewHtml.includes("C:\\Users\\") &&
      !previewHtml.includes("USERPROFILE") &&
      previewHtml.includes("redacted");
    recordAssertion("assets|privacy", "preview_no_raw_keys_or_userprofile_paths", secretsOk, "");

    const puzzleDMatch = (jsonPuzzle?.body || "").match(/d="([^"]+)"/);
    const puzzleGeo = analyzeSvgPathGeometry(puzzleDMatch ? puzzleDMatch[1] : "");
    uxAuditFindings.push({
      id: "UX-AUDIT-03",
      directive: "Plugins 'puzzle' icon uses smooth rounded classic jigsaw tabs & interlocking indents (C/Q/A curves, soft corner radii)",
      status: puzzleGeo.hasSmoothBezierJigsaw ? "COMPLIANT" : "GAP_DETECTED",
      evidence: {
        viewBox: jsonPuzzle?.viewBox || null,
        ...puzzleGeo,
        note: puzzleGeo.hasSmoothBezierJigsaw
          ? "Uses cubic/quadratic Bezier jigsaw curves"
          : "Current path uses sharp H/V right-angle segments with bare semicircles (0 Bezier C/Q curves)",
      },
    });

    // UX-AUDIT-04: oh-my-opencode <-> moore-automata state vocabulary alignment
    const mooreRsPath = path.join(REPO_ROOT, "crates", "omo-core", "src", "moore.rs");
    const mooreRsSrc = fs.existsSync(mooreRsPath) ? fs.readFileSync(mooreRsPath, "utf8") : "";
    const previewUsesNonCanonicalRunning =
      previewHtml.includes('textContent = "running"') || /id="statelabel"[^>]*>running</.test(previewHtml);
    const rustHasRunningState = mooreRsSrc.includes('"running"');
    const canonicalMooreStates = ["idle", "thinking", "calling_tool", "awaiting_tool", "reviewing", "complete", "error", "frozen"];
    const previewCanonicalCount = canonicalMooreStates.filter((st) => previewHtml.includes(st)).length;
    uxAuditFindings.push({
      id: "UX-AUDIT-04",
      directive: "oh-my-opencode <-> moore-automata canonical MooreState vocabulary parity (MooreState::all() vs preview #statelabel)",
      status: !previewUsesNonCanonicalRunning && previewCanonicalCount === 8 ? "COMPLIANT" : "GAP_DETECTED",
      evidence: {
        canonicalMooreStates,
        previewRunningLabel: previewUsesNonCanonicalRunning ? "running" : null,
        previewCanonicalCount,
        rustHasRunningState,
        note: "preview #statelabel uses canonical MooreState names (idle/thinking/calling_tool/awaiting_tool/reviewing/complete/error/frozen)",
      },
    });

    const expectedFonts = ["InterVariable.ttf", "Inter-530.ttf", "Inter-670.ttf", "OpenMono-Regular.ttf"];
    const fontsHttpOk = expectedFonts.every((f) => seenFont200.has(f));
    recordAssertion(
      "assets|fonts",
      "all_4_ttf_fonts_http_200",
      fontsHttpOk,
      `seen=${JSON.stringify([...seenFont200].sort())}`
    );

    const recordedVideos = [];
    if (RECORD_VIDEO) {
      const videoMeta = await recordWalkthroughVideo(browser, port);
      recordedVideos.push(videoMeta);
      recordAssertion(
        "artifacts|video",
        "walkthrough_webm_recorded_under_5mb",
        videoMeta.sizeBytes > 0 && videoMeta.sizeBytes < 5 * 1024 * 1024,
        `${videoMeta.path} (${videoMeta.sizeBytes} bytes)`
      );
    }

    const totalAssertions = assertions.length;
    const failedList = assertions.filter((a) => !a.passed);
    const passedAssertions = totalAssertions - failedList.length;

    const passRatio = (pred) => {
      const subset = assertions.filter(pred);
      if (subset.length === 0) return 100;
      return Number(((subset.filter((a) => a.passed).length / subset.length) * 100).toFixed(2));
    };

    const dimMatrix = passRatio((a) => !a.name.includes("wcag") && !a.name.includes("puzzle") && !a.name.includes("moore"));
    const wcagAssertions = assertions.filter((a) => a.name === "wcag_aa_text_contrast");
    const wcagDefectOccurrences = [...reproducedDefects.values()]
      .filter((d) => d.id.startsWith("DEF-CONTRAST"))
      .reduce((n, d) => n + d.occurrences, 0);
    const wcagTotalChecks = wcagAssertions.length + wcagDefectOccurrences;
    const dimWcag =
      wcagTotalChecks === 0
        ? 100
        : Number(((wcagAssertions.filter((a) => a.passed).length / wcagTotalChecks) * 100).toFixed(2));
    const dimIconParity = passRatio((a) => a.name.includes("puzzle"));
    const dimMooreContract = passRatio((a) => a.name.includes("moore"));
    const uxCompliantCount = uxAuditFindings.filter((u) => u.status === "COMPLIANT").length;
    const dimUxReadiness = Number(((uxCompliantCount / uxAuditFindings.length) * 100).toFixed(2));

    // Weighted CI gate score: 90% deterministic hard invariants + 10% forward UX readiness
    const weightedScore = Number(
      (
        dimMatrix * 0.45 +
        dimWcag * 0.2 +
        dimIconParity * 0.15 +
        dimMooreContract * 0.1 +
        dimUxReadiness * 0.1
      ).toFixed(2)
    );

    const deterministicPayload = JSON.stringify({
      assertions: assertions
        .filter((a) => a.cell !== "artifacts|video")
        .map((a) => `${a.cell}::${a.name}::${a.passed ? 1 : 0}`)
        .sort(),
      uxProbes: [...uxAuditFindings].map((u) => `${u.id}::${u.status}`).sort(),
    });
    const deterministicDigest = crypto.createHash("sha256").update(deterministicPayload).digest("hex");

    const scorecard = {
      schema: "omo-eval-scorecard/v1",
      alignedWith: [
        "Agentic-Resources/moore-automata-evals",
        "langmatter/antigravity-orchestrator-backlog-plugin",
        "Agentic-Resources/oh-my-openagent-pi@234637d",
      ],
      score_0_100: weightedScore,
      score_0_10: Number((weightedScore / 10).toFixed(2)),
      deterministic_digest: deterministicDigest,
      dimensions: {
        matrix_invariants: dimMatrix,
        wcag_contrast: dimWcag,
        icon_parity: dimIconParity,
        moore_contract: dimMooreContract,
        ux_directive_readiness: dimUxReadiness,
      },
      gate_passed: failedList.length === 0,
    };

    const report = {
      schemaVersion: "1.0.0",
      generatedAt: new Date().toISOString(),
      target: PREVIEW_PATH,
      runtime: typeof Bun !== "undefined" ? `bun ${Bun.version}` : `node ${process.version}`,
      browserExecutable: executablePath || "playwright-bundled-chromium",
      matrix: {
        themes: THEMES.length,
        viewports: VIEWPORTS.map((v) => v.name),
        states: STATES.map((s) => s.name),
        totalCells: THEMES.length * VIEWPORTS.length * STATES.length,
      },
      summary: {
        totalAssertions,
        passedAssertions,
        failedAssertions: failedList.length,
        totalDurationMs: Date.now() - startedAt,
      },
      scorecard,
      timingTelemetryMs: {
        min: Number(Math.min(...cellTimings).toFixed(2)),
        p50: percentile(cellTimings, 50),
        p95: percentile(cellTimings, 95),
        max: Number(Math.max(...cellTimings).toFixed(2)),
      },
      reproducedDefects: [...reproducedDefects.values()],
      uxAuditFindings,
      artifacts: {
        screenshots,
        videos: recordedVideos,
      },
      screenshots,
      failures: failedList,
    };

    fs.writeFileSync(REPORT_PATH, JSON.stringify(report, null, 2) + "\n", "utf8");
    console.log(
      `E2E Summary: ${passedAssertions}/${totalAssertions} passed, ${failedList.length} failed, ` +
        `score=${scorecard.score_0_100}/100 (${scorecard.score_0_10}/10), digest=${scorecard.deterministic_digest.slice(0, 16)}, ` +
        `${report.reproducedDefects.length} reproduced defects, duration=${report.summary.totalDurationMs}ms, ` +
        `p50=${report.timingTelemetryMs.p50}ms p95=${report.timingTelemetryMs.p95}ms`
    );
    console.log(`Report written: ${REPORT_PATH}`);
    if (failedList.length > 0) {
      process.exitCode = 1;
    }
  } finally {
    if (browser) await browser.close();
    server.closeAllConnections?.();
    server.close();
  }
}

run().catch((err) => {
  console.error(err);
  process.exit(1);
});
