# Discussion 0001 — Core extraction, plugins, Moore Automata, Oh My OpenAgent Pi, and the Rust port

> **Status:** implemented and verified in `Agentic-Resources/oh-my-opencode` (Rust 5.0.0).
> **Scope:** items 1–7 of the request. Item 1–4 are the analysis; item 5 is the shipped Rust integration; items 6–7 are the branch/review/install record.
> **Evidence base:** the installed OmO Desktop 0.0.71 distribution (`app.asar`, `server.asar`, `omo-server/client` assets, `main.cjs`), `code-yeongyu/oh-my-openagent` `dev` (v5.1.170), `code-yeongyu/senpi` `main`, `Agentic-Resources/moore-automata` `main`, `anomalyco/opencode` `dev` (`packages/desktop` Rune + `packages/cli-rs` TUI), and the Rust port's own hermetic selftest.

## 0. Executive summary

Oh My OpenAgent Desktop is a capable but heavy Electron shell (`OmO.exe` ~250 MB, `server.asar` 105 MB, `omo-server.exe` 109 MB, bundled Chromium) around an agent runtime. OpenCode 2.6+ is a Rust rewrite (Rune desktop + `opencode-native` TUI) with a native feature-crate and Psychoscript-plugin architecture. This port extracts the **smallest set of agentic primitives that must be native** — the agent loop, the seven irreducible file/shell tools, config + credential resolution, the slash dispatcher, durable sessions, and the persistent goal — and moves everything else into **26 preincluded plugins** that can be toggled without touching the core.

The Rust port (`omo-code` CLI + `omo-desktop` egui GUI + `omo-core` / `omo-agent` libraries) is single-model by construction: **DeepSeek: V4.1 Flash 1214 {TEE}** is the only entry in the model catalog, every agent/category resolves to it, and every other model name is refused. It reads the existing OpenRouter key from `~/.omo/agent/auth.json`. It implements the complete OmO slash-command surface (62 commands), the OmO OpenCode built-in workflows, the OmO Native/Desktop command families, the Moore Automaton state model with reverse-drive + watchdog, Kibitzer-style markdown memory, goal persistence, and the five private mirrors as top-level submodules under `Agentic-Resources`.

Hermetic verification: **33/33 selftest checks pass** (`omo-code --selftest`), plus 24 `omo-core` unit tests and 6 `omo-agent` unit tests.

---

## 1. Item 1 — What is core, ambiguous, and optional in Oh My OpenAgent Desktop

### 1.1 Method

We inventoried the installed OmO Desktop 0.0.71 surface (342 JS client chunks under `omo-server/client/assets`, main-process modules and capability keywords in `main.cjs`), then cross-checked against `oh-my-openagent`'s feature reference (23 feature modules, 14 tool-producing directories, 12–38 config-gated tools, 58 hook slots, 3 MCP tiers) and OmO Native's registered commands (`/thinking`, `/efforts`, `/computer`, `/memory`, `/remember`, `/sessions`, `/resume`, `/bug`, `/skill`, `/tasks`, `/init`, `/search`, `/after`, `/agreements`, `/beta`, `/dag`, `/doctor`, `/dream`, `/facts`, `/feedback`, `/memfs`, `/memory-repository`, `/palace`, `/people`, `/recompile`, `/reflect`, `/remote`, `/side-panel-diff`, `/sleeptime`, `/task-kill`, `/tasks`).

A capability is **core** when the product stops being a reliable development agent without it (removing it breaks every task or every session). It is **ambiguous** when value is high but it can be a default-on plugin without hurting the base loop (or it depends on an external surface/binary/policy). It is **optional** when it is a workflow, integration, UI surface, or policy-sensitive capability that most tasks never touch.

### 1.2 Core (must be native in the Rust port)

| # | Core capability | Why it is irreducible | Where it lives in the port | Evidence |
| --- | --- | --- | --- | --- |
| C1 | **Agent loop** — provider request → tool calls → results → loop, 24-step cap, argument repair, error surfacing, system-prompt assembly | Nothing else runs without it; the loop is the product | `omo-agent/src/app.rs` (`run_turn`) + `provider.rs` | selftest `agent-loop-tools`, `provider-single-model-request` |
| C2 | **Core tools** — `read`, `write`, `edit`, `bash`, `grep`, `glob`, `ls` | The irreducible developer surface: read, search, edit, run commands | `omo-core/src/tools.rs` + `omo-agent/src/tools_exec.rs` | unit test `read_write_edit_round_trip`, `bash_captures_output` |
| C3 | **Config + credential + model resolution** — JSONC `omo.jsonc` (user + project), key lookup, single-model lock, settings persistence | Without it the app cannot reach the model safely or enforce the post-install policy | `omo-core/src/config.rs`, `model.rs` | selftest `single-model-catalog`, `model-lock-refusal`, `slash-doctor` |
| C4 | **Slash dispatcher** — parse `/name args`, aliases, suggestions, plugin gating, execution | It is the primary OmO Desktop human interface and the request requires full parity | `omo-core/src/slash.rs`, `omo-agent/src/app.rs` (`handle_slash`) | selftest `slash-command-coverage` (62 commands), 20+ slash checks |
| C5 | **Sessions** — durable store, resume, new, clear, undo/redo, compaction | Multi-turn development work must survive restarts | `omo-core/src/session.rs`, `omo-core/src/plan.rs` | selftest `session-persistence`; unit test `session_store_round_trip_and_history_ops` |
| C6 | **Goal** — persistent per-session objective, pause/resume/clear, idle continuation, completion audit | OmO's core differentiator over stateless chat | `omo-core/src/goal.rs` + goal tools | selftest `slash-goal`, `slash-goal-pause-resume`, tool test |
| C7 | **Tool-call integrity** — malformed argument repair, output truncation, tool-pair history, error messages | The loop must not wedge on a bad tool call | `repair_tool_arguments`, `truncate_bytes`, `session.undo` | test `repairs_malformed_tool_arguments` |

### 1.3 Ambiguous (high value; decided per build; shipped as default-on plugins)

| Capability | Why ambiguous | Decision in the port | Rationale |
| --- | --- | --- | --- |
| **Subagent delegation** (`task`, `call_omo_agent`, background tasks) | The loop can solve single-threaded work without it, but OmO's power is delegation | `plugin-subagents`, **on** | Keeps the loop minimal; one toggle disables nested agents. In this build background tasks run synchronously and return a task id; subagents get a reduced tool set and max 8 steps. |
| **Moore Automaton** | Session observability is not needed to answer a prompt, but it is required by this project and by Moore Automata parity | `plugin-moore-automaton`, **on** | In-process state machine (no sidecar), reverse-drive (`/moore`), watchdog. See section 4. |
| **Memory / Kibitzer** | The agent works without recall, but prior decisions matter over weeks | `plugin-memory-kibitzer`, **on** | Markdown notes in `~/.omo/code/memory`; recall injected into the system prompt; never stores secrets. |
| **Skills** | Knowledge is additive; core tools work without it | `plugin-skills`, **on** | 16 skills packaged under `skills/`; loaded by `skill` tool and `/skill`. |
| **Task system** | Todo/task lists are useful for multi-step work; not needed for single turns | `plugin-tasks`, **on** | `todo_write` + durable `task_*` with `blocked_by`. |
| **Session tools** | Cross-session search is optional at small scale | `plugin-session-tools`, **on** | `session_list/read/search/info`. |
| **Workflow commands** (`/ulw-execute`, `/refactor`, `/remove-ai-slops`, `/hyperplan`, `/handoff`, `/init-deep`) | Templates over the loop, not primitives | six separate plugins, **on** | Each can be disabled independently. |
| **LSP / AST-grep** | High code-health value but needs external binaries (`rust-analyzer`, `clangd`, `sg`) | `plugin-lsp`, `plugin-ast-grep`, **on** | Graceful fallback: `lsp_diagnostics` runs `cargo check` for Rust; AST-grep reports a clear install hint when `sg` is missing. |
| **Web search / fetch** | Network access is policy-sensitive | `plugin-web`, **on** | Individually toggleable; web search uses DuckDuckGo Lite, fetch strips HTML. |
| **Compaction** | Context hygiene can be configured independently | `plugin-compaction`, **on** | `/compact` keeps the latest 8 messages and inserts a summary marker. |
| **Monitor / watch** | Useful for long jobs, not needed for one-shot turns | `plugin-monitor`, **on** | Minimal armed-monitor registry. |
| **Comment checker** | Quality hook after edits | `plugin-comment-checker`, **on** | Flags long comment/doc lines for review. |
| **Compatibility layer** | Keeps OpenCode/Codex/Senpi muscle memory | `plugin-compat`, **on** | Included in the command families. |
| **Computer use** | OS-level capture/input is high risk, platform-specific, and experimental upstream | `plugin-computer-use`, **off** | `/computer on|off|status|stop|resume`; this build reports engine readiness and maps stop/resume to Moore freeze/resume rather than injecting synthetic input. |
| **Team mode** | Experimental and OFF by default upstream | `plugin-team-mode`, **off** | Roster + mailbox + status only; no nested teams. |
| **OpenClaw bridges** | External messaging with credentials/listeners | `plugin-openclaw`, **off** | Reports "not configured" until enabled. |

