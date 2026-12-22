# Round 5 Review — OpenAI Frontend Tech Lead: PR #2 OmO Desktop UI (HEAD `4b5a59a`)

**Verdict: FAIL — changes requested** · Review Round 5 of 10+ (second frontend pass) · `dev-feat-opencode-desktop-ui` · Counts: **P0 = 0 · P1 = 7 · P2 = 8**

**Method / limits.** Read-only at `4b5a59a`. `git diff be8d2d1..HEAD --stat` (+2031/−? `main.rs`, `icons.rs`, `app.rs` 140, `preview/index.html` new 246). Targeted greps/slices only; no builds, no app launch. **r06 screenshots are byte-identical (md5) to r04/r05** (`r06-light` = `r04-light` = `4b1704e…`, ditto dark/narrow/slash) — the Playwright mirror was not re-rendered and `preview/index.html` still encodes the old CSS (`.chead{height:48px; padding:0 10px 0 12px}`, `.col{width:min(696px, calc(100% - 32px))}`), so r06 proves nothing about the code below. Verified from code at `4b5a59a`; r06-narrow is 882×374 PNG.

## Round-1 P0 verification at `4b5a59a`

| ID | Round-1 P0 | Status | Evidence |
|---|---|---|---|
| P0-1 | Icon root `fill="none"` | **Fixed** | `icons.rs:44` root `<svg … fill="none">`; cache bounded `icons.rs:81` (`textures.clear()`). |
| P0-2 | Zero panel separators | **Fixed** | `main.rs:311` `noninteractive.bg_stroke = NONE`; `show_separator_line(false)` at `1147` (titlebar), `1246` (sidebar), `1343` (right), `1611` (composer dock). Residual P2-1. |
| P0-3 | Flat sidebar, 28pt rows, 16pt chips | **Partial** | Flat `Frame::default().fill(p.page)` (`1249`), rows 28 (`1192`), 16pt chip (`1202`). Still `exact_width(252)` vs 248, margins L8/R4 vs L11/R3, nav→list `add_space(8)` (`1270`) vs 20, **no `Sessions` header** → P1-5. |
| P0-4 | Unboxed 48pt header | **Partial** | Bordered card gone; row is 10+28+10=48 inside CentralPanel (`1580-1606`). Chip 18 vs 16, title `med(13.5)` vs 13/530, left inset 12 vs 16, no reserved slot → P1-6. |
| P0-5 | Inter 530/670 + OpenMono registered | **Partial** | `inter-med`, `inter-bold`, `open-mono` registered (`268-281`) as `med`/`bold` families. Inter-Medium=500 (not 530), Inter-SemiBold=600 (not 670), `OpenMono-Bold.ttf` shipped but unused → P1-7. |
| P0-6 | 14px / 696pt measure, centered | **Fixed** | `col_w = (avail - 32).min(696)`, `side = (avail - col_w)/2` (`1871-1872`); Body 14 (`330`). Heading weights → P1-3. |
| P0-7 | User bubble `min(82%, 570.5)` r10 | **Fixed** | `set_max_width((col_w * 0.82).min(570.5))`, radius 10, margin 12/8, `prop(14)`, 4pt run gap (`1957-1968`). |

Other Round-1 items re-checked in code: slash overlay keyboard nav ↑↓/Enter (`834-840`), selected row (`877`), focus ring (`881`) and `widget_info` (`892`) **present**; toast (`506-518`), missing-key banner `credential_label.starts_with("MISSING")` (`1625-1633`), error card Retry/Dismiss (`2083-2110`), code-block Copy and user Stop no longer erroring (`app.rs:1579-1584`) present. Tool-row full output/Copy → P1-4. Init-error Retry/Copy/Quit not re-verified this round → P2-8.

## P1 — must fix before Round 6 can pass

| ID | Evidence (`4b5a59a`) | Finding / exact target |
|---|---|---|
| P1-1 | `r06-*.png` md5 = `r04-*.png`; `preview/index.html:39,45` old CSS; `git diff --stat` shows mirror untouched by Wave 7. | **Visual evidence is stale.** Re-render r07 from the mirror synced to current `main.rs` (flat sidebar 252, unboxed header, 696 col, bubble, narrow) — round 5 could not visually confirm any fix. |
| P1-2 | `main.rs:1611` dock frame `inner_margin(12,12,2,12)`; `1692-1696` `ui.set_width(ui.available_width())`; grep `720` only hits `2141` (`default_size([720,580])`). | **Composer is full chat-panel width, not centered/capped at 720pt.** Wrap dock content in a centered column `min(720, chat_w - 24)` with symmetric side margin; keep card fill/border/r10/14pt text. |
| P1-3 | Heading/empty-state labels all `med(…)` (`1057` 17, `1887` 22, `2083` 13); `med` = Inter-Medium 500 (`274-276`). | **No 600/670 hierarchy anywhere** (Round-4 P2-1 still open). H1 17/600, H2 15/600, H3 14/670, H4 14/530; empty-state title 670; body 14/440 lh 22.4. |
| P1-4 | `main.rs:~2003` `summary = format!("· {}", first_chars(&m.content, 240))`; expanded-tool slice `2000-2060` shows no Copy control. | **Tool disclosure rows still hard-truncate at 240 chars and expanded body lacks Copy.** Expanded state must render full output in OpenMono 13/20 inside a copyable block + Copy button; remove the 240-char summary cap (ellipsize visually only). |
| P1-5 | `1248-1249` `exact_width(252)` + `Margin{8,4,2,8}`; `1270` `add_space(8)`; no `Sessions` string in sidebar block. | **Sidebar spec half-applied.** Width 248 (240+8); margins L11/R3/T2/B8; 20pt nav→list gap; add `Sessions` section header (13/440 `#5c5c5c`); active row 13/530 `#161616`, inactive 13/440 `#5c5c5c`. |
| P1-6 | `1580-1601`: `add_space(10)`, chip 18 (`1585`), `med(13.5)` (`1589`), `add_space(12)` left. | **Header deviates from the 48pt CRUMB row.** Chip 16, `/` 13/440 `#808080`, title 13/530 `#161616` ellipsized to pixel width (tooltip), pl/pr 16, fixed 48pt slot (no 10pt spacers), 28×28 ghost dots/spinner/toggle. |
| P1-7 | `269-270` Medium(500)/SemiBold(600) → `med`/`bold`; `OpenMono-Bold.ttf` not inserted; monospace bold unregistered. | **Weight ladder is 500/600, not OpenCode's 440/530/670.** Use 530 for `med` and 670 for `semi` (or remap static instances), register OpenMono-Bold for mono headings/key caps, and audit every `med()` call site so chips/active tab/nav/buttons land on 530/670. |

