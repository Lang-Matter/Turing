import { test, expect } from "bun:test";
import fs from "node:fs";
import path from "node:path";

const PREVIEW = path.resolve(import.meta.dir, "../../docs/ui-review/preview/index.html");
const html = fs.readFileSync(PREVIEW, "utf8");

function parseTheme(selector) {
  const start = html.indexOf(selector + " {");
  const end = html.indexOf("}", start);
  const block = html.slice(start, end);
  const tokens = {};
  for (const m of block.matchAll(/--([a-z0-9-]+):\s*([^;]+);/g)) {
    tokens[m[1]] = m[2].trim();
  }
  return tokens;
}
function lum(hex) {
  const rgb = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  const lin = rgb.map((v) => (v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4)));
  return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
}
function contrast(a, b) {
  const la = lum(a), lb = lum(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

const light = parseTheme(":root");
const dark = parseTheme("body.dark");

test("preview tokens meet WCAG AA text contrast on page, panel, card and selected", () => {
  for (const [theme, t] of [["light", light], ["dark", dark]]) {
    for (const surface of ["page", "panel", "card"]) {
      for (const fg of ["text", "text-base", "text-weak", "text-weaker"]) {
        expect(contrast(t[fg], t[surface])).toBeGreaterThanOrEqual(4.5);
      }
    }
    for (const fg of ["text", "text-base", "text-weak"]) {
      expect(contrast(t[fg], t.selected)).toBeGreaterThanOrEqual(4.5);
    }
    expect(contrast(t["send-fg"], t["send-enabled"])).toBeGreaterThanOrEqual(12);
    expect(contrast(t.text, t["send-disabled"])).toBeGreaterThanOrEqual(4.5);
  }
});

test("preview control borders and idle dot clear non-text 3:1 in both themes", () => {
  for (const [theme, t] of [["light", light], ["dark", dark]]) {
    for (const surface of ["page", "panel", "card"]) {
      expect(contrast(t["control-border"], t[surface])).toBeGreaterThanOrEqual(3);
    }
    expect(contrast(t.neutral, t.card)).toBeGreaterThanOrEqual(3);
    expect(contrast(t.accent, t.panel)).toBeGreaterThanOrEqual(3);
  }
  expect(dark["chip-fg"].toLowerCase()).toBe("#161513");
  expect(dark["panel-hover"].toLowerCase()).toBe("#28241f");
  expect(dark["danger"].toLowerCase()).toBe("#fe6048");
  expect(light["panel-hover"].toLowerCase()).toBe("#ece8de");
  expect(light["warning"].toLowerCase()).toBe("#875900");
  expect(light["danger"].toLowerCase()).toBe("#bd280e");
});

test("preview script wiring references only defined element ids", () => {
  const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
  const referenced = new Set([...html.matchAll(/getElementById\("([^"]+)"\)/g)].map((m) => m[1]));
  const missing = [...referenced].filter((id) => !ids.has(id));
  expect(missing).toEqual([]);
  for (const id of ["menubtn", "threadmenubtn", "overflowbtn", "send", "searchmodal", "confirmdlg", "connectdlg"]) {
    expect(ids.has(id)).toBe(true);
  }
  expect((html.match(/class="capbtn[^"]*"[^>]*disabled aria-disabled="true"/g) || []).length).toBe(3);
  expect(html).not.toMatch(/sk-or-v1-[A-Za-z0-9]{8,}/);
});