### 1.4 Optional (excluded from the native core; plugin or deferred)

| Capability in OmO Desktop | Classification | Why not native core | Disposition in the Rust port |
| --- | --- | --- | --- |
| Electron shell / Chromium / `server.asar` / `omo-server.exe` | Optional (architecture) | Root cause of OmO Desktop being slow; the whole point of the Rust port | **Excluded.** Native egui + in-process Rust; OpenCode Rune is the integrated desktop host path. |
| Cloud account, Clerk passkeys, device panel, phone viewer, T3 connect sidebar | Optional integration | Requires OmO account service and network identity | **Deferred.** Not needed for local development; mirrors the OmO Desktop feature list in `omo-desktop/feature-inventory.md`. |
| Pull Request code tab, GitHub PR review UI | Optional integration | GitHub-specific surface | **Deferred** (Git workflow plugin + `gh` via bash covers the work). |
| Mermaid/KaTeX/rich preview panels, file preview, diff viewer, office previews | Optional UI | OpenCode Desktop (Rune) already owns these native feature crates (`features/files`, `review`, `office`) | **Excluded from omo-desktop**; inherited from OpenCode in the integrated build. |
| Embedded browser (`browser`, `preview-panel`), terminal (`node-pty`), worktree manager | Optional UI | OpenCode Rune has `terminal-surface`, `browser`, `workspace-tools` | **Excluded from omo-desktop**; use OpenCode's native panes. |
| WSL runtime, cross-platform bundled runtime, tray attention/flash states, recovery phrase, Windows token worker | Optional OS polish | Distribution concerns | **Excluded**; documented in the `omo-desktop` mirror. |
| Voice dictation (Hex), accessibility snapshot workers | Optional | Platform-specific | **Deferred.** |
| Multi-model chains/fallbacks | Optional under this build | Moot with the single-model lock | **Excluded** (the lock is enforced at the resolver). |
| OpenCode/Codex plugin-host compatibility (`.mcp.json`, skills-embedded MCP, OpenClaw) | Optional | Host-specific | **Partial**: skills + `skill_mcp` stub + compat plugin. |
| Telemetry | Optional | Privacy default | **Off** (`omo.jsonc` `telemetry.enabled=false` respected; settings record it). |

### 1.5 Core extraction matrix — OmO Desktop surface → Rust port

| OmO Desktop surface (observed) | Core? | Rust module / plugin | Status |
| --- | --- | --- | --- |
| Chat / sessions (`_chat`, drafts, timeline) | Core | `omo-core::session`, `omo-desktop` chat panel | Native |
| Composer slash commands | Core | `omo-core::slash`, desktop suggestions + 62 commands | Native |
| Settings: models / general / appearance / projects / storage / diagnostics / tools / agent-runtime / network / integrations | Mixed | `omo-core::config`, `settings.json`, desktop side panels | Core subset native; cloud network/integrations deferred |
| Agent loop + tools | Core | `omo-agent` + `omo-core::tools` | Native (43 tools enabled) |
| Pull requests tab, diff panel, file preview, Mermaid/KaTeX | Optional | OpenCode Rune crates; not in omo-desktop | Deferred to OpenCode host |
| Computer session + snapshot/accessibility workers | Ambiguous | `plugin-computer-use` (off), `find_computer_engine` detection | Gated |
| Account gate, Clerk, keyring, device panel | Optional | — (uses existing local OpenRouter key) | Excluded |
| Tray, updater, recovery phrase | Optional | — | Excluded |
| Bundled omo-server/runtime, WSL | Optional | — | Excluded (in-process Rust) |

---

## 2. Item 2 — Non-core functionality packaged as preincluded plugins

### 2.1 Plugin model

- **Manifest:** `plugins/<id>/plugin.json` with `id`, `name`, `kind`, `category`, `description`, `tools`, `commands`, `skills`, `default_enabled`, `rationale`.
- **Loader:** `omo_core::plugins::PluginRegistry::from_config` loads the 6 native core capabilities + 23–26 preincluded plugin manifests from `OMO_PLUGINS_DIR` / `<exe>/plugins` / `<cwd>/plugins` / `~/.omo/code/plugins`, then applies user overrides from `omo.jsonc` and `~/.omo/code/settings.json`.
- **Gating:** `enabled_tool_specs()` and `is_command_enabled()` hide disabled plugins' tools and commands from the provider and the slash dispatcher; a disabled plugin returns an actionable message naming the `/plugin enable <id>` command.
- **Core protection:** `set_enabled` refuses to disable any `Core` capability ("'core-tools' is a core capability and cannot be disabled").
- **Preinclution:** the whole `plugins/` tree and `skills/` tree are copied by `scripts/install-windows.ps1` next to the binaries and into `~/.omo/code/skills`.

### 2.2 Plugin packaging table (all 26 in `plugins/`)

| Plugin id | Category | Default | Tools | Commands | Skills |
| --- | --- | --- | --- | --- | --- |
| plugin-moore-automaton | observability | on | moore_status, moore_drive | /moore | moore-automaton |
| plugin-memory-kibitzer | orchestration | on | memory_add, memory_search, memory_list | /memory, /remember | memory-kibitzer |
| plugin-subagents | orchestration | on | task, call_omo_agent, background_output, background_cancel | — | — |
| plugin-skills | knowledge | on | skill, skill_mcp | /skill, /skills | git, visual-qa, review-work, init-deep, ast-grep |
| plugin-tasks | orchestration | on | todo_write, task_create, task_get, task_list, task_update | /tasks | — |
| plugin-session-tools | knowledge | on | session_list, session_read, session_search, session_info | /sessions | — |
| plugin-ulw | workflow | on | — | /ulw-execute | ulw-research, ulw-execute |
| plugin-refactor | workflow | on | — | /refactor | refactor |
| plugin-remove-ai-slops | quality | on | — | /remove-ai-slops | remove-ai-slops |
| plugin-hyperplan | workflow | on | — | /hyperplan | hyperplan |
| plugin-handoff | workflow | on | — | /handoff | — |
| plugin-init-deep | knowledge | on | — | /init-deep | init-deep |
| plugin-review-work | quality | on | — | — | review-work |
| plugin-visual-qa | quality | on | — | — | visual-qa |
| plugin-git | workflow | on | — | — | git |
| plugin-lsp | knowledge | on | lsp_status, lsp_diagnostics, lsp_rename, lsp_find_references, lsp_symbols | — | — |
| plugin-ast-grep | knowledge | on | ast_grep_search, ast_grep_replace | — | ast-grep |
| plugin-web | knowledge | on | web_fetch, web_search | — | — |
| plugin-computer-use | automation | **off** | computer | /computer | computer-use |
| plugin-team-mode | orchestration | **off** | team_create, team_send, team_status | — | team-mode |
| plugin-monitor | automation | on | monitor_start, monitor_status, monitor_stop | — | — |
| plugin-compaction | orchestration | on | — | /compact | — |
| plugin-bug-report | observability | on | — | /bug | — |
| plugin-comment-checker | quality | on | comment_check | — | — |
| plugin-openclaw | automation | **off** | openclaw_send | — | — |
| plugin-compat | compat | on | — | — | — |

**Core (not in `plugins/`, always on):** `core-agent-loop`, `core-tools`, `core-config`, `core-slash`, `core-sessions`, `core-goal`.

### 2.3 Skills packaged (16)

`hyperplan`, `handoff`, `remove-ai-slops`, `review-work`, `visual-qa`, `git`, `init-deep`, `refactor`, `ulw-execute`, `ulw-research`, `moore-automaton`, `memory-kibitzer`, `ast-grep`, `team-mode`, `computer-use`, `frontend` — each is `skills/<name>/SKILL.md` with frontmatter and an actionable procedure; `/skill <name>` prints it and the `skill` tool loads it into the agent.

