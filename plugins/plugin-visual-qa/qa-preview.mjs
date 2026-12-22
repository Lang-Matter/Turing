#!/usr/bin/env bun
// allow: SIZE_OK - exhaustive single-surface visual/interaction QA matrix for the static preview.
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { pathToFileURL } from "node:url";

const REPO_ROOT = path.resolve(import.meta.dir, "../..");
const PREVIEW_PATH = "/docs/ui-review/preview/index.html";
const EVIDENCE_DIR = path.resolve(process.env.EVIDENCE_DIR || path.join(REPO_ROOT, "docs/ui-review/evidence"));
const SHOTS_DIR = path.join(EVIDENCE_DIR, "after");
const CHROME = process.env.CHROME_PATH || "/usr/bin/google-chrome";
const PW_CANDIDATES = [
  process.env.PLAYWRIGHT_CORE_PATH,
  path.join(process.env.HOME || "", ".cache/omo-qa-tools/node_modules/playwright-core/index.mjs"),
  path.join(REPO_ROOT, "tests/e2e/node_modules/playwright-core/index.mjs"),
].filter(Boolean);

const MIME = { ".html": "text/html; charset=utf-8", ".ttf": "font/ttf", ".json": "application/json", ".png": "image/png", ".svg": "image/svg+xml" };
const CONFIGS = [
  { name: "1280x800-zoom200", width: 640, height: 400, dsf: 2, zoomNote: "200% browser zoom (640x400 CSS viewport at 2x DPR, 1280x800 screenshot)" },
  { name: "390x844", width: 390, height: 844, dsf: 2 },
  { name: "640x400", width: 640, height: 400, dsf: 1 },
  { name: "1280x800", width: 1280, height: 800, dsf: 1 },
];
const TEXT_PROBES = [
  ".tab.active", ".tab:not(.active)", ".uprompt", ".prose", ".think-body", ".toolrow", ".nmeta", ".smeta",
  ".shead .harness-badge", ".sfoot", ".srow2 .sm", ".ctitle", ".crumb", "#composer .ghost:not(.ic)",
  "#composer .model", ".queuedbar", ".runrow", "#statelabel", ".btn.primary", ".btn:not(.primary)",
  ".err .et", ".err .em", ".trow", ".clabel", ".crow", ".sbadge", ".pchip", ".projinput", ".optreply",
  ".rshelf .rtxt", ".modal-title", ".modal-body", ".field-label", ".field-hint", ".searchinput",
  ".keyinput", ".sitem", ".pitem .pname", ".subrow .strong", ".subrow .submeta", ".rbtn",
  "#pluginsheading", ".provider-row", ".searchhits .sitem",
];

const results = [];
function check(action, ok, detail = "") {
  const entry = { time: new Date().toISOString(), action, ok: Boolean(ok), detail: String(detail) };
  results.push(entry);
  console.log(`${entry.ok ? "PASS" : "FAIL"} ${action}${detail ? " :: " + detail : ""}`);
  return entry.ok;
}
async function loadPlaywright() {
  for (const c of PW_CANDIDATES) {
    if (fs.existsSync(c)) {
      const mod = await import(pathToFileURL(c).href);
      return mod.default ?? mod;
    }
  }
  throw new Error("playwright-core not found; set PLAYWRIGHT_CORE_PATH");
}
function startServer() {
  const server = http.createServer((req, res) => {
    const u = new URL(req.url, "http://127.0.0.1");
    if (u.pathname === "/favicon.ico") { res.writeHead(204); res.end(); return; }
    let rel = decodeURIComponent(u.pathname === "/" ? PREVIEW_PATH : u.pathname).replace(/^\/+/, "");
    if (rel.startsWith("assets/fonts/")) rel = path.join("crates/omo-desktop", rel);
    const file = path.join(REPO_ROOT, rel);
    if (!file.startsWith(REPO_ROOT) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      res.writeHead(404); res.end("not found"); return;
    }
    res.writeHead(200, { "content-type": MIME[path.extname(file)] || "application/octet-stream" });
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve({ server, port: server.address().port })));
}

const PW = await loadPlaywright();
const { server, port } = await startServer();
const base = `http://127.0.0.1:${port}${PREVIEW_PATH}`;
fs.mkdirSync(SHOTS_DIR, { recursive: true });
const browser = await PW.chromium.launch({ executablePath: CHROME, headless: true, args: ["--no-sandbox", "--disable-dev-shm-usage"] });

