# Installation and single-model policy

## What gets installed

| Path | Content |
| --- | --- |
| `%LOCALAPPDATA%\Programs\oh-my-opencode\omo-code.exe` | Terminal agent (release build) |
| `%LOCALAPPDATA%\Programs\oh-my-opencode\omo-desktop.exe` | Native egui desktop app (release build) |
| `%LOCALAPPDATA%\Programs\oh-my-opencode\plugins\` | 26 preincluded plugin manifests |
| `%LOCALAPPDATA%\Programs\oh-my-opencode\skills\` | 16 preincluded skills |
| `%USERPROFILE%\.local\bin\omo-code.exe` | CLI shim on PATH |
| `%USERPROFILE%\.omo\code\skills\` | Installed skills (also searched by the skill tool) |
| `%USERPROFILE%\.omo\code\settings.json` | App settings (model lock, cwd, credential source, timestamp) |
| Desktop + Start Menu `Oh My OpenCode.lnk` | Launch `omo-desktop.exe --cwd <workspace>` |

## Install

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-windows.ps1 -Workspace "<path-to-workspace>"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify-install.ps1
```

`install-windows.ps1` builds `--release -p omo-cli -p omo-desktop` (GNU toolchain + WinLibs binutils on PATH), copies artifacts, installs skills, writes settings, creates the shortcuts, runs `omo-code --list-models` and launches `omo-desktop.exe`.

## OpenRouter key

The existing key is read from, in order:

1. `OPENROUTER_API_KEY` / `OMO_OPENROUTER_API_KEY` environment variables;
2. `%USERPROFILE%\.omo\agent\auth.json` → `openrouter.key` (OmO Native's store — the key already configured on this machine);
3. `~/.config/opencode/auth.json` and `~/.local/share/opencode/auth.json` → `openrouter.key`;
4. any `openrouter` provider block in `omo.jsonc`.

The key value is never printed or persisted by the app. Diagnostics show `sk-or-v1…(73 chars) from <source>`. `settings.json` stores only the credential **source**.

## Providers and `/connect`

Three OpenAI-compatible providers can be connected (OpenCode's connect flow):

| Provider | id | Base URL | Env override |
| --- | --- | --- | --- |
| OpenCode Go | `opencode-go` | `https://opencode.ai/inference/openai/v1` | `OPENCODE_API_KEY` (`OMO_OPENCODE_API_KEY`) |
| OpenCode Zen | `opencode-zen` | `https://opencode.ai/inference/openai/v1` | `OPENCODE_API_KEY` (`OMO_OPENCODE_API_KEY`) |
| OpenRouter | `openrouter` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` (`OMO_OPENROUTER_API_KEY`) |

- `/connect` lists the providers with connected/not-connected status; `/connect "OpenCode Go"` (or `opencode-go`/`go`) selects one; `/connect opencode-go <api-key>` saves it. The interactive CLI prompts for provider and key; the desktop app opens the Connect dialog. `/disconnect <provider>` removes the entry.
- Keys are saved to `%USERPROFILE%\.omo\agent\auth.json` as `{"<provider-id>": {"type": "api", "key": "..."}}`, and resolved from the env override first, then `~/.omo/agent/auth.json`, `~/.config/opencode/auth.json`, `~/.local/share/opencode/auth.json`.
- The locked DeepSeek model keeps using OpenRouter unless a session selects another connected provider (`/connect` sets the session's provider for OpenCode Go/Zen).

## Single-model enforcement (DeepSeek: V4.1 Flash 1214 {TEE})

| Layer | Enforcement |
| --- | --- |
| Catalog | `AVAILABLE_MODELS` has length 1: `DeepSeek: V4.1 Flash 1214 {TEE}` (`openrouter/deepseek/deepseek-v4.1-flash-1214:tee`, API slug `deepseek/deepseek-v4.1-flash-1214:tee`) |
| Resolver | `resolve_model()` accepts only empty/default/auto/aliases of this model; everything else returns "Only one model is available post-install" |
| Config | `omo.jsonc` `model_profile` is validated; an unavailable profile is locked back to the one model with a config note |
| Agents | All 26 built-in roles (17 agents: Sisyphus, Hephaestus, Prometheus, Atlas, Sisyphus-Junior, Metis, Momus, Athena, oracle, explore, librarian, multimodal-looker, plan-consultant, plan-reviewer, 3 reviewers/QA; 9 categories: ultrabrain, artistry, architect, deep, quick, unspecified-low, unspecified-high, visual-engineering, writing) carry the same `model_id` and display name |
| Provider | Every OpenRouter request sets `model = deepseek/deepseek-v4.1-flash-1214:tee`; reasoning effort comes from `/thinking` |
| CLI/GUI | `--list-models`, `/models`, `/model`, desktop badge and inspector show one model and a LOCKED state |

## Subagent nesting

Nested subagents are capped by `OMO_SUBAGENT_DEPTH` (alias `OPENCODE_SUBAGENT_DEPTH`). Unset, empty, `unlimited` (`infinity`/`inf`/`none`), or `0` means unlimited (the default); a positive `N` allows spawning only while `depth < N`, and a refusal returns `Error: Subagent depth limit reached ({limit}). Increase "OMO_SUBAGENT_DEPTH" to allow nested subagents.` Invalid values log a warning and fall back to unlimited. Verify with `cargo test -p omo-agent --test native_subagents_tests`.

## Verify

```bash
omo-code --list-models
omo-code --doctor
omo-code --eval "/status" --eval "/plugins" --eval "/moore"
omo-code --selftest
```

Expected: exactly one model line; `PASS model lock`; `PASS openrouter key`; selftest "41 passed, 0 failed" (the count can grow).

## Launch

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/launch-desktop.ps1 -Workspace "<path-to-workspace>"
# or double-click the "Oh My OpenCode" desktop shortcut
```

The desktop app opens in OpenCode's **light** theme (page `#FAFAFA`, white `#FFFFFF` panels with `#D6D6D6` borders, `#F5F5F5` cards, `#161616`/`#5C5C5C`/`#6B6B6B` text, `#3B5CF6` accent) and mirrors OpenCode's design system: Inter + OpenMono fonts (400/530/670 regular/bold), OpenCode's exact 154-icon SVG catalog, a frameless 44pt titlebar with session tabs and window controls, flat sidebar with sessions + search, 48pt CRUMB chat header, 696pt centered transcript, 720pt docked composer, and a responsive right panel (Moore Automaton, Plugins, Inspector). Stop a turn with Esc or the Stop button; queue messages with Enter while running; navigate `/` suggestions and menus with the keyboard; expand tool rows for full output and Copy; `/theme dark` switches to OpenCode's dark palette. Below 1180pt the side panels auto-hide so the chat stays full width (reopen from the header toggle or menu).