---

## 3. Item 3 — Moore Automata: comparison, contrast, use cases, visuals, adversarial debate

### 3.1 What the Moore Automata project is (Agentic-Resources/moore-automata)

Moore Automata is a state-machine control plane, debugger and workbench for agentic harnesses. A session is a Moore machine `(Q, Sigma, delta, lambda, q0)` whose output `lambda(q)` depends only on the current state. Harness events flow through adapters/hooks into a **Moore kernel on :4129**, which emits state, output, step frames and traces, and exposes **reverse-drive** (one command bus shared by UI/CLI/MCP/hooks), a **time machine** (freeze, fork, replay, branch diff), **gates + breakpoints** (pause/allow/deny/mutate), and **side panels/embeds** for IDE surfaces.

| Package | Role |
| --- | --- |
| `packages/plugin` | OpenCode v2 plugin + loopback sidecar (`:4139`): compiles one Moore automaton per session (`opencode-session:<id>`), steps it on prompt/tool/idle hooks, captures screenshot evidence, publishes to the private evidence repo, proxies reverse-drive verbs, trigger-first thread state + poll failsafe watchdog (`debugger`/`troubleshooter`/`prod-support` alerts). |
| `packages/debugger` | Debugger service (`:4129`) + Cockpit UI: NL→FSM compiler, SQLite step store, time machine (freeze/fork/replay), breakpoints + blocking step queue, symmetric reverse-drive, CDP X-Ray, hook auditor, OMC/OMX/OMA bridges, harness discovery/attach. Supports OpenCode (TUI/GUI/Server), Claude Code/Claude, Codex, Antigravity, OmO (+Desktop), OMC, OMX; unsupported harnesses are highlighted red. |
| `packages/orchestrators-backlog` | Orchestrators & Backlog plugin: offline hierarchy, backlog, review policy, stall recovery; includes a native OpenCode Desktop (Rune) side-panel GUI plugin. |
| `packages/desktop-panel` | Native side panel for OpenCode Desktop Rune: Psychoscript GUI plugin (`plugin.toml`, contract 1.22, capabilities `network` + `embeds`) adding a Moore Automata tab with Moore/Remote Web/Harnesses sub-tabs, Attach dropdown fed by `GET /api/harnesses/discover`, section links, and a moon theme toggle. |
| `dev/mount`, `scripts` | Research on mounting live TUI/GUI agent tools into the Moore GUI; production deploy script. |

### 3.2 Side-by-side: Moore Automata project vs. our Rust port

| Dimension | Moore Automata (Agentic-Resources/moore-automata) | Oh My OpenCode Rust port (this repo) |
| --- | --- | --- |
| **High-level purpose** | Cross-harness state-machine control plane, debugger, time machine and workbench; inspects and steers other tools' sessions | A coding agent itself (CLI + desktop) with an in-process Moore automaton as its session/observability model |
| **Language / runtime** | TypeScript/Bun services + browser Cockpit UI + Psychoscript desktop plugin (plus a planned Rust/Rune desktop fork) | Pure Rust (egui desktop + CLI + libraries); no sidecar, no browser |
| **Process topology** | Multi-process: harness → adapter/sidecar (:4139) → kernel (:4129) → SQLite; UI over HTTP/embeds | Single process: agent loop → Moore kernel → UI panels; only external I/O is OpenRouter HTTPS |
| **Automaton scope** | One automaton per session across harnesses; can also compile NL→FSM automata | One in-process automaton per session (`ses_*`); transitions recorded on every turn step |
| **State set** | Configurable; OpenCode sidecar compiles session automata; canonical states not fixed across harnesses | Fixed 8-state Moore machine: `idle`, `thinking`, `calling_tool`, `awaiting_tool`, `reviewing`, `complete`, `error`, `frozen`; output `lambda(q)` = `ready/reasoning/tool_call/tool_result/review/done/error/held` |
| **Event vocabulary** | Harness hook events (prompt, tool execute after, idle), drive verbs | `prompt`, `model_request`, `tool_request`, `tool_result`, `turn_completed`, `goal_complete`, `error`, `freeze`, `resume`, `rewind`, `replay` |
| **Persistence** | SQLite step store (`debugger.sqlite`), time-machine snapshots, branch diff | Session JSON (`~/.omo/code/sessions/<id>.json`) containing transitions (cap 512) and up to 64 snapshots |
| **Reverse-drive** | Symmetric verb set over HTTP/MCP/CLI/UI: freeze, resume, rewind, snapshot, replay, fork, gates, breakpoints | `/moore status|freeze|resume|snapshot|rewind|replay|dot` and `moore_drive` tool; snapshot / rewind (N steps or last snapshot) / replay from last snapshot |
| **Time machine** | Freeze, fork, replay, branch diff (forking creates a new automaton branch) | Snapshot + rewind + replay only (linear, no branch diff yet) |
| **Breakpoints / gates** | Blocking step queue: pause / allow / deny / mutate steps | Not implemented; the closest is `freeze` (suppresses transitions) |
| **NL→FSM compiler** | Yes (`nl-automaton-compiler`) | No (fixed canonical state machine) |
| **Harness discovery / Attach** | `GET /api/harnesses/discover` across Win32 processes+window titles, PATH/GUI apps, WSL, Docker; Attach dropdown in desktop panel | `/doctor` probes local OmO runtime + computer engine; no cross-harness attach |
| **UI surface** | Web Cockpit (embeddable sub-objects `canvas-stage`, `visual-canvas`, `tables`, `inspector`, `breakpoints`, `timemachine`, `omc`, `cdp`), OpenCode Desktop side panel | Native egui Moore panel (state/output/events/snapshots, buttons, transitions, Mermaid+DOT window), `/moore dot` in CLI |
| **Screenshot evidence** | Auto-capture on accepted change (Playwright / desktop fallback) → private evidence repo | Not in core; `/bug` writes a redacted report; visual-qa skill + OpenCode browser pane cover captures |
| **Watchdog** | Trigger-first thread state + poll failsafe raising specialist alerts | `ThreadTriggerState` port with `debugger`/`prod-support` alerts and stall threshold (60s) |
| **Extension mechanism** | Plugins, federation wire contract, harness adapters, Psychoscript desktop plugin | 26 preincluded manifests + 6 native core modules |
| **Verification** | Bun tests per package (reverse-drive, NL compiler, object manifest, CDP diff, step debugger...) | Cargo tests (24+6) + 33-check selftest; Moore tests cover full turn cycle, freeze/snapshot/rewind/replay, watchdog |
| **Dependencies** | OpenCode plugin host, Bun, SQLite, HTTP ports 4129/4139 | Rust std + serde/json/regex/ureq(native-tls)/egui; zero ports |

### 3.3 What is there / what is not (gap matrix)

| Capability | Moore Automata | Rust port | Action |
| --- | --- | --- | --- |
| Moore state + output semantics | Yes | Yes (canonical 8 states) | **Adopt/merge** (kept) |
| Reverse-drive verbs | Yes (full symmetric set) | Partial (freeze/resume/snapshot/rewind/replay) | **Adopt**; add fork/branch diff later |
| Watchdog specialist alerts | Yes (debugger/troubleshooter/prod-support) | Partial (debugger, prod-support) | **Adopt/merge** |
| HTTP kernel :4129 + SQLite | Yes | No | **Exclude from core; optional bridge** |
| NL→FSM compiler | Yes | No | **Exclude** (out of scope for a coding agent) |
| Breakpoints / gates / step queue | Yes | No | **Exclude now; next** |
| Time machine fork + branch diff | Yes | No (linear snapshots) | **Extend next** (fork field on automaton) |
| CDP X-Ray, hook auditor | Yes | No | **Exclude** (OpenCode/debugger domain) |
| Cross-harness discovery/attach | Yes | No | **Adopt later as plugin** |
| OpenCode Desktop side panel (Rune) | Yes | No (egui panel instead) | **Merge**: port to OpenCode `plugins/omo` + `features/omo` |
| Orchestrators & Backlog | Yes | Partial (goal/tasks/plugins/skills) | **Merge**: reimplemented as preincluded plugins |
| Screenshot evidence repo | Yes | No | **Optional plugin** |
| Agent loop + tools + model lock | No | Yes | **Ours** |
| Slash commands | Only harness command bus | 62 commands | **Ours** |

### 3.4 Visuals

#### 3.4.1 Moore Automata project architecture

