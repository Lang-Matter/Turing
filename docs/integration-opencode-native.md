# Native integration into OpenCode (Desktop Rune + TUI)

## What the OpenCode fork already gives us

The `opencode/` mirror is the latest `anomalyco/opencode` `dev` branch:

- **OpenCode Desktop (Rune)** — `packages/desktop` is a Rust workspace (edition 2024) built on `anomalyco/rune` with:
  - `features/*` — 47 decoupled Rust feature crates (e.g. `composer-input` owns slash commands, `panels` owns side panels, `settings`, `subagents`, `review`, `automations`, `mcp`, `dictation`, `terminal-surface`, `workspace-tools`, `history` with `/undo`/`/redo`, `files`, `find`, `inbox`, `notifications`, ...).
  - `crates/opencode-plugin-spec` + `plugins/<id>/plugin.toml` + `init.js` — **Psychoscript** JS plugins embedded into the binary at build time (contract `contract.json`, hot reload, `pages`, `ui.*` primitives, `network` and `embeds` capabilities). This is the exact mechanism the Moore Automata `packages/desktop-panel` plugin uses to add its side-panel tab and Attach dropdown.
  - `apps/desktop` host shell (titlebar, tabs, side panel).
- **OpenCode TUI (Rust)** — `packages/cli-rs` is a standalone Rust workspace (`opencode-native` binary, edition 2024) with crates `tui`, `ui`, `store`, `plugin`, `plugin-abi`, `service`, `api`, `drive`, `parity`; script plugins use `plugin.toml` + `init.js` in a confined JS VM; TS TUI plugins run on a Bun host.

## Integration points used by this port

`omo-core` was written with no UI dependencies so it can be embedded in either OpenCode workspace unchanged:

| OmO capability | OpenCode Desktop host | OpenCode TUI host |
| --- | --- | --- |
| Agent loop + tools + single-model provider | new sibling crate `packages/desktop/features/omo` (`opencode-feature-omo`) depending on `omo-core` / `omo-agent` (path dependency into the submodule) | new crate `packages/cli-rs/crates/omo` (`opencode-omo`) |
| Slash commands | extend `features/composer-input` command palette; dispatch `/goal`, `/refactor`, `/ulw-execute`, `/stop-continuation`, `/remove-ai-slops`, `/handoff`, `/hyperplan`, `/thinking`, `/efforts`, `/model`, `/agent`, `/computer`, `/memory`, `/remember`, `/moore`, `/skills`, `/tasks`, `/bug` through `omo_core::slash` | same registry wired into the TUI prompt editor |
| Side panels | register sections in `features/panels` (`Agents`, `Plugins`, `Workflows`, `Moore Automaton`, `Memory`) and/or ship a Psychoscript plugin (`plugins/omo/plugin.toml` + `init.js`) for the `omo` tab | TUI side panel / status widgets |
| Settings | `features/settings` page backed by `~/.omo/code/settings.json` and plugin toggles | same settings store |
| Moore Automaton | native Moore tab (state/output/transitions + freeze/resume/snapshot/rewind/replay) | TUI status segment + `/moore` |
| Memory / goal / sessions | `omo-feature-omo` reading `~/.omo/code/...` | `opencode-omo` |

## Why not a sidecar

Oh My OpenAgent Desktop is an Electron app that ships a separate `omo-server.exe` (109 MB) and connects to a loopback server; that is the slow, decoupled architecture this port moves away from. `omo-core` runs the Moore automaton, plugin registry, config, sessions, goal, memory and slash commands **in-process** in Rust. The only external boundary is the OpenAI-compatible HTTPS call to OpenRouter.

## What is staged in this repo vs. the next fork commits

- `crates/omo-core`, `crates/omo-agent`, `crates/omo-cli`, `crates/omo-desktop` — complete, built and tested here (see selftest evidence in the Discussion).
- `opencode/` mirror — checked out at the top level with `upstream` remote so the next step is a branch in that fork (e.g. `dev-feat-omo-native`) adding `packages/desktop/features/omo`, the composer-input command entries, `plugins/omo`, and `packages/cli-rs/crates/omo`.
- The host machine lacks the MSVC + Rune toolchain required by the full OpenCode Desktop build (noted in Moore Automata's README as well: "a Rust 1.99.1 + MSVC toolchain, which is not installed on this machine"); this repo builds with `stable-x86_64-pc-windows-gnu` 1.100.1 + WinLibs binutils and Rune's crates need MSVC for the desktop shell. The bundle step is therefore left as the documented next fork commit rather than an unverified claim.

## Psychoscript plugin contract (for the `omo` tab)

OpenCode Desktop embeds `packages/desktop/plugins/<id>/` when it contains `plugin.toml`. A contract-1.x plugin declares `id`, `contract`, `capabilities = ["network", "embeds"]`, `pages`, and JS entrypoints. The Moore Automata `packages/desktop-panel` is a working reference (contract 1.22) that adds a side-panel tab, an Attach dropdown, an embedded cockpit view and a titlebar theme toggle. The OmO plugin follows the same shape:

```toml
id = "omo"
name = "Oh My OpenCode"
contract = "1.22"
capabilities = ["network", "embeds"]
```

The plugin's tab renders the OmO session panel (model lock badge, goal, tasks, Moore state, slash-command shortcuts) and calls the local `omo-code --eval` / `/status` surface for read-only status while the native `opencode-feature-omo` crate owns the heavy lifting.

## Shipped in the opencode fork (dev)

Branch `dev-feat-omo-native` (merged to `dev`, commit `844b4c76a2`) and follow-up `dev-feat-omo-commands` (merged to `dev`, commit `d4f7bea83f`) add `packages/desktop/plugins/omo/`:

- `plugin.toml` — contract 1.22, capability `process`, entry `init.js`.
- `init.js` — **39 slash commands**: `/omo`, `/omo-status`, `/omo-doctor`, `/omo-model`, `/omo-plugins`, `/omo-moore`, `/omo-moore-snapshot|freeze|resume|rewind|replay`, `/omo-goal`, `/omo-handoff`, `/omo-skills`, `/omo-tasks`, `/omo-memory`, `/omo-facts`, `/omo-agreements`, `/omo-reflect`, `/omo-init`, `/omo-sleeptime`, `/omo-memfs`, `/omo-palace`, `/omo-search`, `/omo-history`, `/omo-export`, `/omo-feedback`, `/omo-diff`, `/omo-files`, `/omo-dag`, `/omo-task-kill`, `/omo-remote`, `/omo-beta`, `/omo-stop-continuation`, `/omo-refactor`, `/omo-ulw-execute`, `/omo-hyperplan`, `/omo-remove-ai-slops`, `/omo-init-deep`.
- An **"Oh My OpenCode" side panel** (order 5) showing the locked-model pill, ready/running state, Status/Doctor/Plugins/Moore buttons, workflow prompt buttons that insert prompts into the session composer, and a monospace output log.
- A **composer pill** `OmO | DeepSeek V4.1 Flash 1214 {TEE} | model locked` above every session composer.

Verification on this machine: `node --check init.js` OK; OpenCode's own `scripts/guardrails/plugin-props.mjs` reports **1260 ui calls, 1114 props tables checked, 0 unknown props, 0 errors**; a CommonJS stub harness executed the setup and reported **commands=39, panels=1, pills=1**, with the `Layout.TogglePanel`, `Process.RunAsync` (`omo-code`), and `Composer.SetText` paths exercised.
