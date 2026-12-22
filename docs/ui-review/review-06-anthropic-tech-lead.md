# Round 6 Review — Anthropic Tech Lead: PR #2 OmO Desktop UI (HEAD `58b814a`)

**Verdict: FAIL — changes requested** · Review Round 6 of 10+ (second pass) · `dev-feat-opencode-desktop-ui` · Counts: **P0 = 0 · P1 = 6 · P2 = 8**

**Method / limits.** Read-only at `58b814a` (no builds/tests run). Targeted greps/slices of `crates/omo-desktop/src/{main,widgets,theme,icons}.rs`, `crates/omo-agent/src/app.rs`, `docs/ui-review/preview/index.html`; viewed `r07-narrow.png` (882×374) and `r07-running.png`. r07 screenshots re-rendered: `r06-light` md5 `4b1704e…` ≠ `r07-light` `5d0dffc…`; r07-narrow shrank 44.9 KB→28.9 KB (panels hidden). `turn_tests` verified by reading, **not executed**. Note: `git status` at review start showed ` M crates/omo-desktop/src/main.rs`, `git diff --stat` moments later was empty — concurrent writers; Round 7 must land on a clean tree.

## Round-2 Top-6 status

| # | Round-2 item | Status | Evidence at `58b814a` |
|---|---|---|---|
| a | Stop/queue proof | **Partial — code present, tests unrun** | Cancel returns `Err("Stopped by user.")` without `automaton.step("error")` or `AgentEvent::Error` (`app.rs:1509,1554-1556,1579-1584`); synthetic tool results for remaining calls as `ChatMessage::tool(..., "Stopped by user.")` (`1552-1556`); `retry_turn_cancellable` = `push_user=false` (`1472-1484,1503`); Enter queues (`main.rs:1821-1828`), FIFO `queued.remove(0)` (`746`), "N queued" label (`2137`); test asserts stop/no-dup/transactional (`app.rs:1677-1703`). Gaps → P1-1, P1-4, P1-6. |
| b | Live streaming in transcript | **Partial** | `live_stream`/`live_tool` drawn while running (`main.rs:2071-2074`), set from `AgentEvent::{Assistant,ToolCall,ToolResult}` (`673-682`), cleared on finish (`708-709`). But `Assistant` fires once after `provider.complete` returns (`app.rs:1542`) — no token deltas → P1-2. |
| c | Silent no-ops | **Mostly fixed** | Blocked slash toasts (`main.rs:1118-1124`), theme applied directly with toast (`2303`), `app-None` guards toast (`589-591,1833-1834`), disabled controls carry `on_hover_text` (`1435,1751,1772,1798`). Residual → P1-4, P2-2. |
| d | Error/key states | **Mostly fixed** | Retry uses retry-without-dup (`2117`), Copy error (`2121`), Dismiss (`2124`); missing-key warning (`408`); init-error Retry/Copy error/Quit (`1052-1087`). Residual → P1-3. |
| e | Narrow layout | **Fixed (visual)** | Both panels hidden <1180 via `narrow_left_open`/`narrow_right_open` (`main.rs:821-822`), toggles reopen (`1148,1176,1615,2166,2278,2285`); `r07-narrow.png` shows full-width chat + centered composer, no sidebar/inspector. |
| f | Design truth | **Partial** | OpenMono-Bold registered (`main.rs:271,282-284`), 48pt header (10+28+10, chip 16, `/` `prop(13)`, `1578-1605`), composer cap `avail.min(720.0)` (`1710`), Sessions header (`1283`), menu ↑↓/Enter (`844-850`), `accesskit` feature (`Cargo.toml:17`) + `widget_info` (`widgets.rs:56,71,86,130,151,216,242,267`). Weight truth → P1-5; dead `monob` → P2-1. |

## P1 — must fix