```mermaid
flowchart LR
  subgraph Harnesses
    OC[OpenCode TUI/GUI/Server]
    CC[Claude Code / Codex / Antigravity]
    OMO[Oh My OpenAgent + Desktop]
  end
  OC -->|hooks: prompt, tool.after, idle| P[packages/plugin sidecar :4139]
  CC -->|adapter/hook| K[Moore kernel :4129]
  OMO -->|hooks| P
  P -->|POST /api/reverse/dispatch| K
  K --> DB[(SQLite step store)]
  K --> TM[Time machine: freeze/fork/replay]
  K --> BP[Breakpoints + step queue]
  K --> RD[Reverse-drive command bus]
  K --> HD[Harness discovery / Attach]
  RD --> COCKPIT[Cockpit UI / embeds]
  RD --> PANEL[OpenCode Desktop side panel plugin]
  K --> EVID[Evidence repo: PNG + metadata]
```

#### 3.4.2 Rust port architecture (in-process, no decoupled sidecar)

```mermaid
flowchart TB
  CLI[omo-code CLI] --> APP[omo-agent::App]
  GUI[omo-desktop egui] --> APP
  APP --> SLASH[omo-core::slash 62 commands]
  APP --> LOOP[agent loop: 24 steps, arg repair]
  LOOP --> PROV[OpenRouter provider - single model lock]
  LOOP --> TOOLS[core tools: read/write/edit/bash/grep/glob/ls]
  APP --> STATE[stateful tools: goal, memory, tasks, tasks, sessions, moore]
  STATE --> MOORE[omo-core::moore Moore machine + watchdog]
  APP --> PLUG[PluginRegistry 6 core + 26 preincluded]
  PLUG --> SKILLS[16 skills]
  APP --> STORE[SessionStore JSON + GoalState + MemoryStore]
  APP --> CFG[Config omo.jsonc + one-model catalog + key resolver]
  subgraph Mirrors[top-level submodules]
    OMA[oh-my-openagent dev]
    SENPI[oh-my-openagent-pi main]
    OMD[omo-desktop 0.0.71 mirror]
    OC[opencode dev]
  end
```

#### 3.4.3 Canonical Moore machine (state / output)

```mermaid
stateDiagram-v2
    [*] --> idle
    idle --> thinking: prompt / reasoning
    thinking --> calling_tool: tool_request / tool_call
    calling_tool --> awaiting_tool: tool_result / tool_result
    awaiting_tool --> thinking: model_request / reasoning
    thinking --> idle: turn_completed / ready
    thinking --> reviewing: review / review
    reviewing --> idle: turn_completed / ready
    thinking --> complete: goal_complete / done
    complete --> thinking: prompt / reasoning
    thinking --> error: error / error
    error --> thinking: prompt / reasoning
    idle --> frozen: freeze / held
    frozen --> idle: resume / ready
```

#### 3.4.4 One turn: events and recorded transitions

```mermaid
sequenceDiagram
    participant U as User
    participant A as App (omo-agent)
    participant M as Moore machine
    participant P as OpenRouter (DeepSeek only)
    participant T as Tools
    U->>A: prompt "fix the bug"
    A->>M: step(prompt) -> thinking
    loop up to 24 steps
      A->>P: chat completion (tools, single model)
      P-->>A: tool_calls [grep, read, edit]
      A->>M: step(tool_request) -> calling_tool
      A->>T: execute tool
      T-->>A: result
      A->>M: step(tool_result) -> awaiting_tool
      A->>M: step(model_request) -> thinking
    end
    P-->>A: final answer
    A->>M: step(turn_completed) -> idle (output ready)
    A-->>U: answer + saved session
```

#### 3.4.5 Where each Moore capability lives

```mermaid
quadrantChart
    title Moore Automata capabilities: value vs. cost to keep native
    x-axis Low cost --> High cost
    y-axis Low value --> High value
    quadrant-1 Keep native
    quadrant-2 Evaluate
    quadrant-3 Drop
    quadrant-4 Plugin
    State output semantics: [0.15, 0.95]
    Reverse-drive verbs: [0.25, 0.85]
    Watchdog alerts: [0.3, 0.8]
    Snapshots rewind replay: [0.2, 0.75]
    Cross-harness attach: [0.65, 0.7]
    Fork branch diff: [0.55, 0.65]
    Breakpoints step queue: [0.7, 0.6]
    HTTP kernel SQLite: [0.8, 0.5]
    CDP X-Ray hook auditor: [0.85, 0.45]
    NL to FSM compiler: [0.75, 0.35]
```

### 3.5 Use cases and applications (examples)

1. **Stuck tool loop triage.** A bash call hangs; `ThreadTriggerState` fires a `debugger` alert after the 60 s stall threshold. The user runs `/moore snapshot before-kill`, `/moore freeze`, inspects the last transitions (`thinking --tool_request--> calling_tool`), kills the tool, then `/moore resume` / `/moore rewind`.
2. **Risky refactor with a rollback point.** Before a large refactor, `/moore snapshot pre-refactor`. If the result regresses, `/moore rewind` restores the snapshot state and event count; `/moore replay` re-emits the recorded transition suffix to compare behaviour deterministically.
3. **Regression fixtures from real traces.** Export transitions (session JSON) and replay them in tests to assert the end state/output; the Moore unit tests already assert the full cycle (`idle → thinking → calling_tool → awaiting_tool → thinking → idle`).
4. **Cross-harness audit (future bridge).** When `MOORE_BASE_URL=http://127.0.0.1:4129` is set, forward our transitions to the Moore Automata kernel so the Cockpit and the OpenCode Desktop side panel can show a Rust-port session next to OpenCode/Claude/Codex/Antigravity sessions.
5. **Multi-harness research.** Compare the Rust port's state sequence against OmO Desktop or OpenCode sidecar traces for the same task; divergences point to prompt/tool-loop differences.
6. **Desktop observability.** In `omo-desktop`, the Moore panel shows live state/output/events/flags and lets a human freeze or snapshot without touching the CLI; the Diagram window renders Mermaid/DOT for documentation and debugging.

### 3.6 Two-agent adversarial debate on Moore Automata

Two agents argue the specifics. **Agent A = "Core-Integrator"** (argues for an in-process Rust Moore kernel inside the agent, minimal external surface). **Agent B = "World-Cockpit"** (argues Moore Automata should be the external control plane, keeping its :4129 kernel, SQLite time machine, discovery and desktop panel as the single source of truth).

**Round 1 — Architecture: in-process kernel vs. external service**

- **A:** Every extra process is a failure domain. OmO Desktop already pays Electron + `omo-server.exe` + sidecar; the port's whole reason to exist is to remove that. An in-process Moore machine costs ~300 lines of Rust, has no port, no serialization boundary and cannot drift from the agent loop because it is stepped by the same code that calls the provider and tools. Our selftest proves the state machine in milliseconds.
- **B:** A service gives one source of truth across harnesses. The Cockpit, MCP, CLI and desktop panel all share the :4129 command bus; a session can be inspected even when the harness process dies; SQLite survives restarts and supports replay/fork/branch diff. In-process state dies with the process and can't be seen by another tool.
- **Rebuttal — A:** The session JSON already persists transitions and snapshots across restarts. Cross-process visibility can be added without making the service mandatory: emit the same events to :4129 when configured. Mandatory service = coupling; optional bridge = interoperability.
- **Verdict:** In-process kernel is the core; the :4129 bridge is an optional adapter. **Adopt A for this port.**

**Round 2 — Semantics: canonical 8 states vs. configurable automata**

- **A:** A fixed Moore machine with explicit output `lambda(q)` is checkable and teachable. Every event name maps deterministically; tests assert transitions; the UI shows one vocabulary. It also directly implements the definition (output depends only on state).
- **B:** Moore Automata compiles NL→FSM and models each harness's real lifecycle; a fixed 8-state set loses fidelity (no gates/breakpoints, no review sub-states, no per-tool states). Configurable automata are the product's value.
- **Rebuttal — B concedes:** For a coding agent, the 8 lifecycle states are the useful abstraction; configurable automata matter when synthesizing arbitrary control logic, not when tracking a turn. But the event names must match the Moore Automata vocabulary so traces can be merged.
- **Verdict:** Keep the 8 canonical states, but standardize event names (`prompt`, `model_request`, `tool_request`, `tool_result`, `turn_completed`, `goal_complete`, `error`, `freeze`, `resume`, `rewind`, `replay`) and expose Mermaid/DOT + JSON. **Merge A's state set with B's wire vocabulary.**

**Round 3 — Time machine: snapshots vs. SQLite fork/replay**

