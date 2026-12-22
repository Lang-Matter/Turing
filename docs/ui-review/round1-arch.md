# Round 1 — Architecture, Code Health & UI Performance Audit
`crates/omo-desktop`: `main.rs` 2181 LOC, `icons.rs` 103 LOC. Read-only audit; startup already measured (~310 ms debug to visible window).

## Verdict
Working, compact UI with one real functional defect (P0) and structural/perf debt: a 2181-line file whose 848-line `update()` is both view and controller, and a per-frame path that re-parses markdown, rebuilds egui styles, re-measures text and allocates on nearly every label. No unsafe, threading, or startup problems. Everything below is extractable incrementally — no rewrite needed.

## P0 (1)
- **P0-1 Global Enter key steal** (`main.rs:1973`): composer runs `ui.input_mut(|i| i.consume_key(NONE/COMMAND, Enter))` unconditionally every frame before any focus check; Enter typed in the session-search `TextEdit` is swallowed and, if the composer holds text, sends that text as a prompt. Fix: drive send from the composer `TextEdit` response only (`resp.lost_focus()` with Enter, or `resp.has_focus() && key_pressed(Enter)`), never `consume_key`; keep Shift+Enter as newline.

## P1 (6)
- **P1-1 Monolithic `update()`** (`main.rs:1319-2156`, 848 lines): all panels, menus, modals, window chrome and action dispatch inline; no component seam, no testable UI logic. See split plan.
- **P1-2 Markdown re-parsed every frame** (`render_markdown`, 792-873): every assistant message re-split into `Vec<String>`, re-run through `inline_job` (per-char loop + `TextFormat` clones) into fresh `LayoutJob`s each repaint — O(total transcript) per frame. Cache per-message `LayoutJob`s keyed by content hash in `ctx.memory`/`FrameCache`.
- **P1-3 `apply_style` every frame** (`main.rs:1348`): rebuilds `Visuals` and re-inserts 4 `text_styles` every repaint. Gate on `theme != self.applied_theme` (`applied_theme: Option<&'static str>`).
- **P1-4 Eager full `build_snapshot`** (`main.rs:167-245`): clones all `messages`, `agents`, `plugins`, `todos`, calls `status_report()`/`doctor_report()`, and renders `mermaid()`/`dot()` strings even when the diagram is closed; 4 resulting fields are never read (P2-1). Borrow/Arc cheap fields, compute diagram text lazily.
- **P1-5 Icon cache keying + unbounded growth** (`icons.rs::texture`): key `format!("{name}|{px}|{color}")` allocates a String on every paint (~30/frame); hover swaps color and DPI changes `px`, minting new textures with no eviction (theme × hover × DPI leak), and `render_texture` recomputes `px` separately and re-parses SVG on each miss. Use a typed key `(name: &'static str, px: u16, rgba: [u8; 4])`, zero-alloc lookup, single `px` computation (`ppp`, not `ppp.max(1.0)`), generation/LRU sweep.
- **P1-6 Per-frame text/alloc churn**: `first_chars` (17 sites) and `letter_for` (4) allocate Strings per label per frame; 7 sites lay out text twice (`layout_no_wrap` to measure, then `painter.text`/`galley` again — `toolbar_text_button`, `custom_button`, `session_row`, session tabs, suggestions, help rows); session filter does `to_lowercase()` on query + every session each frame; `RichText::new(&String)` clones at 56 sites; `snap.theme.clone()`, `events…collect::<Vec<_>>()`, suggestion `Vec`, agent `ids: Vec<&str>`, `agent_label.clone()` per frame. Precompute display strings in Snapshot, measure once into `Galley`, lowercase once on change.

## P2 (7)
- **P2-1 Dead code / warnings**: `UiAction::ShowDiagram` never constructed (only matched in reducer), `IconSet::has` unused, `Snapshot::{cwd, session_count, todos, durable_tasks}` never read (still computed each refresh). Delete or wire up.
- **P2-2 Duplicated primitives**: 7 copies of "allocate full-width row + hover rect + leading icon/label" (nav, session, both menu items, suggestion, help row, plugin row, prompt row); `draw_app_menu` and `draw_session_menu` are twin builders (backdrop + Area + Frame + item closure); 10+ inline `Frame::default().fill/.stroke/.corner_radius` cards; send/close/window buttons hand-rolled instead of shared.
- **P2-3 Scroll/ID sprawl**: only `chat_scroll`, `sessions_scroll`, `right_scroll` have `id_salt`; diagram and help `ScrollArea`s are unsalted; `Area`/`Window` ids are string literals in 4 places. Centralize all ids/salts in `ui/ids.rs` so componentization cannot collide.
- **P2-4 Spinner cadence / idle repaint**: no idle repaint loop found (good) — only the 70 ms `request_repaint_after` while `running`, which quantizes `ring_spinner` to ~14 fps. Split: 16 ms repaint while running, 70 ms only for worker polling.
- **P2-5 Dual modal state**: `show_diagram`/`show_help` copied into local `open` then written back; window identity comes from the display title. Use explicit `.id(Id::new(ids::DIAGRAM))` and keep open state in one place.
- **P2-6 Input locking**: no nested `ctx.input` exists today, but `handle_resize` takes the input lock 3× and `update` calls `ctx.input` inside panel closures (1417, 1427); as helpers move this becomes a re-entrant `ctx.input` deadlock hazard. Read all per-frame input once at the top of `update()` into a `FrameInput { hover_pos, primary_pressed, maximized, enter_pressed, pointer }` struct.
- **P2-7 Text metrics / scaling**: point sizes hardcoded in 11.0–24.0 range; `session_row` clips a full-width galley with manual `with_clip_rect` (mid-glyph cut at fractional ppp) instead of elision (`Galley::elided` / `Label::truncate`); icons ignore ppp < 1.0 via `.max(1.0)`. Add `theme::Metrics`/`TypeScale`; rely on egui elision.

