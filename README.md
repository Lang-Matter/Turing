<div align="center">

<a href="https://LangMatter.ai">
  <img src="docs/assets/langmatter-logo.svg" width="80" height="80" alt="LangMatter logo">
</a>

# Oh, My OpenCode²

**Deterministic, Rust-native multi-agent desktop &amp; CLI workspace powered by Moore Automata — by [LangMatter](https://LangMatter.ai).**

*Formerly `oh-my-opencode` — shipping **`omo-desktop`** (native Rust/egui GUI, zero Electron) and **`omo-code`** (terminal agent) from one workspace.*

<p>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.100.1%2B-B7410E?style=flat-square&amp;logo=rust&amp;logoColor=white" alt="Rust 1.100.1+"></a>
  <img src="https://img.shields.io/badge/Tests-1%2C342%2F1%2C342-2A5C45?style=flat-square&amp;logo=checkmarx&amp;logoColor=white" alt="Tests 1,342/1,342">
  <img src="https://img.shields.io/badge/Preview%20E2E-3%2C515%2F3%2C515-2A5C45?style=flat-square&amp;logo=playwright&amp;logoColor=white" alt="Preview E2E 3,515/3,515">
  <img src="https://img.shields.io/badge/Hygiene-100%2F100-059669?style=flat-square&amp;logo=shield&amp;logoColor=white" alt="Hygiene 100/100">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-3250DF?style=flat-square" alt="MIT License"></a>
  <a href="https://LangMatter.ai"><img src="https://img.shields.io/badge/Platform-LangMatter.ai-1F1D1A?style=flat-square" alt="LangMatter.ai"></a>
</p>

<p>
  <a href="#visual-tour">Screenshots</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#moore-automaton">Moore Automaton</a> ·
  <a href="#feature-comparison">Comparison</a> ·
  <a href="#agents-categories--plugins">Agents &amp; Plugins</a> ·
  <a href="#keyboard--slash-command-map">Quick Reference</a> ·
  <a href="#build-test--install">Quick Start</a> ·
  <a href="https://langmatter.ai">LangMatter.ai</a>
</p>

</div>

---

## Visual Tour

### Live Oh, My OpenCode² Desktop — Real Nested Subagents &amp; Code Blocks

Verified capture of the native **Rust/egui** `omo-desktop` binary running a live multi-hop delegation chain (`Orchestrator → athena → explore`) with structured tool calls and Rust code blocks — zero Electron, zero Chromium.

![Oh, My OpenCode² Desktop running live nested athena and explore subagents](docs/assets/screenshots/turing-nested-subagents-live.png)

### Light &amp; Dark Paper-Pencil Workspace (`1440×900`)

Calm, WCAG AA monotonic palettes tuned directly in [`crates/omo-desktop/src/contrast.rs`](crates/omo-desktop/src/contrast.rs): top multi-project Thread tabs, vertically stacked Depth-0 Orchestrators, Slack-style vertical guide rails (`d1..d4` + `↳ d5` breadcrumb overflow), and a live **Moore Automaton** inspector panel.

<table>
  <tr>
    <th width="50%">Light Mode — Paper-Pencil (<code>#f5f2eb</code> / <code>#faf8f4</code>)</th>
    <th width="50%">Dark Mode — Warm Obsidian (<code>#161513</code> / <code>#1e1c19</code>)</th>
  </tr>
  <tr>
    <td><img src="docs/assets/screenshots/desktop-light-wide.png" alt="LangMatter desktop light mode showing nested subagents and Moore Automaton panel"></td>
    <td><img src="docs/assets/screenshots/desktop-dark-wide.png" alt="LangMatter desktop dark mode showing nested subagents and Moore Automaton panel"></td>
  </tr>
</table>

### Targeted Reply Shelf &amp; Plugin Controls

<table>
  <tr>
    <th width="50%">Sticky <code>Replying to</code> Shelf &amp; Nested Rail Targeting</th>
    <th width="50%">Dark-Mode Plugins Inspector (26 Preincluded)</th>
  </tr>
  <tr>
    <td><img src="docs/assets/screenshots/desktop-replying-nested.png" alt="LangMatter sticky Replying to shelf bound to nested explore subagent"></td>
    <td><img src="docs/assets/screenshots/desktop-dark-slash-plugins.png" alt="LangMatter dark-mode Plugins inspector panel"></td>
  </tr>
</table>

### Responsive Mobile Layout (`390×844` @ 2x DPR)

<table>
  <tr>
    <td width="32%" align="center">
      <img src="docs/assets/screenshots/mobile-responsive-390.png" width="260" alt="LangMatter responsive mobile 390x844 layout">
    </td>
    <td width="68%" valign="top">
      <strong>Design System Tokens</strong> (verified in <code>contrast.rs</code>)<br><br>
      <table>
        <thead>
          <tr><th>Token</th><th>Light</th><th>Dark</th><th>Role</th></tr>
        </thead>
        <tbody>
          <tr><td><code>page</code></td><td><code>#f5f2eb</code></td><td><code>#161513</code></td><td>Window &amp; tabstrip canvas</td></tr>
          <tr><td><code>panel</code></td><td><code>#faf8f4</code></td><td><code>#1e1c19</code></td><td>Elevated sheet &amp; right panel</td></tr>
          <tr><td><code>card</code></td><td><code>#efece3</code></td><td><code>#26231f</code></td><td>Checks, bubbles &amp; status cards</td></tr>
          <tr><td><code>text</code></td><td><code>#1f1d1a</code></td><td><code>#efeae0</code></td><td>Primary ink (≥ 13.0:1 on dark card)</td></tr>
          <tr><td><code>text_weaker</code></td><td><code>#6e675e</code></td><td><code>#928a7d</code></td><td>Meta &amp; hints (≥ 4.52:1 WCAG AA)</td></tr>
          <tr><td><code>accent</code></td><td><code>#9c4a2f</code></td><td><code>#d47a58</code></td><td>Terracotta focus &amp; active highlights</td></tr>
          <tr><td><code>success</code></td><td><code>#2a5c45</code></td><td><code>#6eb292</code></td><td>Completed runs &amp; checks passed</td></tr>
        </tbody>
      </table>
      <sub>Typography: <strong>Inter</strong> (400 / 530 / 670) + <strong>OpenMono</strong>, with 159 canonical SVG icons rasterized via <code>resvg</code> into a GPU-tinted LRU cache (including 5 balanced <code>16×16</code> harness marks and the jigsaw puzzle icon).</sub>
    </td>
  </tr>
</table>

> UI review mock &amp; interactive preview live in [`docs/ui-review/preview/index.html`](docs/ui-review/preview/index.html) alongside the headless Playwright harness in [`tests/e2e/combinatorial_preview_e2e.mjs`](tests/e2e/combinatorial_preview_e2e.mjs).

---

## Architecture

One Rust workspace compiles both `omo-desktop` and `omo-code`, sharing deterministic orchestration, memory, plugins, and Moore state control across UI and terminal surfaces.

```mermaid
flowchart LR
    subgraph UI["User Surfaces"]
        TD["Turing Desktop (omo-desktop · Rust/egui)"]
        CLI["Terminal Agent (omo-code · omo-cli)"]
    end

    subgraph AGENT["Execution Engine (omo-agent)"]
        LOOP["omo-agent Loop (24-step cap · auto effort · compaction)"]
        TOOLS["tools_exec (read/write/edit/bash/grep/glob/ls)"]
        PROV["provider (SSE streaming · retry · arg repair)"]
    end

    subgraph TREE["Nested Subagents (D0..D16)"]
        D0["D0 Session Orchestrator (sisyphus · parallel)"]
        D1["D1..D4 Child App + Session (task / call_omo_agent)"]
        DN["D5..D16 Deep Lineage (breadcrumb overflow)"]
        D0 --> D1 --> DN
    end

    subgraph CORE["Shared Core (omo-core)"]
        MOORE["Moore Automaton (Q, Σ, δ, λ, q0)"]
        CFG["config · model lock · auth ACL · redaction"]
        SLASH["73 slash commands · 26 plugins · 16 skills"]
        STORE["sessions (_index.json) · goal · memory"]
    end

    LLM["OpenRouter (DeepSeek: V4.1 Flash 1214 TEE)"]

    TD <--> LOOP
    CLI <--> LOOP
    LOOP <--> TOOLS
    LOOP <--> TREE
    TREE <--> MOORE
    LOOP <--> MOORE
    LOOP <--> CFG
    LOOP <--> SLASH
    LOOP <--> STORE
    LOOP <--> PROV
    PROV <--> LLM
```

### Workspace Crate Map

| Crate | Binary / Lib | Responsibility |
| --- | --- | --- |
| [`crates/omo-core`](crates/omo-core) | Library | Config JSONC, single-model lock, credential ACLs, secret redaction, 26 plugin manifests, 73 slash specs, 26 built-in agents/categories, session store (`_index.json`), persistent goal, markdown memory, hooks, logging ring, and `MooreMachine` |
| [`crates/omo-agent`](crates/omo-agent) | Library | Turn loop (`run_with_loop`), SSE provider client (`provider.rs`), tool execution (`tools_exec.rs` with pipe-drain + Windows process-tree kill), nested subagent delegation (`task` / `call_omo_agent`), auto-effort, and auto-compaction |
| [`crates/omo-cli`](crates/omo-cli) | `omo-code` | Interactive terminal agent, non-interactive `--eval` runner, `--list-models`, and hermetic `--selftest` |
| [`crates/omo-desktop`](crates/omo-desktop) | `omo-desktop` | Native Rust/egui desktop app, frameless 44pt titlebar, top Thread tabs, linked-project chips, Slack-style nested rails, structured Markdown renderer, WCAG contrast guard, `resvg` icon cache, and Moore Automaton side panel |

---

## Threads, Sessions & Multi-Harness Orchestration

- **Top Thread Tabs (Zero Left Sidebar):** A Thread is a zero-context collection of linked projects rendered inline above the canvas; every Depth-0 Session is always an **Orchestrator** across Google, Anthropic, Codex, OpenCode, and Moore harnesses, with Slack-style nested subagent chains (`D0 → D16`) and the 90°-folding triangle mini Moore automaton indicator. Harness letter badges (`G/A/C/O/M`) follow the companion `dev-feat-harness-badge-letters` contract.
- **Session- and Tool-Agnostic Inbox / Outbox (`mailbox_v1`):** Shared atomic file-backed mailbox under `$LANGMATTER_MAILBOX_DIR` (default `~/.langmatter/mailbox/` with `inbox/`, `outbox/`, `archive/`, `deadletter/`), decoupled from `omo` thread IDs so **Oh, My OpenCode²**, **Turing**, **MooreFSM (`:4129`)**, Antigravity, Claude Code, Codex, and CLI scripts can send, claim, acknowledge, and reply to envelopes via `/inbox`, `/outbox`, `/mail`, or the right-panel **Mailbox** tab.

---

## Moore Automaton

Every session and subagent is modeled as a deterministic Moore machine `(Q, Σ, δ, λ, q₀)` whose output depends strictly on state. Edges below match `DIAGRAM_EDGES` in [`crates/omo-core/src/moore.rs`](crates/omo-core/src/moore.rs).

```mermaid
stateDiagram-v2
    [*] --> idle
    idle --> thinking: prompt
    thinking --> calling_tool: tool_request
    calling_tool --> awaiting_tool: tool_result
    awaiting_tool --> thinking: model_request
    thinking --> idle: turn_completed
    thinking --> reviewing: review
    reviewing --> idle: turn_completed
    thinking --> complete: goal_complete
    complete --> thinking: prompt
    thinking --> error: error
    error --> thinking: prompt
    idle --> frozen: freeze
    frozen --> idle: resume
```

| State (`Q`) | Output (`λ`) | Meaning |
| --- | --- | --- |
| `idle` | `ready` | Waiting for next user or continuation prompt |
| `thinking` | `reasoning` | Model inference &amp; planning step active |
| `calling_tool` | `tool_call` | Executing tool or delegated subagent call |
| `awaiting_tool` | `tool_result` | Returning tool output to the model |
| `reviewing` | `review` | Gate / review pass inspecting output |
| `complete` | `done` | Goal satisfied cleanly |
| `error` | `error` | Recoverable error surfaced with diagnostics |
| `frozen` | `held` | Paused by operator; blocks transitions until resumed |

**Reverse-drive verbs** via `/moore` (or `moore_drive`): `status` · `freeze` · `resume` · `snapshot` · `rewind` · `replay` · `dot` (exports Mermaid &amp; Graphviz). Every transition stamps causal lineage (`thread_id`, `parent_session_id`, `parent_seq`, `subagent_run_id`) up to a 512-entry rolling history.

---

## Threads, Sessions &amp; Nested Subagents (`D0..D16`)

- **Thread (top tab)** — collection of linked repositories (`linked_projects`) persisted atomically per workspace in `~/.omo/desktop-tabs-<hash>.json`. Supports pinning, close/reopen, overflow (`▾ +N` with hidden-running indicator), and drag-reordering. Zero left sidebar.
- **Session (Depth-0 card)** — stacked vertically inside a Thread, every Session is an **Orchestrator** tagged with its source harness (`Google`, `Anthropic`, `Codex`, `OpenCode`, or `Moore`) in `Session.meta["omo.desktop.harness"]`. Sending a top-level message on a non-empty Thread with no reply target **spawns a parallel Depth-0 Orchestrator**.
- **Targeted Reply &amp; Nested Rails** — clicking `Reply` binds a sticky `30px` `Replying to <Role › Chain> [×]` shelf to the composer. Depth-0 targets the Session, Depth-1 continues the child via `task`, and Depth `>= 2` (or primary roles) routes cleanly through the root Orchestrator. Visual indentation caps at depth 4 (desktop) / depth 2 (mobile) with `↳ d5..d16` breadcrumb overflow.
- **Depth Limit Control (`OMO_SUBAGENT_DEPTH`)** — alias `OPENCODE_SUBAGENT_DEPTH`. Unset, empty, `0`, or `unlimited` allows arbitrary nesting (`D0..D16+` tested live); setting a positive integer `N` enforces `depth < N`. Invalid values log a warning and fall back to unlimited.

---

## Feature Comparison

| Capability | LangMatter (`omo-desktop` + `omo-code`) | Typical Electron Agent IDEs | Single-Loop Terminal CLIs |
| --- | :---: | :---: | :---: |
| **Runtime footprint** | Native Rust / `egui` (no Electron / Chromium) | Bundled Chromium + Node (~250 MB+) | Terminal binary only |
| **Deterministic state machine** | Full Moore `(Q, Σ, δ, λ, q₀)` + rewind/replay | None / ad-hoc spinner | None |
| **Parallel Depth-0 Orchestrators** | Top Thread tabs + stacked multi-harness cards | Single chat per window | Single linear session |
| **Nested subagent trees** | Persisted child `App` + Slack-style rails (`D0..D16`) | Flat or ephemeral tool logs | Limited / depth-capped |
| **Sticky targeted replies** | `Replying to <Chain>` shelf across depths | Rarely supported | Not supported |
| **Windows spawn hygiene** | `CREATE_NO_WINDOW` 1/1 guarded + pipe-drain kill tree | Occasional console flashes | Shell-dependent |
| **Secret redaction &amp; auth ACL** | Built-in redactor across logs, `/bug` &amp; auth store | Partial | Manual |
| **WCAG AA contrast verification** | Automated token guard in `contrast.rs` | Rarely gated | Terminal colors |
| **Offline preview E2E matrix** | 3,515/3,515 headless Playwright checks | Rare | N/A |
| **Slash command parity** | 73 shared CLI + Desktop commands | UI-only subsets | CLI-only |

---

## Single-Model Policy &amp; Providers

Post-install, **LangMatter** locks every agent, category, and fallback to one deterministic model:

- **Locked Model:** `DeepSeek: V4.1 Flash 1214 {TEE}` (`openrouter/deepseek/deepseek-v4.1-flash-1214:tee`)
- `omo_core::model::AVAILABLE_MODELS` contains exactly one entry; `resolve_model` refuses all other values, and the titlebar shows the locked model indicator.
- Keys are read (never printed in full — only `sk-…(N chars) from <source>`) from env vars first, then `~/.omo/agent/auth.json`, `~/.config/opencode/auth.json`, or `~/.local/share/opencode/auth.json`.

| Provider | ID | Base URL | Env Override |
| --- | --- | --- | --- |
| **OpenRouter** | `openrouter` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` / `OMO_OPENROUTER_API_KEY` |
| **OpenCode Go** | `opencode-go` | `https://opencode.ai/inference/openai/v1` | `OPENCODE_API_KEY` / `OMO_OPENCODE_API_KEY` |
| **OpenCode Zen** | `opencode-zen` | `https://opencode.ai/inference/openai/v1` | `OPENCODE_API_KEY` / `OMO_OPENCODE_API_KEY` |

---

## Agents, Categories &amp; Plugins

### 26 Built-in Roles (`omo_core::agents::BUILTINS`)

| Group | Count | Names |
| --- | :---: | --- |
| **Primary Orchestrators** | 3 | `sisyphus` (default; aliases `main`, `build`, `omo`, `ultraworker`), `prometheus` (plan builder, RO), `atlas` (plan executor) |
| **Specialists &amp; Reviewers** | 14 | `hephaestus`, `sisyphus-junior`, `metis` (RO), `momus` (RO), `athena` (RO), `oracle` (RO), `explore` (RO), `librarian` (RO), `multimodal-looker` (RO), `plan-consultant` (RO), `plan-reviewer` (RO), `omo-native-code-reviewer`, `omo-native-gate-reviewer`, `omo-native-qa-executor` |
| **Task Categories** | 9 | `ultrabrain`, `artistry`, `architect`, `deep`, `quick`, `unspecified-low`, `unspecified-high`, `visual-engineering`, `writing` |

### 26 Preincluded Plugins ([`plugins/`](plugins/))

Toggle live via `/plugin enable|disable <id>` or the desktop Plugins inspector; persisted in `~/.omo/code/settings.json`.

| Default | Plugins | Highlights |
| :---: | --- | --- |
| **On (23)** | `plugin-moore-automaton`, `plugin-memory-kibitzer`, `plugin-subagents`, `plugin-skills`, `plugin-tasks`, `plugin-session-tools`, `plugin-ulw`, `plugin-refactor`, `plugin-remove-ai-slops`, `plugin-hyperplan`, `plugin-handoff`, `plugin-init-deep`, `plugin-review-work`, `plugin-visual-qa`, `plugin-git`, `plugin-comment-checker`, `plugin-lsp`, `plugin-ast-grep`, `plugin-web`, `plugin-monitor`, `plugin-compaction`, `plugin-bug-report`, `plugin-compat` | Moore reverse-drive, persistent markdown memory, nested `task` delegation, 16 bundled skills, todos/DAGs, structural AST search, LSP diagnostics, compaction, redacted bug bundles |
| **Off (3)** | `plugin-computer-use`, `plugin-team-mode`, `plugin-openclaw` | Opt-in native computer-use, experimental team mode, external bridges |

---

## Keyboard &amp; Slash-Command Map

### Desktop Keyboard Shortcuts (`crates/omo-desktop/src/main.rs`)

| Shortcut | Action |
| --- | --- |
| `Ctrl+N` | New Thread tab / Home |
| `Ctrl+K` | Open Search threads modal (in-memory + persisted root sessions) |
| `Ctrl+W` | Close active Thread tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Cycle forward / backward through Thread tabs |
| `Ctrl+1` .. `Ctrl+9` | Jump directly to Thread tab `1..9` |
| `Enter` / `Ctrl+Enter` | Send prompt (or accept highlighted autocomplete / slash entry) |
| `Shift+Enter` | Insert newline in composer |
| `↑` / `↓` / `Tab` | Navigate slash-command or modal suggestions |
| `Esc` | Layered cancel: stop active run → clear sticky `Replying to` shelf → dismiss modal |

### 73 Slash Commands (`crates/omo-core/src/slash.rs`)

| Family | Commands (aliases) |
| --- | --- |
| **Core &amp; Workflow** | `/help` (`?`), `/commands`, `/status`, `/doctor`, `/model`, `/models`, `/agent`, `/agents`, `/thinking`, `/efforts` (`reasoning`), `/goal` (`loop`), `/stop-continuation` (`stop`), `/autoloop` (`loop-continuation`), `/refactor`, `/ulw-execute`, `/ultracode`, `/mass-ulw` (`ulw-loop`, `ralph-loop`), `/map` (`codemap`), `/remove-ai-slops` (`deslop`), `/handoff`, `/hyperplan`, `/init-deep`, `/new`, `/clear`, `/compact`, `/autocompact` (`compact-auto`), `/undo`, `/redo`, `/theme`, `/version`, `/quit` (`exit`, `q`) |
| **Providers &amp; Diagnostics** | `/connect` (`login`, `auth`), `/disconnect`, `/logs` (`log`), `/perf` (`timings`), `/bug`, `/feedback` |
| **Subagents** | `/subagent` (`delegate`), `/subagents` |
| **Moore, Plugins &amp; Tools** | `/moore` (`automaton`), `/plugins`, `/plugin`, `/skill`, `/skills`, `/computer`, `/tools`, `/side-panel-diff` (`diff`), `/files`, `/remote`, `/beta`, `/after`, `/btw` |
| **Memory** | `/memory`, `/remember`, `/init`, `/recompile`, `/memory-repository`, `/sleeptime`, `/reflect`, `/dream`, `/facts`, `/agreements`, `/memfs`, `/palace`, `/people` |
| **Sessions &amp; Tasks** | `/sessions`, `/search`, `/history`, `/export`, `/resume` (`continue`), `/tasks`, `/task-kill`, `/dag` |

---

## Build, Test &amp; Install

> **Windows build note:** point Cargo artifacts at `S:\cargo-target-qa-edge` (or another non-`C:` drive) to keep your system drive lean.

```powershell
# Rust 1.100.1 x86_64-pc-windows-gnu + WinLibs binutils
$env:CARGO_TARGET_DIR = "S:\cargo-target-qa-edge"

cargo test --workspace                                   # Full workspace test suite
cargo run -p omo-cli -- --selftest                       # Hermetic checks, no network required
cargo run -p omo-cli --                                  # Interactive terminal agent (omo-code)
cargo run -p omo-desktop -- --cwd .                      # Native desktop app (omo-desktop)

# Repository hygiene & observability gate (100/100 scorecard)
node scripts/ci/check-repo-hygiene.mjs --strict
```

### Verification Scorecard

| Gate | Result | Notes |
| --- | :---: | --- |
| **Workspace Test Suite** | `1,342/1,342` | Full executed test suite (static hygiene scanner discovers `982` `#[test]` + macro-expanded entries across 4 crates) |
| **Preview Visual E2E** | `3,515/3,515` | Headless Playwright matrix across light/dark, 7 viewports (`390×844`–`1920×1080`), 16 UI states |
| **Repo Hygiene (`--strict`)** | `100/100` | Workflows least-privilege, `0` secret hits, `1/1` `CREATE_NO_WINDOW` spawn guard, icon parity (`159` canonical / `24` preview), redaction verified |
| **Logging &amp; Diagnostics** | Active | Timestamped rotating `~/.omo/code/logs/omo.log` (5 MiB) + 600-line ring, `OMO_LOG=error\|warn\|info\|debug`, redacted `/bug` bundles |

### Windows Install &amp; Verification

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-windows.ps1 -Workspace "<path-to-workspace>"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify-install.ps1
```

Additional documentation:
- [Installation &amp; Single-Model Policy](docs/installation-and-model-policy.md)
- [OpenCode-Native Integration](docs/integration-opencode-native.md)
- [Upstream Mirrors](docs/upstream-mirrors.md)
- [Moore Automata &amp; Rust Port Discussion](docs/discussions/0001-omo-desktop-core-moore-automata-pi-rust-port.md)

---

## Branch Workflow &amp; Hosting

Repository home: **[LangMatter.ai](https://langmatter.ai)**

Git cannot hold both `dev` and `dev/<feature>` simultaneously, so work flows through flat hyphenated branches and merge requests:

```text
dev-feat-<feature>  ──MR──►  dev-feat  ──►  dev  ──►  main
dev-bug-<fix>       ──MR──►  dev-bug   ──►  dev  ──►  main
```

### Contributors &amp; Acknowledgements

- **Oh My Agent (`oh-my-agent`)** — "the accidental framework" that helped orchestrate the build.

### Upstream Mirrors &amp; Credits

Four upstream mirrors are documented in [`docs/upstream-mirrors.md`](docs/upstream-mirrors.md): `oh-my-openagent/` (code-yeongyu, OmO 5.0), `oh-my-openagent-pi/` (code-yeongyu, forked from badlogic/pi-mono), `omo-desktop/` (OmO Desktop distribution), and `opencode/` (anomalyco, OpenCode Desktop &amp; TUI). Moore Automata design credits go to LangMatter Contributors &amp; Agentic Resources.

Licensed under the [MIT License](LICENSE) © 2026 LangMatter Contributors.