- **A:** Snapshots + rewind + replay cover the day-to-day need (rollback, deterministic re-emission) with zero dependencies. `Snapshot { id, label, state, event_count, history_len }` is enough to restore state and event count; replay re-emits the suffix from the last snapshot.
- **B:** SQLite step store enables time travel across sessions, branch diff, breakpoint step queue, and audit. Snapshots are linear; fork/branch diff cannot be expressed.
- **Rebuttal — A:** Fork/branch diff is valuable but not core; a `forked_from` field on the automaton plus session copy gives 80% at 5% cost. SQLite can come later as an export target from session JSON.
- **Verdict:** Ship snapshots/rewind/replay now; add `fork` (clone session + `forked_from` metadata) and optional JSON export compatible with :4129 as the next step. **Adopt A now, keep B's fork concept on the roadmap.**

**Round 4 — Integration & UX: egui panel vs. Psychoscript side panel**

- **A:** `omo-desktop` is one Rust binary with a top menu, side-panel sections and a chat window; the Moore panel reuses the same `App` state, so click → freeze is instantaneous and works offline. No plugin host, no contract version drift.
- **B:** The real OpenCode Desktop is Rune. Moore Automata's `packages/desktop-panel` proves a Psychoscript plugin can add a Moore tab, Attach dropdown, embeds and theme toggle inside OpenCode Desktop, co-existing with Review/Terminal/Orchestrators tabs. A separate egui app is a second product, not an integration.
- **Rebuttal — A:** Both are needed: `omo-desktop` works today (built and runnable on this machine) and is the reference UX; the OpenCode Rune integration needs MSVC + Rune and lands as `plugins/omo` + `features/omo` using `omo-core` unchanged. The plugin can embed the same panels and call `omo-code --eval` / `/moore`.
- **Verdict:** Keep the native egui panel as the shipped app; **merge** the Psychoscript side-panel shape into the OpenCode fork plan. Do not make the egui app depend on the plugin host.

**Round 5 — Risk, security, ops: ports/permissions vs. in-process**

- **A:** No listening ports means no localhost attack surface; the only secret is the OpenRouter key, held in memory and never logged; permissions are explicit (`plugin-computer-use` off by default). One process = simple ops on Windows.
- **B:** The kernel on 127.0.0.1 already requires local trust; the Cockpit has more features (CDP X-Ray, hook audit) that need OS access. A shared service centralizes policy.
- **Rebuttal — B:** Moore Automata's own threat model gates computer-use and screenshot capture; those are orthogonal to *who hosts the state machine*. Centralizing policy can still be done via a bridge.
- **Verdict:** In-process wins on risk for the agent; the optional bridge must stay loopback-only and off by default. **Adopt A.**

**Debate outcome — adopt / exclude / merge**

| Decision | Items |
| --- | --- |
| **Adopt** | Moore state/output semantics; 8 canonical states; reverse-drive verbs freeze/resume/snapshot/rewind/replay; snapshot/restore by event count; replay from last snapshot; trigger-first thread state + watchdog alerts; Mermaid/DOT export; `/moore` slash commands; watchdog threshold config (stall_ms 60 000, poll_ms 30 000). |
| **Merge** | Event names compatible with the Moore Automata kernel; canonical transition table documented; Orchestrators & Backlog features reimplemented as preincluded plugins (goal/tasks/skills/plugins); side-panel concept reused in OpenCode `plugins/omo`; optional loopback bridge to :4129 when `MOORE_BASE_URL` is set (design now, ship next); `fork` metadata on sessions. |
| **Exclude (from core)** | Mandatory :4129/:4139 sidecars; SQLite step store; NL→FSM compiler; CDP X-Ray; hook auditor; breakpoints/step queue in core; screenshot evidence publisher in core; cross-harness process discovery in core. |

**Extrapolated suggestions**

1. **`/moore export|import <path>`** — JSON trace exchange with the Moore Automata kernel; makes the optional bridge trivial and enables golden-trace fixtures.
2. **`/moore fork [label]`** — clone the session + automaton with `forked_from`, the 80/20 version of the time-machine branch diff.
3. **Loopback bridge** — when `MOORE_BASE_URL` is set, POST transitions to `/api/moore/dispatch` asynchronously; never block the turn; keep it off by default.
4. **Watchdog escalation ladder** — stall → `debugger`; frozen → `prod-support`; repeated errors → `troubleshooter`; resolve on next healthy transition (the struct supports `resolve(id)`).
5. **Trace-backed tests** — record real transitions as fixtures; assert the canonical end state/output in CI (deterministic replay).
6. **OpenCode Desktop plugin** — ship `plugins/omo` (contract 1.22 shape, capabilities `network`+`embeds`, side-panel tab) modeled on `packages/desktop-panel`, and a `features/omo` Rust crate that depends on `omo-core` by path.
7. **Attach concept** — surface `/doctor` probe results as an "Attach" menu (OpenCode TUI/GUI, OmO Desktop, Rust port) in the desktop app.
8. **State-level gates** — future breakpoints before `calling_tool` (allow/deny/mutate), matching the Moore Automata step queue without moving it into core.
9. **Telemetry-free audit** — write a compact trace per session under `~/.omo/code/traces/` (opt-in) for postmortems.

### 3.7 Roadmap derived from the Moore analysis

| When | What | Why |
| --- | --- | --- |
| Shipped now | In-process Moore machine, watchdog, `/moore` verbs, Mermaid/DOT, session snapshots, tests | Core observability without coupling |
| Next (plugin) | `/moore fork`, `/moore export/import`, optional :4129 bridge, trace files | Time machine parity + interop |
| Next (OpenCode fork) | `plugins/omo` side-panel plugin + `features/omo` crate in `opencode/` | True OpenCode Desktop integration |
| Later | Attach/discovery, breakpoints/gates, Cockpit embed | Full Moore Automata workbench parity where it adds value |

---

## 4. Item 4 — Do the same for Oh My OpenAgent Pi (senpi)

### 4.1 What senpi is

`code-yeongyu/senpi` is an opinionated fork of `badlogic/pi-mono` (MIT, default `main`) that powers OmO 5.0 (OmO Native). It is a TypeScript monorepo with packages: `chord` (application-composition runtime for services, replicated state, RPC, plugins), `telemetry`, `pi-ai` (unified multi-provider LLM API), `pi-agent-core` (agent runtime + tool calling + state), `pi-coding-agent` (interactive coding agent CLI), `pi-tui` (differential-rendering terminal UI), plus server/client/protocol/pty/session-backends/machine-ops/codemode/realm-registry. It brands pi's coding agent as `senpi` and ships curated builtins: dynamic intent-gate prompt, `todowrite` + continuation, per-model prompt presets, compaction, `gpt-apply-patch`, native Anthropic/OpenAI web search, bash-timeout, tool-pair-guard, permission-system, goal, `btw`, `ask-user`, handoff-hint, and more. Its README is explicit: *"senpi is intentionally lighter than OMO — single CLI binary, not an opencode plugin. Some OMO concepts (Discipline Agents, Team Mode, Skills, Hashline, Ralph Loop, `/init-deep`) have no 1:1 senpi counterpart."*

Registered senpi slash commands observed in source include: `account`, `claude-account`, `cursor-account`, `gpt-account`, `answer`, `btw`, `diff`, `files`, `goal`, `goal-wake`, `keybindings`, `help`, `history`, `hooks`, `ir`, `lookat`, `loop`, `mcp`, `fallback`, `reasoning`, `efforts`, `tui`, `rules`, `reload-rules`, `fast`, `stop`, `todo`, `ttsr`, `websearch`, `name`, `export`, `prepare-dialog`, `usage`, plus the `pi-*` extension family (`pi-lsp-client`, `pi-ast-grep`, `pi-comment-checker`, `pi-task`, `pi-goal`, `pi-todotools`, `pi-rules`, `pi-nested-agents-md`, `pi-websearch`, `pi-webfetch`, `pi-sandbox`, `pi-apply-patch`, ...).

### 4.2 Core / ambiguous / optional for senpi (Pi)