## Module split plan (target ~2.3–2.5k LOC incl. seams)
| file | ~LOC | contents |
|---|---:|---|
| `main.rs` | 60 | boot, CLI args, `mod` wiring |
| `theme.rs` | 150 | `Pal`, `pal`, `setup_fonts`, gated `apply_style`, `Metrics`, `prop/mono` |
| `icons.rs` | 120 | typed-key texture cache, eviction, paint; drop `has` |
| `state.rs` | 190 | `OmoDesktopApp`, trimmed `Snapshot`, `RightTab`, `UiAction`, `WorkerMsg`, `build_snapshot`, action reducer |
| `worker.rs` | 120 | `start_worker`, `poll_worker`, `send_input`, `exec_slash`, `handle_resize`/`FrameInput` |
| `ui/mod.rs` | 70 | slim `update()` orchestration (~120 lines, down from 848), `Ctx` bundle |
| `ui/ids.rs` | 20 | all `Id`, scroll-salt and window-id constants |
| `ui/widgets/button.rs` | 170 | `IconButton`, `Button` (primary/secondary/toolbar, single measure), `WindowButton`, `Checkbox`, `SendButton` |
| `ui/widgets/chrome.rs` | 150 | `Card`/`PanelFrame`, `PillTab`, `StatusDot`, `Chip`, `Spinner`, `Separator`, `Row` (hover row + leading icon + trailing meta) |
| `ui/widgets/overlay.rs` | 110 | `Overlay` (backdrop + `Area` + frame), `MenuItem`, `Menu` |
| `ui/widgets/markdown.rs` | 190 | `inline_job`, `code_block`, `render_markdown` + `LayoutJob` cache |
| `ui/titlebar.rs` | 160 | titlebar, session tabs, window controls, menu triggers |
| `ui/sidebar.rs` | 140 | nav rows, search field, session scroll |
| `ui/right_panel.rs` | 250 | Moore / Plugins / Inspector tabs |
| `ui/chat.rs` | 220 | transcript scroll, empty state, goal card, bubbles, tool rows |
| `ui/composer.rs` | 190 | slash suggestions, composer, send, focus/Enter scoping |
| `ui/modals.rs` | 130 | diagram + help windows |

## Shared primitives (replace the duplications above)
`IconButton(icon, size, color, button)`; `Button { variant: Primary | Secondary | Toolbar, enabled }`; `PillTab { icon, label, active }`; `Card` / `PanelFrame`; `StatusDot(color)`; `Chip(letter)`; `Overlay + MenuItem`; `Row { leading, label, trailing, hover }` (backs nav/session/menu/help/suggestion/plugin rows); `Spinner`; `Separator`.
Thread one `&mut Ctx { icons, pal, actions, frame_input }` instead of passing `&mut IconSet` + `&Pal` through ~40 signatures.

## Safe migration order (each step compiles and ships alone)
1. Fix P0-1 Enter scoping; remove dead code/fields (P2-1); gate `apply_style`; trim eager Snapshot work — small, behavior-preserving.
2. Pure extraction with code moved verbatim: `theme.rs`, `state.rs`, `worker.rs`, `ui/ids.rs`, re-exported from `main.rs` so call sites stay untouched.
3. Move helper widget fns verbatim into `ui/widgets/*` under their old names; then swap call sites one primitive at a time (`Row` → `Button`/`IconButton` → `Card` → `PillTab`/`Chip`/`StatusDot` → `Overlay`/`MenuItem`), visually diffing each.
4. Hollow `update()` out panel by panel into `ui/{titlebar,composer,sidebar,right_panel,chat,modals}.rs` with `(&mut self, ui: &mut Ui, cx: &mut Ctx)`; finish with a small action reducer in `ui/mod.rs`.
5. Perf pass once seams exist: markdown layout cache (P1-2), typed icon cache + eviction (P1-5), precomputed display strings (P1-6), single `FrameInput` read (P2-6), 16 ms spinner repaint (P2-4).

## Startup
No problem: ~310 ms debug to visible window; fonts are `include_bytes!`, `icons.json` (64 KB) is parsed once in `App::new`, and `usvg::Options::default()` builds an empty `fontdb` (no system-font scan). Leave startup alone; no lazy init needed.