| ID | Evidence | Finding / exact fix |
|---|---|---|
| P1-1 | `app.rs:1494-1509` cancels only before `provider.complete(&req)` (`1531`); `1552-1553` only before each tool; `execute_tool` (`1565`) blocks with no cancel; `main.rs:1120` Esc only flips flag. | **Stop is cooperative at step boundaries only** — an in-flight model request or running tool cannot be interrupted; UI keeps showing `Tool: bash` (r07-running) instead of "Stopping…". Fix: pass cancel into provider read loop/timeout and `execute_tool`; when flag set, set `status = "Stopping…"` immediately. |
| P1-2 | `app.rs:1542` single `AgentEvent::Assistant` after full response; `main.rs:673` copies whole text; `2071-2072` renders bare markdown inside `if self.running`. | **"Live streaming" is not streaming.** No deltas/caret; multi-step tool turns emit no assistant text until final; bare preview re-renders as final bubble on finish (jump). Fix: add `AgentEvent::Delta` + streaming provider (or relabel "Live preview" and state non-streaming); render preview with final assistant styling. |
| P1-3 | `main.rs:2117` Retry only from error card; `2124` Dismiss removes it; `2127` prompt stays in transcript; no `on_hover_text` on disabled Retry. | **Dismiss destroys the only Retry path**; re-sending duplicates the user turn. Fix: attach inline Retry to the last unanswered user message (or collapse error card to a compact Retry strip); tooltip "Turn running — press Esc to stop" on disabled Retry. |
| P1-4 | `main.rs:1840-1845` `mem::take(&mut self.input)` then `UiAction::Slash`; `exec_slash` (`1118-1124`) returns on `running`. | **Blocked slash command loses the typed draft** (input already cleared before guard). Fix: check `self.running` before taking input, or restore draft on blocked Slash. |
| P1-5 | `main.rs:268-269` static `Inter-Medium` (500) → `med`, `Inter-SemiBold` (600) → `bold`; `preview/index.html:6,22,142` declares `font-weight:670/530` on those same files; Sessions `12/med` vs spec `13/440 #5c5c5c`. | **r07 screenshots overstate the weight ladder**: browser paints 670/530, egui paints 600/500. Fix: instantiate statics at wght 530/670 (`fonttools varLib.instancer` on InterVariable) → `med`/`semi`, then use `semi` for headings/empty title; or document approximation and align preview + Sessions to real rendered values. |
| P1-6 | `main.rs:2137` only "· N queued"; `741` `if stopped { self.queued.clear() }`; `772-774` drop toast on disconnect. r07-running shows `Tool: bash · 0:07 · 1 queued`. | **Queued prompts are invisible and silently discarded on Stop.** Fix: render queued prompts as muted pending cards above composer with Remove/Cancel; toast "N queued messages discarded" on Stop (or return them to draft); cap visible preview to 2 + "+N more". |

## P2 — polish

| ID | Evidence | Finding / target |
|---|---|---|
| P2-1 | `main.rs:282-284,358` `monob` family; `grep -n "monob("` shows only the definition. | Dead font family: use `monob` for mono headings/keycaps/code-block language labels or remove. |
| P2-2 | `main.rs:1118-1124` blocks all slash commands while running. | Read-only commands (`/theme`, `/help`, `/resume`, `/diagram`) also blocked with "press Esc to stop" toast. Allow navigation/theme/help while running; keep guard for mutating commands. |
| P2-3 | `main.rs:1333-1334` session row → `/resume {id}`; blocked by running guard; row hover is just title. | Session switch while running only toasts; tooltip "Stop the turn to switch sessions" on rows/tabs while running. |
| P2-4 | `main.rs:936-938` (`/undo`, `/redo`, `/clear`), `838` `Quit` = `UiAction::Close`; `grep -Ei "confirm|are you sure"` → none. | `/clear` is destructive with no confirm; Quit has no confirm. Add inline confirm for Clear transcript (or undo strip) and confirm Quit while running. |
| P2-5 | r07-running: transcript label "calling bash" vs status "Tool: bash"; toast "Turn running — press Esc to stop." vs event "A turn is running; wait for it to finish…". | Microcopy/voice inconsistent for the same state; unify to one status string reused by toast, row, and tooltip. |
| P2-6 | `main.rs:1676` consumes only `Modifiers::NONE + Enter`; no `Shift` handling found. | Confirm Shift+Enter inserts newline in composer and document in shortcuts/help; add regression note in help overlay. |
| P2-7 | `main.rs:1589` title `med(13.0)`; `1120-1131` Escape closes menus before stop; `r07-running.png` right-panel transitions ellipsize mid-token ("thinking (reaso…"). | Title should be 530 (or `semi`); verify Esc precedence: menu open → close, else stop; give Recent transitions full-width wrap or hover tooltip with full text. |
| P2-8 | `git status --short` at review start: ` M crates/omo-desktop/src/main.rs`; later `git diff --stat` empty. | Ensure Round-7 commit is built/reviewed from a clean tree and preview mirror is regenerated from that exact commit (avoid concurrent-writer drift). |

## Top 6 must-fix for Round 7

1. **Responsive Stop (P1-1):** cancel reaches provider/tool; immediate "Stopping…" status.
2. **Honest streaming (P1-2):** delta stream + caret/consistent preview styling, or explicitly non-streaming with truthful label.
3. **Draft-safe blocked actions (P1-4):** typed slash command never lost on running guard; read-only commands allowed.
4. **Retry survives Dismiss (P1-3):** inline Retry on unanswered user message; tooltip on disabled Retry.
5. **Weight truth (P1-5):** ship real 530/670 instances + aligned preview/Sessions spec (13/440).
6. **Queue transparency (P1-6):** visible queued cards with cancel, drop feedback on Stop.

## What improved since Round 2

Stop no longer enters the error automaton or emits `AgentEvent::Error`; synthetic tool results make stop transactional; retry does not duplicate the user prompt (tested in `turn_tests`, unrun here); `open-mono-bold` registered; 720pt composer cap and 48pt header landed; `r07-narrow` is genuinely full-width; r07 screenshots are fresh (md5 differs) and mirror now has Sessions/gradient chip/48px header; missing-key, init-error (Retry/Copy/Quit), and error-card Copy/Dismiss all present; accesskit + widget_info broadly applied.