| Tier | Capability | Why | Port disposition |
| --- | --- | --- | --- |
| **Core** | `pi-agent-core` loop: tool calling, state, retries | The runtime itself | **Native** (`omo-agent`), rewritten in Rust |
| **Core** | `pi-ai` unified provider API | Model access; here narrowed to OpenRouter + one model | **Native** (`OpenRouterProvider`, single-model lock) |
| **Core** | Core coding tools (read/write/edit/bash/grep/glob/ls) | Irreducible | **Native** (`core-tools`) |
| **Core** | Dynamic intent-gate prompt / per-model prompt presets | senpi's identity; forces understanding before tools | **Adopted** as system-prompt operating rules + agent prompts per category |
| **Core** | Session persistence + resume | Continuity | **Native** (`SessionStore`) |
| **Core** | Tool-pair guard + compaction + tool-result truncation | Loop health | **Adopted**: `undo/redo`, `compact`, output truncation |
| **Core** | Permission system (allow/deny, JSONL storage, prompts) | Safety boundary | **Adopted in spirit**: plugin gating + tool enablement; JSONL rule storage is next |
| **Core** | `gpt-apply-patch` semantics | Precise edits | **Adopted** as exact-match `edit` (replace_all option) |
| **Ambiguous** | Builtin vs extension overlap (LSP, AST-grep, comment-checker, task, goal, todo, websearch) | Present both as senpi builtins and `pi-*` extensions / OmO plugin | **Decided**: each is a toggleable plugin in the port; default-on except computer/team/openclaw |
| **Ambiguous** | Native provider search/fetch policy extensions (`pi-anthropic-web-search`, `pi-openai-web-search`, `pi-google-*`) | Provider-specific tool injection | **Excluded**: one provider (OpenRouter), generic `web_search`/`web_fetch` plugin instead |
| **Ambiguous** | Sandbox backends (`pi-sandbox`: native, Docker, justbash, QEMU, SSH) | Valuable but heavy; not needed for local dev | **Deferred** (next plugin) |
| **Ambiguous** | RPC / `--mode json|rpc` / chord runtime | Host embedding protocol | **Deferred** (our CLI is process-local; `--eval`/stdin scripting covers automation) |
| **Ambiguous** | Bash timeout enforcement | Safety/perf | **Adopted**: `timeout_secs` with kill (default 120 s, capped 1800 s) |
| **Optional** | `pi-* ` standalone extension suite: `pi-websearch`, `pi-webfetch`, `pi-ast-grep`, `pi-lsp-client`, `pi-comment-checker`, `pi-nested-agents-md`, `pi-rules`, `pi-task`, `pi-goal`, `pi-todotools`, `pi-sandbox`, `pi-cua-integration`, `pi-anthropic-*`, `pi-openai-*`, `pi-google-*` | Add-ons | **Mapped** to plugins/skills; provider-specific ones excluded |
| **Optional** | Telemetry (`pi-telemetry`), Slack bot, vLLM pods, web UI, themes, custom provider examples | Distribution/ops | **Excluded** |
| **Optional** | `pi-tui` differential renderer, keybindings, `/tui`, `/export`, `/answer`, `/btw`, `/history`, `/diff`, `/files` | Interactive TUI polish | **Partial**: omo-code REPL prints banner/prompt/events; desktop app provides chat UI. `diff`/`files`/export are next CLI improvements. |

### 4.3 Side-by-side: senpi (Oh My OpenAgent Pi) vs. OmO Desktop vs. our Rust port

| Dimension | senpi (Pi) | OmO Desktop 0.0.71 | Rust port |
| --- | --- | --- | --- |
| Runtime | Bun/TypeScript CLI | Electron + bundled omo-server/runtime | Pure Rust single binary (CLI + egui) |
| Agent loop | `pi-agent-core` | omo-server (senpi-based) | `omo-agent` |
| Providers | 40+ via pi-ai, subscriptions, custom | OmO Native providers/accounts | OpenRouter only, single model |
| Tools | builtin + extensions | 12–38 config-gated OmO tools | 43 enabled (48 specs) |
| Slash commands | 30+ registered commands + pi builtins | OmO Native commands + chat UI | 62 commands + aliases |
| Extensions | builtin extensions + `pi-*` packages | plugins (Moore Automata, orchestrator backlog) | 26 preincluded manifests + 6 core |
| Storage | JSONL sessions, config files | `~/.omo`, sqlite, sessions | `~/.omo/code/sessions/*.json`, memory md, settings.json |
| UI | differential TUI (`pi-tui`) | React web client in Electron | egui native desktop + ANSI CLI |
| Model policy | multi-model chains | multi-model, model profiles | single model lock |
| Platform | macOS/Linux/Windows via Bun | Electron all platforms | Windows x64 (GNU Rust) built here; code is cross-platform |

### 4.4 senpi visuals

```mermaid
flowchart LR
  subgraph senpi[senpi / Oh My OpenAgent Pi]
    TUI[pi-tui] --> CA[pi-coding-agent]
    CA --> AC[pi-agent-core]
    AC --> AI[pi-ai providers]
    CA --> EXT[builtin extensions + pi-* packages]
    CA --> CH[chord RPC / server / client]
  end
  subgraph Rust[Rust port]
    CLI[omo-code] --> APP[omo-agent App]
    GUI[omo-desktop] --> APP
    APP --> PROV[OpenRouter provider - 1 model]
    APP --> REG[plugins + skills]
    APP --> M[Moore machine]
  end
  CA -. concepts adopted: intent gate, presets, compaction, tool-pair guard, permissions .-> APP
  EXT -. mapped to plugins: lsp, ast-grep, comment-checker, task, goal, todo .-> REG
```

### 4.5 senpi use cases / examples

1. **Intent-gated turn.** Like senpi's dynamic prompt, the port's system prompt forces intent/workspace awareness and "read before edit". Example: asking "fix the failing test" leads to `grep` + `read` + `bash cargo test` before any `edit`.
2. **Compaction + tool-pair safety.** After a long session, `/compact` keeps the last 8 messages and inserts a summary marker; `/undo` removes a whole user/assistant exchange so tool results can't be orphaned.
3. **Goal loop (pi-goal).** `/goal ship the Rust port` injects a continuation prompt on the next turn; the agent calls `update_goal(status:"complete")` after verifying; `/goal pause` stops continuation.
4. **Extension mapping.** A user who installed `pi-lsp-client` / `pi-ast-grep` / `pi-comment-checker` gets the same capabilities via `plugin-lsp`, `plugin-ast-grep`, `plugin-comment-checker` (toggleable).
5. **Delegation (pi-task).** `task(subagent_type:"explore")` runs a read-only subagent with read/grep/glob/ls/skill tools (8-step cap) and returns evidence.
6. **Rules (pi-rules / pi-nested-agents-md).** The port reads `AGENTS.md` from the workspace into every system prompt (capped at 6 000 chars); nested walk-up injection is a next-step improvement.

### 4.6 Extrapolated suggestions from the Pi analysis

- Add a **rules plugin** that walks up from edited files to inject nested `AGENTS.md` (parity with `pi-nested-agents-md`).
- Add **`diff`/`files`/`history`/`export`** slash commands (the senpi TUI conveniences we lack).
- Add a **sandbox plugin** (process-level allowlist / working-directory confinement) before enabling unattended long runs.
- Adopt **permission profiles** (JSONL allow/deny rules) in `~/.omo/code/permissions.jsonl` with prompts in the desktop app.
- Keep a **provider-neutral boundary** so switching from OpenRouter to another provider later doesn't touch `omo-core`; the single-model lock stays a config layer, not a provider rewrite.
- Offer a **senpi/OmO config import** command (`/doctor` already reports config sources; a `/setup import` could carry over auth.json + omo.jsonc — the existing auth.json is already reused).


---

## 5. Item 5 — Integration: what shipped in Rust and how it maps to OpenCode

### 5.1 Workspace layout

```text
oh-my-opencode/
  Cargo.toml                     workspace (edition 2021, Rust 1.100.1)
  crates/
    omo-core/                    config, model lock, agents, plugins, slash, tools registry, session, goal, memory, plan, moore, util
    omo-agent/                   OpenRouter provider, agent loop (App), fs/shell tools, stateful tools, subagents, web
    omo-cli/                     bin omo-code: REPL, --print, --eval, --selftest, --doctor, --list-*...
    omo-desktop/                 bin omo-desktop: egui native desktop app (menus, panels, chat, slash autocomplete, Moore inspector)
  plugins/                       26 preincluded manifests (plugin.json) + README
  skills/                        16 SKILL.md skill sets
  scripts/                       install-windows.ps1, launch-desktop.ps1, verify-install.ps1, sync-upstreams.sh
  docs/                          this discussion, integration, mirrors, install/model policy
  oh-my-openagent/               submodule -> Agentic-Resources/oh-my-openagent (dev)
  oh-my-openagent-pi/            submodule -> Agentic-Resources/oh-my-openagent-pi (main)
  omo-desktop/                   submodule -> Agentic-Resources/omo-desktop (main)
  opencode/                      submodule -> Agentic-Resources/opencode (dev)
```

