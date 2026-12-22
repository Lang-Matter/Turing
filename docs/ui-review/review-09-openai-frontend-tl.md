# Round 9 Review — OpenAI Frontend Tech Lead (Pass 3, pre-final gate): PR #2 OmO Desktop UI (HEAD `f286587`)

**Verdict: FAIL — changes requested** · Review Round 9 · `dev-feat-opencode-desktop-ui` · clean tree · Counts: **P0 = 0 · P1 = 1 · P2 = 8**

**Method / limits.** Read-only at `f286587`. Targeted greps/slices of `omo-desktop/src/{main,turn,widgets,theme,icons}.rs` (2250/238/430/61/101 lines), `omo-agent/src/{app,provider}.rs`, `omo-cli/src/main.rs`, md5 of `docs/ui-review/screens/*.png`, and viewed `r10-{streaming,confirm,running,light,slash,narrow,error}.png`. No builds/launches. Note: `render_markdown` body (widgets.rs) and expanded-tool-row body were not read line-by-line this pass; only grep evidence is cited for P1-1.

## Round-5 Top-6 status at `f286587`

| # | Round-5 must-fix | Status | Evidence |
|---|---|---|---|
| 1 | r07–r10 regenerated; changed states differ | **PASS** | md5 `r10-streaming` `3a0b99c…` ≠ `r09-running` `c0e3ffb…`; `r10-running` `c0e3ffb…` ≠ `r08-running` `c6cb43a…` and shows "Queued (1) Fix migration ×"; `r10-confirm` new `3fecb30…` (modal + scrim); `r10-light`=`r09-light`=`r08-light` `08f1ebe…` (layout unchanged, as stated). Still mirror renders (P2-7). |
| 2 | Composer centered/capped 720, 180 max height, persistent Retry | **PASS** | `main.rs:1536-1542` horizontal → `extra=(avail−w)*0.5` → vertical `set_width(w)`; `:1538` `avail.min(720.0)`; `:1562` `.max_height(180.0)`; `:1579` toolbar Retry chip + tooltip. `r10-streaming` confirms centered capped card. |
| 3 | Weight ladder 530/670 + OpenMono-Bold used + headings/empty title bold | **PARTIAL** | `main.rs:273-276` Inter-530→`inter-med`, Inter-670→`inter-bold`, OpenMono-Bold→`open-mono-bold`; `:287-288` `monob` family; `widgets.rs:320` lang label `monob(12)`; empty-state title `main.rs:1751` `bold(22.0)`. **No `bold(` call site for markdown H1–H3** (only main 367 def / 1751, widgets 101 chip letter) → P1-1. |
| 4 | Sidebar spec | **PASS** | `:1066` `exact_width(248.0)`; `:1067` margin 11/3/2/8; `:1088` `add_space(20)`; `:1091` `"Sessions"` `prop(13)`; `widgets.rs:236` active `med(13)` / inactive `prop(13)`; 16pt gradient chip `widgets.rs:101`; dots `:1142`. `r10-light` confirms. |
| 5 | Header CRUMB | **PASS** | `:1407-1434` 10+28+10 = 48pt slot; `:1409` 16pt inset; `:1411` 16pt chip; `:1413` `/` `prop(13)` `p.icon`; `:1415` title `med(13.0)` ellipsized; `:1418/1425` 28pt dots/toggle; `:1428-1430` spinner. |
| 6 | Tool rows / error card / code Copy / no 240 cap | **PASS (one body unread)** | Error card `:1949` full selectable `err`, `:1953/1957/1960` Retry / Copy error / Dismiss (`r10-error`); code blocks `:1887-1891` mono 13 selectable + Copy; no 240-char summary cap left (`first_chars(&m.content` → 0 hits); expanded tool body not re-located (lives in `widgets.rs`). |

## Newer UX verified (code + r10 screenshots)