async function newSession(cfg) {
  const context = await browser.newContext({
    viewport: { width: cfg.width, height: cfg.height },
    deviceScaleFactor: cfg.dsf,
    reducedMotion: "no-preference",
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push("pageerror:" + e.message));
  page.on("console", (m) => { if (m.type() === "error") errors.push("console:" + m.text()); });
  page.on("requestfailed", (r) => errors.push("requestfailed:" + r.url()));
  page.on("response", (r) => { if (r.status() >= 400) errors.push(`http${r.status()}:${r.url()}`); });
  const goto = async (query = "state=default") => {
    errors.length = 0;
    await page.goto(`${base}?${query}`, { waitUntil: "networkidle" });
    await page.evaluate(() => document.fonts?.ready);
    return errors.slice();
  };
  return { context, page, errors, goto };
}
async function shot(page, cfg, name) {
  const file = path.join(SHOTS_DIR, `${cfg.name}-${name}.png`);
  await page.screenshot({ path: file, fullPage: false });
  return file;
}
const rectExpr = `(s) => { const el = typeof s === "string" ? document.querySelector(s) : s; if (!el) return null; const b = el.getBoundingClientRect(); const cs = getComputedStyle(el); return { left:b.left, right:b.right, top:b.top, bottom:b.bottom, width:b.width, height:b.height, display:cs.display, visibility:cs.visibility }; }`;
const inPage = {
  layout: () => {
    const r = (s) => { const el = typeof s === "string" ? document.querySelector(s) : s; if (!el) return null; const b = el.getBoundingClientRect(); const cs = getComputedStyle(el); return { left:b.left, right:b.right, top:b.top, bottom:b.bottom, width:b.width, height:b.height, display:cs.display }; };
    const tabs = [...document.querySelectorAll(".tabs .tab")].map((el) => {
      const b = el.getBoundingClientRect();
      const sp = el.querySelector(".spin");
      const sb = sp ? sp.getBoundingClientRect() : null;
      return { tid: el.getAttribute("data-tid"), w: b.width, h: b.height, left: b.left, right: b.right, spinClipped: sp ? (sb.width === 0 || sb.left < b.left - 0.5 || sb.right > b.right + 0.5) : null };
    });
    const ctool = document.querySelector(".ctool");
    const rp = document.querySelector("#rightpanel");
    return {
      vw: innerWidth, vh: innerHeight,
      docSW: document.documentElement.scrollWidth, docCW: document.documentElement.clientWidth,
      titlebar: r(".titlebar"), chat: r(".chatcard"), composer: r("#composer"), send: r("#send"),
      right: r(".rightcard"), rightDisplay: getComputedStyle(rp).display,
      ctoolOverflow: ctool.scrollWidth - ctool.clientWidth,
      composerOverflow: document.querySelector("#composer").scrollWidth - document.querySelector("#composer").clientWidth,
      tabs,
      smallTargets: [...document.querySelectorAll("button, input, textarea")]
        .filter((el) => { const b = el.getBoundingClientRect(); const cs = getComputedStyle(el); return cs.display !== "none" && cs.visibility !== "hidden" && b.width > 0 && b.height > 0 && (b.width < 23.5 || b.height < 23.5); })
        .map((el) => `${el.id || el.className || el.tagName}:${Math.round(el.getBoundingClientRect().width)}x${Math.round(el.getBoundingClientRect().height)}`),
      unnamedButtons: [...document.querySelectorAll("button")]
        .filter((el) => el.getClientRects().length > 0 && !(el.textContent || "").trim() && !el.getAttribute("aria-label"))
        .map((el) => el.id || el.className || el.outerHTML.slice(0, 60)),
      activeTid: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid") || "",
      title: document.getElementById("thread-title")?.textContent || "",
      cards: document.querySelectorAll('[data-testid="session-card"]').length,
      artOpen: openModalId,
      activeIn: document.activeElement?.id || document.activeElement?.getAttribute("data-ovtid") || document.activeElement?.tagName || "",
    };
  },
  contrast: (selectors) => {
    const parse = (str) => {
      if (!str || str === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
      const m = str.match(/rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/);
      return m ? { r: +m[1], g: +m[2], b: +m[3], a: m[4] !== undefined ? +m[4] : 1 } : { r: 0, g: 0, b: 0, a: 0 };
    };
    const blend = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
    const effBg = (el) => {
      const stack = []; let cur = el;
      while (cur && cur.nodeType === 1) { stack.unshift(parse(getComputedStyle(cur).backgroundColor)); cur = cur.parentElement; }
      let acc = { r: 255, g: 255, b: 255, a: 1 };
      for (const layer of stack) if (layer.a > 0) acc = blend(layer, acc);
      return acc;
    };
    const lum = (c) => { const n = [c.r, c.g, c.b].map((v) => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4); }); return 0.2126 * n[0] + 0.7152 * n[1] + 0.0722 * n[2]; };
    const ratio = (a, b) => { const l1 = lum(a), l2 = lum(b); return +(((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)).toFixed(2)); };
    const fails = [];
    const seen = new Set();
    const testEl = (el, label, min = 4.5, fgStr = null) => {
      const cs = getComputedStyle(el); const b = el.getBoundingClientRect();
      if (cs.display === "none" || cs.visibility === "hidden" || b.width === 0 || b.height === 0) return;
      const bg = effBg(el); const fg = blend(parse(fgStr || cs.color), bg);
      const r = ratio(fg, bg);
      const need = parseFloat(cs.fontSize) >= 18 ? 3 : min;
      if (r < need) { const key = `${label}=${r}`; if (!seen.has(key)) { seen.add(key); fails.push(key); } }
    };
    for (const sel of selectors) document.querySelectorAll(sel).forEach((el) => testEl(el, sel));
    for (const sel of ["#cinput", "#searchinput", ".keyinput"]) {
      const el = document.querySelector(sel);
      if (!el || el.getClientRects().length === 0) continue;
      const ph = getComputedStyle(el, "::placeholder").color;
      if (ph && ph !== "rgba(0, 0, 0, 0)") testEl(el, sel + "::placeholder", 4.5, ph);
    }
    const controlPairs = [
      [".composer", ".composer"], [".btn:not(.primary)", ".btn"], [".chk", ".chk"], ["#projinput", "#projinput"], ["#connkey", "#connkey"],
    ];
    const borderFails = [];
    for (const [sel, label] of controlPairs) {
      document.querySelectorAll(sel).forEach((el) => {
        const cs = getComputedStyle(el); const b = el.getBoundingClientRect();
        if (cs.display === "none" || b.width === 0 || b.height === 0) return;
        const bg = effBg(el.parentElement || el);
        const bc = el.tagName === "INPUT" ? parse(cs.borderTopColor) : parse(cs.borderTopColor);
        const ratioB = ratio(blend(bc, bg), bg);
        if (ratioB < 3) borderFails.push(`${label}:${ratioB}`);
      });
    }
    const resolve = (v) => { const d = document.createElement("div"); d.style.color = `var(${v})`; document.body.appendChild(d); const c = getComputedStyle(d).color; d.remove(); return c; };
    const probeColor = (sel) => { const el = document.querySelector(sel); return el ? getComputedStyle(el).backgroundColor || getComputedStyle(el).color : null; };
    const varColor = (v) => { const el = document.createElement("div"); el.style.background = `var(${v})`; document.body.appendChild(el); const c = getComputedStyle(el).backgroundColor; el.remove(); return c; };
    const theme = document.body.classList.contains("dark") ? "dark" : "light";
    const tokenFails = [];
    for (const v of ["--panel", "--card", "--page"]) {
      const r = ratio(parse(varColor("--control-border")), parse(varColor(v)));
      if (r < 3) tokenFails.push(`control-border/${v}=${r}`);
    }
    const neutralR = ratio(parse(varColor("--neutral")), parse(varColor("--card")));
    if (neutralR < 3) tokenFails.push(`neutral/card=${neutralR}`);
    const accentR = ratio(parse(varColor("--accent")), parse(varColor("--panel")));
    if (accentR < 3) tokenFails.push(`focus-accent/panel=${accentR}`);
    if (theme === "dark") {
      const chip = varColor("--chip-fg");
      if (chip !== "rgb(22, 21, 19)") tokenFails.push(`chip-fg=${chip}`);
    }
    const uprompt = document.querySelector(".uprompt");
    const borderFailsStyle = [];
    if (uprompt) {
      const cs = getComputedStyle(uprompt);
      if (cs.borderTopWidth !== "0px" && cs.borderTopStyle !== "none") borderFailsStyle.push(`uprompt-border=${cs.borderTopWidth}`);
    }
    const colorScheme = getComputedStyle(document.body).colorScheme;
    if (colorScheme !== theme) borderFailsStyle.push(`color-scheme=${colorScheme}`);
    const tabular = [".smeta", ".nmeta", ".sfoot", ".sbadge", ".trow", ".submeta"].flatMap((s) => {
      const el = document.querySelector(s);
      if (!el) return [];
      const v = getComputedStyle(el).fontVariantNumeric;
      return v.includes("tabular-nums") ? [] : [`${s}:${v}`];
    });
    return { fails, borderFails, tokenFails, borderFailsStyle, tabular, theme, neutralR, accentR };
  },
};