## P2 — polish

| ID | Evidence | Finding / target |
|---|---|---|
| P2-1 | `main.rs:307` `v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border)`. | Inactive egui widgets can still paint 1px borders; set `Stroke::NONE` and draw intentional dividers explicitly (`#e5e5e5` / dark `#262626`). |
| P2-2 | `letter_for` `373-378`: `find(is_alphanumeric).to_uppercase()`; no emoji/CJK handling. | Emoji-leading titles yield an empty chip; CJK uppercase is a no-op. Fall back to first grapheme (uppercased only for Latin), then `#`/`?`. |
| P2-3 | Titlebar tabs `1186-1210`: chip + `ellipsize(..., 180-38)` + title click, no close affordance. | Add hover close `×` on inactive tabs (28pt hit target) and let tabs grow to the real budget instead of a hard 142pt cap. |
| P2-4 | `2088` `first_chars(err, 400)`; slice `2083-2100` has Retry/Dismiss only in the reviewed block. | Error detail silently truncated at 400 chars; add expandable/copyable full error (or Copy) so provider diagnostics survive. |
| P2-5 | Sidebar row `1192-1204` draws chip + galley only. | No running/unread status dots on session rows; add 8pt status dot (`#5c5c5c` idle / accent busy / unread dot) at row end per OpenCode sidebar. |
| P2-6 | Transitions/Moore lines rendered single-line via `ellipsize` (`1379-1402, 1441-1461`); no hanging indent found. | Long transition text truncates mid-path; wrap to 2 lines with 10pt hanging indent so the arrow and target stay legible. |
| P2-7 | Empty state `med(22)` `1887`; `/` uses `p.text_weaker` `1587`. | 22pt heading is outside the 17/15/13/14 OpenCode scale; pin to 17/600 (or the reference Home title) and confirm `text_weaker` = `#808080`. |
| P2-8 | Init error block `1046-1075` (`"could not start"` `1056`, `set_max_width(520)`); Retry/Copy/Quit buttons not in reviewed slice. | Re-verify init-error copy: Retry / Copy error / Quit, and confirm it renders before the worker starts (nothing else was read this round). |

## 900×470 narrow check — `r06-narrow` and code

**Satisfied at `4b5a59a` (code; screenshot stale).** Below 1180pt both side panels default hidden (`narrow_left_open=false`, `narrow_right_open=false`, `436-441`; `show_left/show_right` `1243, 1339`) so chat gets the full ≥900pt width (≥488pt requirement met). Inspector is reachable from the header `layout-right` toggle (`1599`, toggled `2129-2130`), which docks a 280pt right panel (clamp `280-420`, `1341`) leaving ~620pt chat; opening narrow-left docks 252pt leaving 648pt — both ≥488pt. Caveat: opening a panel is still a dock (chat shrinks) rather than an overlay, and the r06-narrow PNG (882×374, identical to r04-narrow) does not show this state.

## Top 6 must-fix for Round 6

1. **Re-render r07** from a mirror synced to `4b5a59a`; r06 is byte-identical to r04/r05 and cannot gate a round.
2. **Center and cap the composer** at `min(720, chat_w - 24)` inside the bottom dock (P1-2).
3. **Ship the real weight ladder** — 530/670 Inter (remap Medium/SemiBold), register OpenMono-Bold, apply 600/670 to H1–H3, empty-state title, active nav/tab/header (P1-3, P1-7).
4. **Finish the sidebar spec** — 248pt, L11/R3/T2/B8, 20pt nav→list gap, `Sessions` header, 13/530 active rows, status dots (P1-5, P2-5).
5. **Header to CRUMB spec** — fixed 48pt slot, 16pt chip, 13/530 `#161616` title, `#808080` `/`, 16pt insets, 28×28 ghost controls (P1-6).
6. **Tool rows & error card** — drop 240-char tool-summary truncation, render full output with Copy on expand; make the 400-char error expandable/copyable (P1-4, P2-4).

## What improved since Round 1

Icon roots now render stroked (`fill="none"`, bounded cache); all four egui hairlines removed; sidebar is flat with 28pt rows and 16pt gradient chips; chat header is unboxed at 48pt rhythm; Inter-Medium/SemiBold and OpenMono-Regular are embedded as named families; body measure is 14px in a centered 696pt column; user bubble matches `min(82%, 570.5)` r10; 900×470 now hides both side panels by default with Inspector one click away; focus rings and `widget_info` present; toast, missing-key banner, slash ↑↓/Enter navigation, error-card Retry/Dismiss, code-block Copy and non-error Stop all landed. Remaining work is fidelity precision (weights, header, sidebar metrics, composer cap, tool/error disclosure) and refreshed visual evidence.