### 5.2 Feature implementation map (OmO capability -> Rust code)

| Capability | Implementation |
| --- | --- |
| `omo.jsonc` JSONC loading (comments, trailing commas, user + project merge) | `omo-core::config::strip_jsonc`, `Config::load` (unit tested) |
| Single-model catalog + rejection | `omo-core::model` (`AVAILABLE_MODELS`, `resolve_model`, `normalize_reasoning`) |
| Credential resolution (no leaks) | `omo-core::config::resolve_openrouter_key` (env → auth.json → opencode auth → omo.jsonc); `Credential` Debug redacted |
| Agents/categories + config overrides | `omo-core::agents` (13 built-ins; model locked; reasoning/disable/prompt_append overrides) |
| Plugins + gating | `omo-core::plugins` (6 core + 26 manifests; `set_enabled`, `enabled_tools`, `enabled_commands`, `is_enabled`) |
| Slash commands | `omo-core::slash` (62 commands, aliases, tokenization, suggestions, help) + `App::handle_slash` |
| Tool schemas | `omo-core::tools` (48 specs; every plugin tool has a spec — unit tested) |
| Tool execution | `omo-agent::tools_exec` (read/write/edit/bash/grep/glob/ls/web_fetch/skill/comment_check) + `app_tools.rs` (goal, moore, memory, tasks, todo, session tools, subagents, lsp, ast-grep, web_search, computer, team, monitor, openclaw) |
| Agent loop | `App::run_turn`: system prompt, provider call, tool-call cycle, 24-step cap, events, Moore transitions, goal iteration, session save |
| Subagents | `run_subagent` (reduced tool set, read-only for explore/plan/reviewers, 8-step cap) |
| Background tasks | synchronous execution + task id/result registry (documented limitation) |
| Moore automaton | `omo-core::moore` (8 states + outputs, transitions, snapshots, drive verbs, mermaid/dot, `ThreadTriggerState`) |
| Goal | `omo-core::goal` + `create_goal`/`update_goal`/`get_goal` tools + `/goal`, `/stop-continuation` |
| Memory | `omo-core::memory` (markdown frontmatter notes, keyword scoring, recall injection) |
| Sessions | `omo-core::session` (JSON store, undo/redo stack, compact), `omo-core::plan` (plan checklist + boulder) |
| Install/config/launch | `scripts/install-windows.ps1`, `verify-install.ps1`, `launch-desktop.ps1` |

### 5.3 Native OpenCode integration (not decoupled)

The port is designed so the same `omo-core` / `omo-agent` crates plug into OpenCode's Rust codebase without a sidecar:

- `opencode/` is the latest `anomalyco/opencode` `dev` branch with full history in `Agentic-Resources/opencode` (upstream remote preserved).
- OpenCode Desktop (Rune) is a Cargo workspace with 47 `features/*` crates and an embedded **Psychoscript** plugin contract (`contract.json`, `plugins/<id>/plugin.toml` + JS). The Moore Automata `packages/desktop-panel` already proves a contract-1.22 plugin can add a side-panel tab + Attach dropdown + embedded cockpit to OpenCode Desktop; our `plugins/omo` follows that shape.
- OpenCode TUI (`packages/cli-rs`) is a separate Rust workspace whose crates (`tui`, `plugin`, `store`, ...) accept `plugin.toml` + `init.js` and TypeScript TUI plugins via Bun.
- Planned fork commits (documented in `docs/integration-opencode-native.md`): `packages/desktop/features/omo` (`opencode-feature-omo`) + `packages/desktop/plugins/omo/` + composer-input slash entries; `packages/cli-rs/crates/omo` (`opencode-omo`) + TUI slash entries. Because the full Rune desktop build requires MSVC + Rune (not installed here; Moore Automata's README notes the same blocker), these are specified as the next fork branch rather than claimed as compiled.
- Everything in the agent loop, tools, Moore automaton, slash registry, plugins, config, sessions, goal and memory is already native Rust in this repo and UI-agnostic — it has no dependency on the egui app, so embedding it in OpenCode is a wiring task, not a rewrite.

### 5.4 Development-work parity check (vs. what we've been doing)

| Task we do | OmO Desktop | Rust port |
| --- | --- | --- |
| Read/search/edit code | read/grep/glob/edit/write | same (native) |
| Run builds/tests | bash | bash with timeout, output truncation |
| Plan multi-step work | /ulw-execute, todos, tasks | /ulw-execute (plan + boulder), todo_write, task_* |
| Persistent goal across turns | goal subsystem | create_goal/update_goal/get_goal, /goal, continuation prompt |
| Delegate research | task/call_omo_agent | task/call_omo_agent (sync now) |
| Review/QA workflows | review-work, visual-qa skills | same skills + /remove-ai-slops, /hyperplan |
| Memory | Kibitzer memory | /remember, /memory, auto recall injection |
| Session resume | /resume, sessions | JSON store, /sessions, /resume, --resume |
| Moore observability | plugin + sidecar | in-process Moore machine, /moore verbs, watchdog |
| Slash commands | OmO Native/Desktop commands | 62 commands incl. every built-in |
| Model policy | multi-model | locked to DeepSeek: V4.1 Flash 1214 {TEE} |
| Cross-session search | session tools | session_search/session_list/session_read |
| Bug report | /bug | /bug -> redacted markdown bundle |
| Desktop UI | Electron | native egui (menus, side panels, chat, inspector) |

### 5.5 Honest limitations (not yet at OmO Desktop parity)

- **Not compiled into OpenCode Rune yet**: no MSVC/Rune toolchain here; the `opencode/` fork is checked out and the integration contract is documented, but `features/omo` / `plugins/omo` are the next fork commits.
- **No streaming token deltas** (non-streaming OpenRouter call); UI shows status/tool events and the final answer.
- **Background subagents run synchronously** (return a `bg_*` id + result immediately).
- **LSP** is not a full language-server client: `lsp_diagnostics` runs `cargo check` for Rust; `lsp_rename/find_references/symbols` report that no live LS session is attached. **AST-grep** shells out to `sg` when installed.
- **Web search** uses DuckDuckGo Lite HTML (no provider API key); **web_fetch** strips HTML.
- **Computer use** detects the real `senpi-desktop-engine.exe` and gates the plugin, but does not synthesize OS input in this build; stop/resume map to Moore freeze/resume.
- **Team mode / OpenClaw** are minimal registries; **ui/CLI**: omo-desktop is egui, not Rune; diffs/Mermaid/KaTeX rendering aren't in omo-desktop (OpenCode owns those).
- **No cloud account, device sync, phone viewer, PR tab, WSL runtime** (excluded by design).

---

## 6. Items 6 & 7 — Branching, review, testing, installation, launch, single model

### 6.1 Branch workflow used

Git ref namespace constraint: a branch named `dev` prevents any `dev/<feature>` ref (`refs/heads/dev` is a file). The project's development process therefore uses flat branches. This repo used:

```text
main
└── dev                              integration branch
    ├── dev-feat-foundations         (from main) submodules, README, scripts
    ├── dev-feat-rust-core           (from dev)  omo-core, omo-agent, omo-cli
    ├── dev-feat-desktop-ui          (from dev)  omo-desktop
    ├── dev-feat-plugins             (from dev)  plugins/, skills/
    └── dev-feat-discussion          (from dev)  docs/, final README
merge: dev-feat-* -> dev (--no-ff, no PR required per instruction) -> main (--no-ff)
```

Remote: `origin = https://github.com/Agentic-Resources/oh-my-opencode.git`.

### 6.2 Review and testing evidence

| Check | Command | Result |
| --- | --- | --- |
| Core unit tests | `cargo test -p omo-core` | 24 passed, 0 failed |
| Agent unit tests | `cargo test -p omo-agent` | 6 passed, 0 failed |
| CLI hermetic selftest | `omo-code --selftest` | 33 passed, 0 failed |
| Single model catalog | selftest + `--list-models` | exactly 1 model: DeepSeek: V4.1 Flash 1214 {TEE} |
| Model rejection | selftest `model-lock-refusal` | other models refused |
| Slash coverage | selftest `slash-command-coverage` | 62 commands (incl. OmO Native family) |
| Plugin gating | selftest `plugin-toggle`, `core-plugin-protected` | plugin toggles; core protected |
| Moore reverse-drive | selftest `moore-reverse-drive`, `moore-diagram` | snapshot/freeze/resume/rewind + mermaid/dot |
| Agent loop tool execution | selftest `agent-loop-tools` | write + create_goal executed; final answer returned; session persisted |
| OpenRouter body | unit test | model = deepseek/deepseek-v4.1-flash-1214:tee; reasoning effort; tools auto |
| Desktop build | `cargo build --release -p omo-desktop` | succeeded on Windows GNU 1.100.1 |
| Install verification | `scripts/verify-install.ps1` | see install evidence below |

### 6.3 Installation, configuration, launch, model policy

- Built release binaries: `target/release/omo-code.exe`, `target/release/omo-desktop.exe`.
- Installed to `%LOCALAPPDATA%\Programs\oh-my-opencode\` with `plugins/`, `skills/`, CLI shim in `%USERPROFILE%\.local\bin\omo-code.exe`, skills in `~/.omo/code/skills`, settings in `~/.omo/code/settings.json`, and Desktop + Start Menu shortcuts `Oh My OpenCode.lnk`.
- Uses the existing OpenRouter key from `~/.omo/agent/auth.json` (never copied into the repo or printed).
- Only model available post-install: **DeepSeek: V4.1 Flash 1214 {TEE}** — verified by `omo-code --list-models` (1 line), `/models`, `/doctor` ("PASS model lock: 1 model(s) exposed"), and `--selftest`.
- Launched on the desktop via the shortcut / `scripts/launch-desktop.ps1` (see final report for process + screenshot verification).

---

## 7. Appendix A — Slash command inventory (62)

| Command | Args | Plugin | Summary |
| --- | --- | --- | --- |
| /help | [command] | core-slash | List every command or show help for one |
| /commands | | core-slash | List slash commands with owning plugin |
| /status | | core-config | Session, model, plugin, tool and Moore state |
| /doctor | | core-config | Config, key, model lock, toolchain, OmO runtime checks |
| /model | [model] | core-config | Show/enforce the only available model |
| /models | | core-config | List the post-install catalog (1 model) |
| /agent | [name] | core-agent-loop | Show/switch active agent or category |
| /agents | | core-agent-loop | List categories and agents |
| /thinking | [level] | core-agent-loop | Show/set reasoning effort |
| /efforts | [level] | core-agent-loop | Set reasoning effort directly |
| /goal | [objective\|pause\|resume\|clear\|show] | core-goal | Persistent session goal |
| /stop-continuation | | core-goal | Pause goal + clear boulder |
| /refactor | <target> [--scope] | plugin-refactor | Refactor workflow |
| /ulw-execute | [plan] [--worktree] ... | plugin-ulw | Execute a plan with boulder state |
| /remove-ai-slops | [path] | plugin-remove-ai-slops | Remove AI code smells / junk tests |
| /handoff | [notes] | plugin-handoff | Write structured handoff |
| /hyperplan | <goal> | plugin-hyperplan | Adversarial planning workflow |
| /init-deep | [flags] | plugin-init-deep | Generate hierarchical AGENTS.md |
| /skill | <name> | plugin-skills | Load SKILL.md instructions |
| /skills | | plugin-skills | List enabled skills and locations |
| /plugins | | core-config | Core + preincluded plugins with state |
| /plugin | <enable\|disable\|status> <id> | core-config | Toggle a preincluded plugin |
| /moore | [verb] | plugin-moore-automaton | Status, freeze, resume, snapshot, rewind, replay, dot |
| /computer | on\|off\|status\|stop\|resume | plugin-computer-use | Control native computer use |
| /memory | [list\|search\|add\|clear] | plugin-memory-kibitzer | Inspect/search memory |
| /remember | <text> | plugin-memory-kibitzer | Save a durable memory note |
| /sessions | | plugin-session-tools | List persisted sessions |
| /resume | [id] | plugin-session-tools | Resume a session |
| /new | [title] | core-sessions | New session |
| /clear | | core-sessions | Clear transcript |
| /compact | | plugin-compaction | Compact transcript |
| /undo, /redo | | core-sessions | Undo/redo last exchange |
| /tasks | | plugin-tasks | Todos + durable tasks |
| /tools | | core-tools | Enabled tools and owning plugins |
| /bug | [note] | plugin-bug-report | Redacted diagnostic report |
| /theme | [light\|dark\|system] | core-config | Desktop theme |
| /version | | core-config | Version + model |
| /quit | | core-slash | Exit (aliases exit, q) |
| /init, /recompile, /memory-repository, /sleeptime, /reflect, /dream, /facts, /agreements, /memfs, /palace, /people | ... | plugin-memory-kibitzer | OmO Native memory command family (init, recompile, repo remote, sleeptime, reflect, dream, facts, agreements, memfs, palace, people) |
| /search, /history, /export | ... | plugin-session-tools | Search sessions + memory, transcript overview, export md/json |
| /task-kill, /dag | ... | plugin-tasks | Cancel a task, DAG overview of todos/durable/background tasks |
| /feedback | [note] | plugin-bug-report | Redacted feedback report bundle |
| /side-panel-diff (alias /diff), /files | [limit] | core-tools | Git diff summary, workspace file listing |
| /after, /btw | <prompt> / show / clear | core-agent-loop | After-turn prompt queue and by-the-way context note |
| /remote, /beta | | core-config | Remote device status, release channel |

Aliases: `?` → help; `deslop` → remove-ai-slops; `automaton` → moore; `continue` → resume; `reasoning` → efforts; `exit`, `q` → quit.

## 8. Appendix B — Tool inventory (48 specs, 43 enabled by default)

- **Core:** read, write, edit, bash, grep, glob, ls, create_goal, update_goal, get_goal.
- **Plugins (default on):** moore_status, moore_drive; memory_add, memory_search, memory_list; task, call_omo_agent, background_output, background_cancel; skill, skill_mcp; todo_write, task_create, task_get, task_list, task_update; session_list, session_read, session_search, session_info; lsp_status, lsp_diagnostics, lsp_rename, lsp_find_references, lsp_symbols; ast_grep_search, ast_grep_replace; web_fetch, web_search; monitor_start, monitor_status, monitor_stop; comment_check.
- **Plugins (off by default):** computer; team_create, team_send, team_status; openclaw_send.
- Every plugin tool has a matching JSON-schema spec (unit test `every_plugin_tool_has_a_spec`).

## 9. Appendix C — Moore transition table

| From | Event | To | Output `lambda(q)` |
| --- | --- | --- | --- |
| any | prompt / model_request / thinking | thinking | reasoning |
| thinking | tool_request | calling_tool | tool_call |
| calling_tool | tool_result | awaiting_tool | tool_result |
| awaiting_tool | model_request | thinking | reasoning |
| thinking/reviewing | turn_completed | idle | ready |
| any | review | reviewing | review |
| thinking | goal_complete | complete | done |
| complete | prompt | thinking | reasoning |
| any | error | error | error |
| any | freeze | frozen | held |
| frozen | resume | idle | ready |
| frozen | any other event | frozen | held (event suppressed) |

## 10. Appendix D — Evidence ledger

| Artifact | Path / command | Result |
| --- | --- | --- |
| Umbrella repo | https://github.com/Agentic-Resources/oh-my-opencode | private |
| Mirrors | Agentic-Resources/{oh-my-openagent,oh-my-openagent-pi,omo-desktop,opencode} | private, default branches dev/main/main/dev |
| Mirrors as submodules | `.gitmodules` + gitlinks at root | 4 submodules |
| Selftest | `omo-code --selftest` | 33 passed, 0 failed |
| Unit tests | `cargo test -p omo-core -p omo-agent` | 24 + 6 passed |
| Model catalog | `omo-code --list-models` | 1 model (DeepSeek: V4.1 Flash 1214 {TEE}) |
| Installed app | `%LOCALAPPDATA%\Programs\oh-my-opencode` + shortcuts | installed & launched |
| Discussion | GitHub Discussion in Agentic-Resources/oh-my-opencode | this document |

## 11. Open questions / next steps

1. Should `/moore fork` + `/moore export|import` + the optional :4129 bridge be the next `dev-feat-moore-bridge` branch? (recommended)
2. OpenCode Rune native crates (`features/omo`, `plugins/omo`, cli-rs `crates/omo`) — requires an MSVC + Rune toolchain; branch `dev-feat-omo-native` in `Agentic-Resources/opencode`.
3. Streaming responses + true async background subagents.
4. Permission profiles (JSONL allow/deny) and sandboxing for unattended runs.
5. Whether to keep `oh-my-opencode` as the umbrella name and offer the Rust workspace to the upstream authors (ownership intent in README).
