# Visual QA plugin

`plugin.json` exposes the `visual-qa` skill. The rendered-surface checks for the static
OmO Desktop preview live beside it:

- `bun plugins/plugin-visual-qa/qa-preview.mjs` — headless Chromium (Playwright Core)
  QA run at 1280x800/200% zoom (640x400 CSS viewport at 2x DPR), 390x844, 640x400 and
  1280x800. It verifies overflow/clipping, tab targets, overflow menu placement, slash
  popup geometry, modal focus traps/restore, keyboard shortcuts, Stop/Escape wiring,
  contrast, reduced motion and writes screenshots plus `action-log.json` and
  `qa-report.md` to `EVIDENCE_DIR` (default: local mirror `swarm2-a-evidence`).
- `bun test plugins/plugin-visual-qa` — static token/contrast and wiring contracts for
  `docs/ui-review/preview/index.html` that run without a browser.

Environment overrides: `PLAYWRIGHT_CORE_PATH` (defaults to the cached QA tool copy),
`CHROME_PATH` (defaults to `/usr/bin/google-chrome`), `EVIDENCE_DIR`. The QA script
serves the repository over an ephemeral loopback port and also aliases `/assets/fonts/`
to `crates/omo-desktop/assets/fonts/` so the preview can be served from other roots.