- **SSE live preview: PASS** — `app.rs:1557-1560` `complete_streaming` → `AgentEvent::AssistantDelta`; `provider.rs:256` `"stream": true`; `turn.rs:115-116` appends delta to `live_stream`; `main.rs:1907-1908` renders it; `:1428-1430` header spinner; `:1632/1664` Stop. `r10-streaming`: caret, "Thinking with DeepSeek: V4.1 Flash 1214 (TEE) · 0:03", Checks "running / streaming", header spinner, Stop button.
- **Queued chips: PASS** — `main.rs:1524-1531` `"×"` label + `queued.remove(qi)`; `r10-running` "Queued (1) Fix migration ×".
- **Confirm modal: PASS** — `:2101-2105` Enter, `:2150/2153` dismiss; Esc precedence `:922-925`; `r10-confirm` modal + scrim.
- **Narrow exclusivity: PASS** — `:953-954`, `:982-983` (left opens → right closes), right counterpart `:2188/2198`; `r10-narrow` (900×470) both hidden; one 248pt panel leaves ~652pt chat (≥600).
- **Dynamic provider label: PASS** — `:1591-1592` splits `model_id` on `/`; screenshot "deepseek / DeepSeek: V4.1 Flash 1214 (TEE)".
- **Tooltips / help: PASS** — running tooltips `:1244, 1584, 1606, 1953`; transition tooltip `:1277`; shortcut line `:2076` "Enter sends · Shift+Enter newline · Esc stops or closes · Ctrl+K search · Ctrl+N new session".

## Findings

**P0 — none.**

**P1**
| ID | Evidence (`f286587`) | Finding / exact target |
|---|---|---|
| P1-1 | Grep `bold(` in `omo-desktop/src`: main `367` (def), `1751` (empty-state title), widgets `101` (chip letter 9pt) only; `render_markdown` path (called `main.rs:1908`) has no `bold(` call. | **Round-5 #3 residual: markdown H1–H3 still carry no Inter-670 weight.** Route H1 17pt / H2 15pt / H3 14pt headings in `widgets.rs::render_markdown` through `bold()` and add a heading sample to the r11 mirror so the 670 rung is visible. (If headings are built directly as `FontFamily::Name("inter-bold")`, this collapses to a grep-evidence nit → P2.) |

**P2**
| ID | Evidence | Nit / target |
|---|---|---|
| P2-1 | `main.rs:1751` `bold(22.0)` | Empty-state title still 22pt, outside the 17/15/13/14 scale (Round-5 P2-7 carried). |
| P2-2 | `main.rs:1924` `first_chars(out, 200)` | Live-tool line still hard-caps at 200 chars before pixel ellipsis (`:1927`); harmless but inconsistent with "ellipsize only". |
| P2-3 | `main.rs:879` `first_chars(&err, 600)` | Init-error copy truncated at 600 chars. |
| P2-4 | `main.rs:2105` Enter in confirm modal | Enter accepts the destructive primary ("Clear transcript"/"Quit"); consider default focus on Cancel. |
| P2-5 | `turn.rs:34, 163` | `live_stream.clear()` discards partial streamed text on Stop/error (Round-8 P2-2 still open). |
| P2-6 | `app.rs:1539, 1590, 1615` | `"Stopped by user."` string sentinel still compared across crates (Round-8 P1-2 open, backend). |
| P2-7 | `screens/r10-*.png` | Still Playwright mirror renders, not eframe captures; `r10-light/dark/slash/goal/empty/error` are md5-identical to r08/r09 (expected — layout unchanged). |
| P2-8 | `provider.rs:124` | Legacy `complete()` still sends `"stream": false` — confirm unreachable/test-only. |

## Top must-fix for Round 10

1. **P1-1:** put markdown H1–H3 on Inter-670 (`bold()`) in `widgets.rs::render_markdown`; re-render r11 with a heading sample.

## What is now right

Every Round-5 structural item landed in code and shows in r10: 248pt sidebar with 11/3/2/8 margins, 20pt gap, `Sessions` header, 13/530 active rows and dots; 48pt CRUMB header with 16pt chip/inset, 13/530 title, icon-colored `/`, 28pt ghost controls; 720pt centered composer with 180pt editor cap and persistent Retry chip; real Inter-530/670 + OpenMono-Bold assets with `monob` now painting code-block language labels; full selectable error card with Retry/Copy error/Dismiss and code-block Copy, no 240-char tool cap; live SSE token preview with caret, header spinner and Stop, queued chips with ×, Enter/Esc confirm modal with scrim, narrow mutual-exclusion opening one panel closing the other, dynamic provider label, running/transition tooltips, and a shortcut line in help. Only the heading weight rung remains before the frontend gate can pass.