for (const cfg of CONFIGS) {
  const { context, page, goto } = await newSession(cfg);
  const tag = cfg.name;
  const errs = await goto("state=default");
  const layout = await page.evaluate(inPage.layout);
  const lOk =
    layout.docSW <= layout.vw + 1 &&
    layout.chat.left >= 0 && layout.chat.right <= layout.vw + 1 && layout.chat.bottom <= layout.vh + 1 && layout.chat.width >= 250 &&
    layout.composer.left >= layout.chat.left - 1 && layout.composer.right <= layout.chat.right + 1 && layout.composer.bottom <= layout.chat.bottom + 1 &&
    layout.send.left >= layout.composer.left - 1 && layout.send.right <= layout.composer.right + 1 && layout.send.bottom <= layout.composer.bottom + 1 && layout.send.width >= 24 && layout.send.height >= 24 &&
    layout.titlebar.right <= layout.vw + 1 &&
    layout.tabs.every((t) => t.w >= 44 && !t.spinClipped) &&
    layout.ctoolOverflow <= 1 && layout.composerOverflow <= 1 &&
    (layout.vw < 960 ? layout.rightDisplay === "none" : (layout.right.right <= layout.vw + 1 && layout.chat.right <= layout.right.left + 0.5));
  check(`${tag} layout|default: no overflow, send visible, tabs >=44px, panel responsive`, lOk,
    `sw=${layout.docSW}/${layout.vw} chat=${Math.round(layout.chat.left)}..${Math.round(layout.chat.right)} send=${Math.round(layout.send.right)} comp=${Math.round(layout.composer.right)} tabs=${layout.tabs.map((t) => Math.round(t.w)).join(",")} right=${layout.rightDisplay} ctool=${layout.ctoolOverflow} small=${layout.smallTargets.join("|")} unnamed=${layout.unnamedButtons.join("|")}`);
  check(`${tag} a11y|targets >=24px visible in default`, layout.smallTargets.length === 0, layout.smallTargets.join(", "));
  check(`${tag} a11y|icon-only buttons have names`, layout.unnamedButtons.length === 0, layout.unnamedButtons.join(", "));
  check(`${tag} runtime|no console/page/network errors`, errs.length === 0, errs.join(" | "));
  await shot(page, cfg, "default-light");

  // dark theme layout + token checks
  const errsDark = await goto("state=default&theme=dark");
  const layoutDark = await page.evaluate(inPage.layout);
  check(`${tag} layout|dark: no overflow & send visible`, layoutDark.docSW <= layoutDark.vw + 1 && layoutDark.send.right <= layoutDark.composer.right + 1 && layoutDark.send.bottom <= layoutDark.chat.bottom + 1, `sw=${layoutDark.docSW} sendR=${Math.round(layoutDark.send.right)} chatR=${Math.round(layoutDark.chat.right)}`);
  check(`${tag} runtime|dark no errors`, errsDark.length === 0, errsDark.join(" | "));
  await shot(page, cfg, "default-dark");

  // contrast light & dark
  await goto("state=default");
  const cLight = await page.evaluate(inPage.contrast, TEXT_PROBES);
  check(`${tag} contrast|light text AA`, cLight.fails.length === 0, cLight.fails.join(", "));
  check(`${tag} contrast|light control borders + tokens SC 1.4.11`, cLight.borderFails.length === 0 && cLight.tokenFails.length === 0 && cLight.borderFailsStyle.length === 0 && cLight.tabular.length === 0, [...cLight.borderFails, ...cLight.tokenFails, ...cLight.borderFailsStyle, ...cLight.tabular].join(", "));
  await goto("state=default&theme=dark");
  const cDark = await page.evaluate(inPage.contrast, TEXT_PROBES);
  check(`${tag} contrast|dark text AA + chip-fg #161513`, cDark.fails.length === 0 && !cDark.tokenFails.some((x) => x.startsWith("chip-fg")), [...cDark.fails, ...cDark.tokenFails].join(", "));
  check(`${tag} contrast|dark control borders + tokens`, cDark.borderFails.length === 0 && cDark.tokenFails.length === 0 && cDark.borderFailsStyle.length === 0 && cDark.tabular.length === 0, [...cDark.borderFails, ...cDark.tokenFails, ...cDark.borderFailsStyle, ...cDark.tabular].join(", "));
  await shot(page, cfg, "default-dark-contrast");

  // transitions + tabular (computed)
  const styles = await page.evaluate(() => ({
    trans: [".btn", ".tab", ".pill", ".sitem"].map((s) => { const el = document.querySelector(s); return el ? getComputedStyle(el).transitionDuration : "none"; }),
    rp: document.getElementById("rpbtn")?.getAttribute("aria-expanded"),
  }));
  check(`${tag} polish|hover transitions present`, styles.trans.every((d) => d && parseFloat(d) > 0), styles.trans.join(" | "));

  // tab overflow menu + focus trap + positioning
  await goto("state=tab-overflow");
  await page.click("#overflowbtn");
  const om = await page.evaluate(() => {
    const m = document.getElementById("overflowmenu"); const b = m.getBoundingClientRect(); const cs = getComputedStyle(m);
    return { hidden: m.classList.contains("hidden"), left: b.left, right: b.right, top: b.top, bottom: b.bottom, vw: innerWidth, vh: innerHeight, items: m.querySelectorAll(".sitem").length, text: document.getElementById("overflowbtn").textContent.trim(), focusedInside: m.contains(document.activeElement), overflowY: cs.overflowY };
  });
  const omOk = !om.hidden && om.items >= 2 && om.text.includes("+2") && om.left >= 7.5 && om.right <= om.vw - 7.5 && om.top >= 7.5 && om.bottom <= om.vh - 7.5 && om.focusedInside;
  check(`${tag} overflow menu|positioned within viewport margin >=8px + focus`, omOk, JSON.stringify(om));
  await shot(page, cfg, "overflow-open");
  let trapped = true;
  for (let i = 0; i < 4; i++) { await page.keyboard.press("Tab"); trapped = trapped && await page.evaluate(() => document.getElementById("overflowmenu").contains(document.activeElement)); }
  await page.keyboard.press("Escape");
  const omClosed = await page.evaluate(() => ({ hidden: document.getElementById("overflowmenu").classList.contains("hidden"), focus: document.activeElement?.id, expanded: document.getElementById("overflowbtn").getAttribute("aria-expanded") }));
  check(`${tag} overflow menu|Tab trapped, Esc closes & restores focus`, trapped && omClosed.hidden && omClosed.focus === "overflowbtn" && omClosed.expanded === "false", JSON.stringify({ trapped, omClosed }));
  await page.click("#overflowbtn");
  await page.evaluate(() => document.querySelector("#overflowmenu .sitem")?.click());
  const picked = await page.evaluate(() => ({ hidden: document.getElementById("overflowmenu").classList.contains("hidden"), active: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid"), title: document.getElementById("thread-title")?.textContent }));
  check(`${tag} overflow menu|item switches active tab`, picked.hidden && picked.active === "t5" && picked.title.includes("Linux"), JSON.stringify(picked));
  const tabsOverflow = await page.evaluate(inPage.layout);
  check(`${tag} tabs|no 18-32px slivers at tab-overflow (>=44px) + no clipped spinner`, tabsOverflow.tabs.every((t) => t.w >= 44) && tabsOverflow.tabs.every((t) => !t.spinClipped), tabsOverflow.tabs.map((t) => `${t.tid}:${Math.round(t.w)}${t.spinClipped ? "!" : ""}`).join(","));

  // slash popup
  await goto("state=slash");
  const sp = await page.evaluate(() => {
    const spEl = document.getElementById("slashpop"); const c = document.getElementById("composer"); const chat = document.querySelector(".chatcard"); const send = document.getElementById("send");
    const sb = spEl.getBoundingClientRect(), cb = c.getBoundingClientRect(), chb = chat.getBoundingClientRect(), sdb = send.getBoundingClientRect();
    const rows = [...spEl.querySelectorAll(".srow2")].map((r) => r.getBoundingClientRect());
    const overlap = rows.some((r, i) => i > 0 && rows[i - 1].bottom > r.top + 0.5);
    return { hidden: spEl.classList.contains("hidden"), sb: sb.toJSON(), cb: cb.toJSON(), chb: chb.toJSON(), sdb: sdb.toJSON(), rows: rows.length, rowMinH: Math.min(...rows.map((r) => r.height)), overlap, overflowY: getComputedStyle(spEl).overflowY, vh: innerHeight, vw: innerWidth, focused: document.getElementById("composer").classList.contains("focused") };
  });
  const spOk = !sp.hidden && sp.rows >= 3 && sp.rowMinH >= 30 && !sp.overlap && sp.sb.bottom <= sp.cb.top + 0.5 && sp.sb.right <= sp.chb.right + 1 && sp.sb.left >= sp.chb.left - 1 && sp.cb.bottom <= sp.chb.bottom + 1 && sp.cb.bottom <= sp.vh + 1 && sp.sdb.right <= sp.cb.right + 1 && sp.sdb.bottom <= sp.cb.bottom + 1 && sp.focused;
  check(`${tag} slash popup|no row overlap, no composer overlap, send visible`, spOk, JSON.stringify({ sbBottom: sp.sb.bottom, cbTop: sp.cb.top, chatBottom: sp.chb.bottom, vh: sp.vh, rowMinH: sp.rowMinH, overlap: sp.overlap, overflowY: sp.overflowY }));
  await shot(page, cfg, "slash");
  const scrollable = sp.rows >= 3 && sp.sb.height > 0;
  check(`${tag} slash popup|bounded height scrolls when clipped`, scrollable, `h=${Math.round(sp.sb.height)} rows=${sp.rows}`);

  // running + stop button + Esc stop
  await goto("state=running");
  const runBefore = await page.evaluate(() => ({
    hspin: !document.getElementById("hspin").classList.contains("hidden"),
    runrow: !!document.getElementById("runrow"),
    queued: !document.getElementById("queuedbar").classList.contains("hidden"),
    on: document.getElementById("send").classList.contains("on"),
    stop: !!document.querySelector('#send svg path[d*="M13 3H3V13H13V3Z"]'),
    label: document.getElementById("statelabel")?.textContent || "",
  }));
  await shot(page, cfg, "running");
  await page.click("#send");
  const runAfter = await page.evaluate(() => ({
    hspinHidden: document.getElementById("hspin").classList.contains("hidden"),
    runrow: !!document.getElementById("runrow"),
    queuedHidden: document.getElementById("queuedbar").classList.contains("hidden"),
    arrow: !!document.querySelector('#send svg path[d*="M8 12.5V3.5"]'),
    label: document.getElementById("statelabel")?.textContent || "",
    out: document.getElementById("stateout")?.textContent || "",
  }));
  check(`${tag} stop|Stop button stops a running stream`, runBefore.hspin && runBefore.runrow && runBefore.queued && runBefore.on && runBefore.stop && runAfter.hspinHidden && !runAfter.runrow && runAfter.queuedHidden && runAfter.arrow && (cfg.width < 960 || (runAfter.label === "complete" && runAfter.out.includes("done"))), JSON.stringify({ runBefore, runAfter }));
  await goto("state=running");
  await page.evaluate(() => document.body.focus());
  await page.keyboard.press("Escape");
  const escStop = await page.evaluate(() => ({
    hspinHidden: document.getElementById("hspin").classList.contains("hidden"),
    runrow: !!document.getElementById("runrow"),
    queuedHidden: document.getElementById("queuedbar").classList.contains("hidden"),
  }));
  check(`${tag} stop|Escape stops running stream`, escStop.hspinHidden && !escStop.runrow && escStop.queuedHidden, JSON.stringify(escStop));

  // error state + Moore dot
  await goto("state=error");
  const errState = await page.evaluate(() => {
    const err = document.querySelector(".err"); const eb = err?.getBoundingClientRect(); const chat = document.querySelector(".chatcard").getBoundingClientRect();
    const dot = document.querySelector("#rbody .cdot .dot");
    const tmp = document.createElement("div"); tmp.style.background = "var(--danger)"; document.body.appendChild(tmp); const danger = getComputedStyle(tmp).backgroundColor; tmp.remove();
    return { vis: !!err && err.getClientRects().length > 0, inside: eb ? (eb.right <= chat.right + 1 && eb.left >= chat.left - 1) : false, dot: dot ? getComputedStyle(dot).backgroundColor : null, danger, hasRetry: err?.textContent.includes("Retry") };
  });
  check(`${tag} error|card visible + Moore Checks dot reflects error danger`, errState.vis && errState.inside && errState.hasRetry && (cfg.width < 960 || errState.dot === errState.danger), JSON.stringify(errState));
  await shot(page, cfg, "error");
  await goto("state=running");
  const runDot = await page.evaluate(() => {
    const dot = document.querySelector("#rbody .cdot .dot");
    const tmp = document.createElement("div"); tmp.style.background = "var(--accent)"; document.body.appendChild(tmp); const accent = getComputedStyle(tmp).backgroundColor; tmp.remove();
    return { dot: dot ? getComputedStyle(dot).backgroundColor : null, accent };
  });
  check(`${tag} moore|Checks dot reflects calling_tool accent`, cfg.width < 960 || runDot.dot === runDot.accent, JSON.stringify(runDot));

  // inspector-subagents state
  await goto("state=inspector-subagents");
  const subState = await page.evaluate(() => {
    const active = document.querySelector(".rhead .pill.active")?.getAttribute("data-rtab");
    const rows = [...document.querySelectorAll("#rbody .subrow")].map((r) => { const rb = r.querySelector(".rbtn")?.getBoundingClientRect(); const meta = r.querySelector(".submeta")?.getBoundingClientRect(); return { hasReply: !!rb, right: rb?.right, width: rb?.width, metaRight: meta?.right }; });
    return { active, rows, text: document.getElementById("rbody")?.textContent || "" };
  });
  const alignOk = subState.active === "subagents" && subState.rows.length === 3 && subState.rows.every((r) => r.hasReply) &&
    subState.rows.every((r) => Math.abs(r.right - subState.rows[0].right) < 1 && Math.abs(r.width - subState.rows[0].width) < 1 && Math.abs(r.metaRight - subState.rows[0].metaRight) < 1);
  check(`${tag} state|inspector-subagents opens subagents tab + aligned rows with Reply`, alignOk, JSON.stringify(subState));

  // Confirm destructive styling + Esc restore
  await goto("state=confirm");
  const conf = await page.evaluate(() => ({
    scrim: !document.getElementById("scrim").classList.contains("hidden"),
    dlg: !document.getElementById("confirmdlg").classList.contains("hidden"),
    text: document.getElementById("confirmdlg").textContent,
    clearPrimary: document.getElementById("confirmyes").classList.contains("primary"),
    cancelPrimary: document.getElementById("confcancel").classList.contains("primary"),
    focus: document.activeElement?.id,
    role: document.getElementById("confirmdlg").getAttribute("role"),
    modal: document.getElementById("confirmdlg").getAttribute("aria-modal"),
  }));
  check(`${tag} confirm|destructive non-primary, Cancel primary + focused`, conf.scrim && conf.dlg && conf.text.includes("Clear transcript") && !conf.clearPrimary && conf.cancelPrimary && conf.focus === "confcancel" && conf.role === "alertdialog" && conf.modal === "true", JSON.stringify(conf));
  await shot(page, cfg, "confirm");

  // modal focus trap + shortcut blocking (on confirm, search, connect, overflow covered)
  let confTrapped = true;
  for (let i = 0; i < 5; i++) { await page.keyboard.press("Tab"); confTrapped = confTrapped && await page.evaluate(() => document.getElementById("confirmdlg").contains(document.activeElement)); }
  await page.keyboard.press("Shift+Tab");
  confTrapped = confTrapped && await page.evaluate(() => document.getElementById("confirmdlg").contains(document.activeElement));
  const tabsBefore = await page.evaluate(() => document.querySelectorAll(".tabs .tab").length);
  await page.keyboard.press("Control+n");
  await page.keyboard.press("Control+w");
  const afterShortcut = await page.evaluate(() => ({ tabs: document.querySelectorAll(".tabs .tab").length, dlgOpen: !document.getElementById("confirmdlg").classList.contains("hidden") }));
  check(`${tag} modal|confirm trap Tab + blocks Ctrl+N/Ctrl+W`, confTrapped && afterShortcut.tabs === tabsBefore && afterShortcut.dlgOpen, JSON.stringify({ confTrapped, tabsBefore, afterShortcut }));
  await page.keyboard.press("Escape");
  const confClosed = await page.evaluate(() => ({ hidden: document.getElementById("confirmdlg").classList.contains("hidden"), focus: document.activeElement?.id }));
  check(`${tag} modal|Esc closes confirm + restores focus`, confClosed.hidden && confClosed.focus === "threadmenubtn", JSON.stringify(confClosed));

  // search modal
  const searchOpener = await page.evaluate(() => document.activeElement?.id || "BODY");
  await page.keyboard.press("Control+k");
  const searchOpen = await page.evaluate(() => ({ open: !document.getElementById("searchmodal").classList.contains("hidden"), focus: document.activeElement?.id, hits: document.querySelectorAll("#searchhits .sitem").length, role: document.getElementById("searchmodal").getAttribute("role"), label: document.querySelector('label[for="searchinput"]')?.textContent }));
  let searchTrapped = true;
  for (let i = 0; i < 6; i++) { await page.keyboard.press("Tab"); searchTrapped = searchTrapped && await page.evaluate(() => document.getElementById("searchmodal").contains(document.activeElement)); }
  const tabsBeforeSearch = await page.evaluate(() => document.querySelectorAll(".tabs .tab").length);
  await page.keyboard.press("Control+n");
  await page.keyboard.press("Control+w");
  const shortcutSearch = await page.evaluate(() => ({ tabs: document.querySelectorAll(".tabs .tab").length, open: !document.getElementById("searchmodal").classList.contains("hidden") }));
  check(`${tag} search|opens with focus, label, role dialog, traps Tab, blocks Ctrl+N/W`, searchOpen.open && searchOpen.focus === "searchinput" && searchOpen.hits > 0 && searchOpen.role === "dialog" && searchOpen.label === "Search threads" && searchTrapped && shortcutSearch.tabs === tabsBeforeSearch && shortcutSearch.open, JSON.stringify({ searchOpen, searchTrapped, shortcutSearch }));
  await shot(page, cfg, "search");
  await page.keyboard.press("Escape");
  const searchClosed = await page.evaluate(() => ({ hidden: document.getElementById("searchmodal").classList.contains("hidden"), focus: document.activeElement?.id || "BODY" }));
  check(`${tag} search|Esc closes + restores focus`, searchClosed.hidden && searchClosed.focus === searchOpener, JSON.stringify({ searchOpener, searchClosed }));
  await page.keyboard.press("Control+k");
  await page.fill("#searchinput", "Privacy");
  await page.keyboard.press("Enter");
  const jumped = await page.evaluate(() => ({ hidden: document.getElementById("searchmodal").classList.contains("hidden"), active: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid"), title: document.getElementById("thread-title")?.textContent }));
  check(`${tag} search|Enter activates first result and switches thread`, jumped.hidden && jumped.active === "t3" && jumped.title.includes("Privacy"), JSON.stringify(jumped));
  await goto("state=default");
  await page.keyboard.press("Control+k");
  await page.fill("#searchinput", "oracle");
  await page.keyboard.press("Enter");
  const childJump = await page.evaluate(() => ({ hidden: document.getElementById("searchmodal").classList.contains("hidden"), flash: !!document.querySelector(".jumpflash"), nid: document.querySelector(".jumpflash")?.getAttribute("data-nid"), focused: document.activeElement?.getAttribute("data-nid") }));
  check(`${tag} search|Enter jumps to matching subagent node`, childJump.hidden && childJump.flash && childJump.nid === "n2", JSON.stringify(childJump));

  // connect dialog
  await goto("state=connect");
  const conn = await page.evaluate(() => ({
    open: !document.getElementById("connectdlg").classList.contains("hidden"),
    focus: document.activeElement?.id,
    role: document.getElementById("connectdlg").getAttribute("role"),
    providers: document.querySelectorAll("#connectdlg [data-provider]").length,
    checked: document.querySelector("#connectdlg [data-provider][aria-checked='true']")?.getAttribute("data-provider"),
    label: document.querySelector('label[for="connkey"]')?.textContent,
  }));
  await page.click('#connectdlg [data-provider="opencode-go"]');
  const connPick = await page.evaluate(() => ({ checked: document.querySelector("#connectdlg [data-provider][aria-checked='true']")?.getAttribute("data-provider"), primary: document.querySelector("#connectdlg [data-provider='opencode-go']").classList.contains("primary") }));
  await page.click("#connsave");
  const connEmpty = await page.evaluate(() => document.getElementById("connstatus").textContent);
  await page.fill("#connkey", "not-a-real-key");
  await page.click("#connsave");
  const connSave = await page.evaluate(() => ({ val: document.getElementById("connkey").value, status: document.getElementById("connstatus").textContent, ls: Object.keys(localStorage).length }));
  check(`${tag} connect|dialog opens, provider radios work, key not stored`, conn.open && conn.focus === "conncancel" && conn.role === "dialog" && conn.providers === 3 && conn.checked === "openrouter" && conn.label === "API key" && connPick.checked === "opencode-go" && connPick.primary && connEmpty.includes("Enter an API key") && connSave.val === "" && connSave.status.includes("not stored") && connSave.ls === 0, JSON.stringify({ conn, connPick, connEmpty, connSave }));
  await shot(page, cfg, "connect");
  let connTrapped = true;
  for (let i = 0; i < 6; i++) { await page.keyboard.press("Tab"); connTrapped = connTrapped && await page.evaluate(() => document.getElementById("connectdlg").contains(document.activeElement)); }
  const connExpectedOpener = await page.evaluate(() => document.getElementById("modelbtn").getClientRects().length > 0 ? "modelbtn" : "menubtn");
  await page.keyboard.press("Escape");
  const connClosed = await page.evaluate(() => ({ hidden: document.getElementById("connectdlg").classList.contains("hidden"), focus: document.activeElement?.id }));
  check(`${tag} connect|trap Tab + Esc closes & restores focus`, connTrapped && connClosed.hidden && connClosed.focus === connExpectedOpener, JSON.stringify({ connTrapped, connClosed, connExpectedOpener }));

  // dead controls + menus + tab switch + tabs keyboard
  await goto("state=default");
  await page.click("#menubtn");
  const appmenu = await page.evaluate(() => ({ open: !document.getElementById("appmenu").classList.contains("hidden"), items: document.querySelectorAll("#appmenu .sitem").length, focusedInside: document.getElementById("appmenu").contains(document.activeElement) }));
  await page.keyboard.press("Escape");
  const appMenuClosed = await page.evaluate(() => ({ hidden: document.getElementById("appmenu").classList.contains("hidden"), focus: document.activeElement?.id }));
  check(`${tag} controls|titlebar menu opens + lists actions + Esc restores focus`, appmenu.open && appmenu.items >= 5 && appmenu.focusedInside && appMenuClosed.hidden && appMenuClosed.focus === "menubtn", JSON.stringify({ appmenu, appMenuClosed }));
  const cap = await page.evaluate(() => [...document.querySelectorAll(".capbtn")].map((b) => ({ disabled: b.disabled, aria: b.getAttribute("aria-disabled"), title: b.getAttribute("title") })));
  check(`${tag} controls|mock window controls disabled with explanation`, cap.length === 3 && cap.every((c) => c.disabled && c.aria === "true" && c.title), JSON.stringify(cap));
  await page.click("#threadmenubtn");
  const threadMenu = await page.evaluate(() => ({ open: !document.getElementById("threadmenu").classList.contains("hidden"), items: document.querySelectorAll("#threadmenu .sitem").length, focusedInside: document.getElementById("threadmenu").contains(document.activeElement) }));
  await page.keyboard.press("Escape");
  check(`${tag} controls|thread ellipsis menu wired + focus`, threadMenu.open && threadMenu.items >= 3 && threadMenu.focusedInside, JSON.stringify(threadMenu));
  await page.click("#threadmenubtn");
  await page.evaluate(() => document.querySelector('#threadmenu [data-thread="pin"]').click());
  const pinState = await page.evaluate(() => ({ t1Pinned: document.querySelector('.tabs .tab[data-tid="t1"]')?.classList.contains("pinned"), pinned: document.querySelectorAll(".tabs .tab.pinned").length }));
  await page.click("#threadmenubtn");
  await page.evaluate(() => document.querySelector('#threadmenu [data-thread="pin"]').click());
  const pinBack = await page.evaluate(() => document.querySelectorAll(".tabs .tab.pinned").length);
  check(`${tag} controls|thread menu pin toggles`, pinState.t1Pinned === false && pinState.pinned === 0 && pinBack === 1, JSON.stringify({ pinState, pinBack }));
  await page.click("#threadmenubtn");
  await page.evaluate(() => document.querySelector('#threadmenu [data-thread="clear"]').click());
  const clearDlg = await page.evaluate(() => ({ open: !document.getElementById("confirmdlg").classList.contains("hidden"), focus: document.activeElement?.id }));
  await page.click("#confcancel");
  check(`${tag} controls|thread menu Clear transcript opens confirm (Cancel keeps data)`, clearDlg.open && clearDlg.focus === "confcancel" && (await page.evaluate(() => document.querySelectorAll(".scard").length)) === 3, JSON.stringify(clearDlg));
  // tab stream switch
  const cardsBefore = await page.evaluate(() => document.querySelectorAll('[data-testid="session-card"]').length);
  await page.click('.tab[data-tid="t2"]');
  const t2 = await page.evaluate(() => ({ cards: document.querySelectorAll('[data-testid="session-card"]').length, title: document.getElementById("thread-title")?.textContent, active: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid") }));
  await page.click('.tab[data-tid="t1"]');
  const t1 = await page.evaluate(() => ({ cards: document.querySelectorAll('[data-testid="session-card"]').length, active: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid") }));
  check(`${tag} controls|tab click switches stream content`, cardsBefore === 3 && t2.cards === 1 && t2.title.includes("Moore Eval") && t2.active === "t2" && t1.cards === 3 && t1.active === "t1", JSON.stringify({ cardsBefore, t2, t1 }));
  // tab roles + arrow keys
  await page.evaluate(() => document.querySelector(".tabs .tab.active")?.focus());
  await page.keyboard.press("ArrowRight");
  const tabRole = await page.evaluate(() => ({
    tablist: document.getElementById("tabs").getAttribute("role"),
    tabs: [...document.querySelectorAll(".tabs .tab")].map((t) => ({ role: t.getAttribute("role"), sel: t.getAttribute("aria-selected"), ti: t.getAttribute("tabindex") })),
    active: document.querySelector(".tabs .tab.active")?.getAttribute("data-tid"),
    focusActive: document.activeElement === document.querySelector(".tabs .tab.active"),
  }));
  check(`${tag} a11y|tab roles/roving tabindex + ArrowRight switches`, tabRole.tablist === "tablist" && tabRole.tabs.every((t) => t.role === "tab") && tabRole.tabs.filter((t) => t.ti === "0").length === 1 && tabRole.active === "t2" && tabRole.focusActive, JSON.stringify(tabRole));
  await page.click('.tab[data-tid="t1"]');
  // composer chrome controls
  await page.click("#cmdsbtn");
  const cmds = await page.evaluate(() => ({ slash: !document.getElementById("slashpop").classList.contains("hidden"), value: document.getElementById("cinput").value, rows: document.querySelectorAll("#slashpop .srow2").length }));
  await page.keyboard.press("Escape");
  await page.click("#cuebtn");
  const cueOpen = await page.evaluate(() => ({ open: !document.getElementById("cuemenu").classList.contains("hidden"), items: document.querySelectorAll("#cuemenu .sitem").length }));
  await page.evaluate(() => document.querySelector('#cuemenu [data-cue-role="Hephaestus"]').click());
  const cueAfter = await page.evaluate(() => document.getElementById("cuebtn").textContent);
  await page.click("#effortbtn");
  const effortAfter = await page.evaluate(() => document.getElementById("effortbtn").textContent);
  check(`${tag} controls|Commands, session cue, effort controls wired`, cmds.slash && cmds.value === "/" && cmds.rows === 5 && cueOpen.open && cueOpen.items === 2 && cueAfter.includes("Hephaestus") && effortAfter.includes("Medium"), JSON.stringify({ cmds, cueOpen, cueAfter, effortAfter }));
  // plugins heading + toggle
  if (cfg.width < 960) await page.click("#rpbtn");
  await page.click('[data-rtab="plugins"]');
  const plugins = await page.evaluate(() => {
    const h = document.getElementById("pluginsheading");
    const first = document.querySelector("#rbody [data-plugin]");
    const before = first?.getAttribute("aria-checked");
    first?.click();
    return { heading: h?.textContent, rows: document.querySelectorAll("#rbody [data-plugin]").length, before, after: first?.getAttribute("aria-checked"), badWord: document.getElementById("rbody").textContent.includes("Autism") };
  });
  check(`${tag} plugins|clean heading + toggle switches`, plugins.heading === "Plugins" && plugins.rows === 4 && !plugins.badWord && plugins.before !== plugins.after, JSON.stringify(plugins));
  if (cfg.width < 960) await page.click("#rpclose");
  // projinput Escape preserves replyTarget
  if (cfg.width < 960) { await page.click("#rpbtn"); await page.click('[data-rtab="moore"]'); await page.click("#rpclose"); } else await page.click('[data-rtab="moore"]');
  await page.evaluate(() => document.querySelector('[data-testid="reply-btn"]').click());
  await page.click("#addprojbtn");
  await page.fill("#projinput", "abc");
  await page.press("#projinput", "Escape");
  const projEsc = await page.evaluate(() => ({ shelf: !document.getElementById("rshelf").classList.contains("hidden"), input: !!document.getElementById("projinput"), focus: document.activeElement?.id }));
  check(`${tag} controls|Escape in project input preserves ReplyTarget + restores focus`, projEsc.shelf && !projEsc.input && projEsc.focus === "addprojbtn", JSON.stringify(projEsc));
  await page.click("#rshelf-x");

  // right panel tabs keyboard + drawer behavior at narrow
  const drawerAlreadyOpen = cfg.width < 960 && await page.evaluate(() => document.getElementById("rightpanel").classList.contains("drawer") && !document.getElementById("rightpanel").classList.contains("hidden"));
  if (drawerAlreadyOpen) await page.click("#rpclose");
  if (cfg.width >= 960) {
    await page.click('[data-rtab="moore"]');
    await page.evaluate(() => document.querySelector(".rhead .pill.active")?.focus());
    await page.keyboard.press("ArrowRight");
    const rkeys = await page.evaluate(() => ({ active: document.querySelector(".rhead .pill.active")?.getAttribute("data-rtab"), role: document.getElementById("rbody").getAttribute("role"), tablist: document.querySelector(".rhead").getAttribute("role") }));
    check(`${tag} a11y|right panel tabs role/ArrowRight`, rkeys.active === "subagents" && rkeys.role === "tabpanel" && rkeys.tablist === "tablist", JSON.stringify(rkeys));
    await page.click("#rpbtn");
    const rpHidden = await page.evaluate(() => ({ hidden: document.getElementById("rightpanel").classList.contains("hidden"), exp: document.getElementById("rpbtn").getAttribute("aria-expanded") }));
    await page.click("#rpbtn");
    check(`${tag} right panel|toggle hides/shows + aria-expanded`, rpHidden.hidden && rpHidden.exp === "false", JSON.stringify(rpHidden));
  } else {
    await page.click("#rpbtn");
    const dOpen = await page.evaluate(() => {
      const rp = document.getElementById("rightpanel"); const b = rp.getBoundingClientRect();
      return { cls: rp.classList.contains("drawer"), hidden: rp.classList.contains("hidden"), scrim: !document.getElementById("drawerscrim").classList.contains("hidden"), inView: b.left >= 0 && b.right <= innerWidth + 1 && b.top >= 0 && b.bottom <= innerHeight + 1, exp: document.getElementById("rpbtn").getAttribute("aria-expanded") };
    });
    await shot(page, cfg, "drawer-open");
    await page.keyboard.press("Escape");
    const dEsc = await page.evaluate(() => ({ hidden: document.getElementById("rightpanel").classList.contains("hidden"), scrim: document.getElementById("drawerscrim").classList.contains("hidden") }));
    await page.click("#rpbtn");
    await page.mouse.click(8, 300);
    const dScrim = await page.evaluate(() => document.getElementById("rightpanel").classList.contains("hidden") && document.getElementById("drawerscrim").classList.contains("hidden"));
    await page.click("#rpbtn");
    await page.click("#rpclose");
    const dClose = await page.evaluate(() => document.getElementById("rightpanel").classList.contains("hidden"));
    check(`${tag} drawer|scrim + Esc + outside dismiss + close`, dOpen.cls && !dOpen.hidden && dOpen.scrim && dOpen.inView && dOpen.exp === "true" && dEsc.hidden && dEsc.scrim && dScrim && dClose, JSON.stringify({ dOpen, dEsc, dScrim, dClose }));
  }

  // screenshots of remaining states
  for (const [q2, name] of [["state=goal", "goal"], ["state=inspector-plugins", "plugins"], ["state=replying", "replying"], ["state=threads-collapsed", "collapsed"]]) {
    await goto(q2);
    await shot(page, cfg, name);
  }
  await context.close();
}

// reduced motion check
{
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, reducedMotion: "reduce" });
  const page = await context.newPage();
  await page.goto(`${base}?state=running`, { waitUntil: "networkidle" });
  await page.evaluate(() => document.fonts?.ready);
  const rm = await page.evaluate(() => {
    const spin = document.querySelector("#runrow .spin") || document.querySelector(".spin");
    const cs = spin ? getComputedStyle(spin) : null;
    const btn = document.querySelector("#send");
    return { animationName: cs?.animationName, animationDuration: cs?.animationDuration, transitionDuration: btn ? getComputedStyle(btn).transitionDuration : null };
  });
  check("reduced-motion|spinner stops and transitions collapse", rm.animationName === "none" && parseFloat(rm.transitionDuration || "0") <= 0.001, JSON.stringify(rm));
  await page.screenshot({ path: path.join(SHOTS_DIR, "1280x800-reduced-motion-running.png"), fullPage: false });
  await context.close();
}

await browser.close();
server.close();

const passed = results.filter((r) => r.ok).length;
const failed = results.length - passed;
fs.writeFileSync(path.join(EVIDENCE_DIR, "action-log.json"), JSON.stringify({ ranAt: new Date().toISOString(), browser: CHROME, configs: CONFIGS, results }, null, 2));
fs.writeFileSync(path.join(EVIDENCE_DIR, "qa-summary.json"), JSON.stringify({ total: results.length, passed, failed, configs: CONFIGS.map((c) => c.name), shotsDir: SHOTS_DIR }, null, 2));
const md = [
  "# SWARM 2-A Preview Visual QA Evidence",
  "",
  `- Ran: ${new Date().toISOString()}`,
  `- Configs: ${CONFIGS.map((c) => c.name).join(", ")}`,
  `- Checks: ${passed}/${results.length} passed, ${failed} failed`,
  `- Screenshots: ${SHOTS_DIR}`,
  `- Action log: ${path.join(EVIDENCE_DIR, "action-log.json")}`,
  "",
  "| Result | Action | Detail |",
  "|---|---|---|",
  ...results.map((r) => `| ${r.ok ? "PASS" : "FAIL"} | ${r.action.replace(/\|/g, "\\|")} | ${r.detail.replace(/\|/g, "\\|").slice(0, 300)} |`),
].join("\n");
fs.writeFileSync(path.join(EVIDENCE_DIR, "qa-report.md"), md + "\n");
console.log(`\nSUMMARY ${passed}/${results.length} passed, ${failed} failed`);
if (failed > 0) process.exit(1);
