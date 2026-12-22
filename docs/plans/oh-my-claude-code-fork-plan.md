# Oh My Claude Code — private fork & thin Claude-model router layer

> **STATUS: PREPARED — NOT EXECUTED (awaiting user approval)**
>
> Research date: 2026-12-21 (UTC). All GitHub access in this pass was **read-only**
> (`repo.view`, `repo.readFile`, `repo.readDir`, `repo.list`, `commit.list`, `branch.list`,
> `release.list`, `api.rest GET` via the github skill SDK). No repository was created, forked,
> pushed to, edited, or deleted; no git branch/commit/submodule was changed. The only file
> written is this plan. Verification read-back at the end of this document.

---

## 1. Upstream facts — `Yeachan-Heo/oh-my-claudecode`

Verified read-only on 2026-12-21 via `github/scripts/sdk.ts` (`client.repo.view`,
`client.api.rest GET /repos/Yeachan-Heo/oh-my-claudecode`, `client.commit.list`,
`client.branch.list`, `client.repo.readFile`).

| Fact | Value |
| --- | --- |
| Repository | `Yeachan-Heo/oh-my-claudecode` (public, not archived, not a GitHub fork, `allow_forking: true`) |
| Description | `Teams-first Multi-agent orchestration for Claude Code` |
| Homepage | `https://oh-my-claudecode.dev` |
| Stars | **41,411** (`stargazers_count` 41,411; forks 3,684; watchers/subscribers 112; open issues 116) |
| Size | **202,923 KB** (~198 MiB) — REST `size`; 10 languages reported |
| Default branch | **`main`** (tip `60ad965a9d84c089cc3bf8b3b9c195b9d69ec31e` at read time). Active integration branch `dev` (tip `26173be49912c4c2fe7d7a45d0ce38166bd99b43`). Branch list is **>500 branches** (mostly short-lived `auth/*` / `authorize/*` / `backmerge/*`), so do **not** `git push --mirror` all of them. |
| Latest commit | **2026-12-21T11:44:04Z** — `60ad965` "Merge pull request #5825 from Yeachan-Heo/dev — Release v5.28.0: merge dev into main" (pushedAt `2026-12-21T11:44:08Z`) |
| Latest tag / release | tag `v5.28.0` → `60ad965`; latest published GitHub Release at read time `v5.27.0` (published 2026-12-21T07:46:41Z) |
| Package version | `package.json` `name: oh-my-claude-sisyphus`, `version: 5.28.0`; `.claude-plugin/plugin.json` + `marketplace.json` `version: 5.28.0` |
| Created | 2026-01-09T03:36:29Z |
| License | **MIT** (`LICENSE`: "MIT License, Copyright (c) 2025 Yeachan Heo"; `package.json` `"license": "MIT"`). Nuance: GitHub's license API reports `other` / `NOASSERTION` because `LICENSE` appends third-party notices for bundled code — `elkjs 0.11.1` (**EPL-2.0**) in the `bridge/tool-worker.cjs` `render_mermaid` worker, `beautiful-mermaid 1.1.3` (MIT), `entities 7.0.1` (BSD-2-Clause). `NOTICE` credits `aider` (Apache-2.0) and `hermes-agent` (MIT) for adapted ideas/guides. Keep `LICENSE` + `NOTICE` intact in any mirror/derivative. |
| Languages | TypeScript 27,466,084 B (primary), JavaScript 19,017,050 B, Python 1,028,332 B, Shell 200,337 B, Lean 61,011 B, Mermaid 30,695 B, TLA 30,612 B, C 11,744 B, Java 2,717 B, Go Template 1,912 B |
| Topics | `agentic-coding`, `ai-agents`, `automation`, `claude`, `claude-code`, `multi-agent-systems`, `oh-my-opencode`, `opencode`, `parallel-execution`, `vibe-coding` |
| Merge settings | merge commit / squash / rebase allowed; auto-merge off; delete-branch-on-merge off |

### Distribution mechanism (two public surfaces, from `docs/REFERENCE.md` + README)

1. **Claude Code plugin marketplace** (in-session):
   - `/plugin marketplace add https://github.com/Yeachan-Heo/oh-my-claudecode`
   - `/plugin install oh-my-claudecode`
   - Manifests: `.claude-plugin/plugin.json` (skills list, license, homepage), `.claude-plugin/marketplace.json` (marketplace name `omc`, plugin `oh-my-claudecode`, `source: "./"`), `.mcp.json` (MCP server `t` → `node ${CLAUDE_PLUGIN_ROOT}/bridge/mcp-server.cjs`).
   - Update: `/plugin marketplace update omc` then `/omc-setup`.
2. **npm CLI / runtime**: `npm i -g oh-my-claude-sisyphus@latest` then `omc setup` (or `/omc-setup` inside Claude Code).
   - npm package is `oh-my-claude-sisyphus` (repo/plugin/commands are branded `oh-my-claudecode`); bins: `oh-my-claudecode`, `omc` → `bin/oh-my-claudecode.js`, and `omc-cli` → `bridge/cli.cjs`.
   - `publishConfig.access: "public"`, `engines.node: 20.x || 22.x || 23.x || 24.x || 25.x || 26.x`. Local Node is v26.12.1.
   - `prepack`/`postinstall` run build scripts (`tsc`, esbuild bridges, `postinstall-contained-fs.mjs`).
3. **GitHub tags / releases** `v5.x` (source + release notes).
4. **Local plugin dir**: `claude --plugin-dir <path>` / `omc --plugin-dir <path>` (with `--plugin-dir-mode` for setup).

Requirements: Claude Code CLI, Claude Max/Pro subscription **or** Anthropic API key, Node 20/22–26 (Windows provider spawns: Node 22–26), `jq` (for `/omc-setup`), `git` (run inside a repo or `.omc-workspace` marker; otherwise `SessionStart` skips state setup). `omc team`, rate-limit detection and tmux workers need `tmux` (on Windows: `psmux` via `winget install psmux`, or WSL tmux).
Local machine snapshot (read-only): `claude.exe` at `%USERPROFILE%\.local\bin\claude.exe`, version **2.1.346 (Claude Code)**; `npm` present; `node` v26.12.1.

### Architecture summary — what runs inside Claude Code

From README, `docs/ARCHITECTURE.md`, `docs/REFERENCE.md`, `docs/HOOKS.md`, `docs/PROVIDER-WORKERS.md`, `docs/JEV.md`, and directory reads:

- **Claude Code plugin bundle** (`.claude-plugin/plugin.json`, `.mcp.json`, `hooks/hooks.json`):
  - **Agents**: 19 markdown agents in `agents/` (explore, analyst, planner, architect, debugger, executor, verifier, tracer, security-reviewer, code-reviewer, test-engineer, designer, writer, qa-tester, scientist, git-master, document-specialist, code-simplifier, critic), invoked as `oh-my-claudecode:<agent>` via Claude Code's Task/Agent tool.
  - **Skills**: 100+ skill dirs in `skills/` (101 entries incl. `AGENTS.md`) injected by hooks/skill routing and `/…` commands.
  - **Slash commands**: 22 markdown files in `commands/` (`ask`, `autoresearch`, `compact`, `debug`, `deepinit`, `hud`, `omc-setup`, `omc-doctor`, `remember`, `self-improve`, `skill`, `verify`, `wiki`, …).
  - **Hooks**: `hooks/hooks.json` wires Node hook scripts (`${CLAUDE_PLUGIN_ROOT}/scripts/run.cjs` + `keyword-detector.mjs`, `skill-injector.mjs`, `session-start.mjs`, `setup-init.mjs`, `pre-tool-enforcer`, `post-tool-verifier`, `persistent-mode`, `code-simplifier`, …) on Claude Code lifecycle events (`UserPromptSubmit`, `SessionStart`, Pre/PostToolUse, etc.), plus `hooks/jev-compaction.mjs` module. Hooks do **keyword/skill detection, routing, state tracking, compaction**.
  - **MCP server**: `.mcp.json` server `t` → `bridge/mcp-server.cjs` (also `bridge/team-mcp.cjs`); `.omc/` per-repo state directory.
  - **Runtime/CLI bridges** (CJS bundles built from TS): `bridge/cli.cjs`, `bridge/runtime-cli.cjs`, `bridge/team-mcp.cjs`, `bridge/claude-md-coordinator.cjs`, `bridge/tool-worker.cjs`; `bin/oh-my-claudecode.js`.
  - **TypeScript source**: `src/` (cli, agents, commands, hooks, mcp, team, workflow, providers, config, installer, interop, openclaw, planning, tools, ultragoal, voice, …), plus `native/`, `dist/`, `templates/`, `scripts/`, `tests/`, `evals/`, `benchmarks/`.
- **Model routing inside OMC**: three tiers — LOW = `haiku`, MEDIUM = `sonnet`, HIGH = `opus` — assigned per agent (e.g. `explore`/`writer` → haiku; `executor`/`debugger`/`verifier` → sonnet; `architect`/`planner`/`critic`/`code-reviewer` → opus). Task delegation passes `model="haiku|sonnet|opus"`.
- **Jev (optional judgment service, `docs/JEV.md`)**: TypeSafe System One API called by OMC hooks for calibrated decisions at judgment points — skill triggering, **model-routing**, loop continuation, context pruning, task sizing, completion verdicts. **Zero egress by default**: disabled unless `TYPESAFE_API_KEY` (or a literal loopback `OMC_JEV_ENDPOINT`) **and** an explicit `OMC_JEV` / `OMC_JEV_PROFILE` opt-in exist; modes `shadow` (log, heuristic decides), `active` (Jev overrides heuristic, bounded by `OMC_JEV_TIMEOUT_MS`, default 2000 ms), `off`; degrades to heuristics on timeout/error.
- **Provider workers (`docs/PROVIDER-WORKERS.md`)**: OMC can already run Claude Code sessions and `omc team` workers against an **alternative Anthropic-API-speaking endpoint** configured in `providers.jsonc` (`baseUrl`, `accounts`/`apiKey`, `models.opus/sonnet/haiku`, `models.default`, `shimNames`, `claudeBinary`, `proxy.*`, `worker.*`, `launch.*`, `guard.*`, `advisor.*`, `rescue.*`). Tools: `provider-launch.cjs` (session launcher writing a settings copy with provider env + Bash guard hook; passes `ANTHROPIC_AUTH_TOKEN`/proxy address), `provider-worker.cjs` (worker shim), `provider-team.cjs`, `provider-proxy.mjs` (loopback `127.0.0.1` reverse proxy, one per state dir, auth-header stripping, 429/5xx retries, SSE streaming), `provider-accounts.cjs`. Env overrides `OMC_PROVIDER_PROFILE`, `OMC_PROVIDER_PROFILES_FILE`, etc. `OMC_ALLOW_LOOPBACK_PROXY_PORT` allows `http://127.0.0.1:<port>` as `ANTHROPIC_BASE_URL`.
- **Print/headless support**: `claude -p` / OMC print-mode flags exist (`launch.disableJevInPrintMode` turns `OMC_JEV=off` in print mode because compaction cannot run headless).

---

## 2. Prior art

### `witt3rd/oh-my-hermes` ("Oh My Hermes", OMH)

Verified read-only via `client.repo.view`, `client.api.rest GET`, `repo.readDir`, `repo.readFile README.md`, `commit.list`:

- Description: "Oh My Hermes (OMH) — Multi-agent orchestration skills for Hermes Agent. Inspired by oh-my-claudecode, rebuilt natively for Hermes primitives."
- Public, not a fork (`fork: false`, no parent), default branch `master`, **412 stars**, 38 forks, size 516 KB, MIT, created 2026-04-07, pushed 2026-09-27T18:09:01Z, latest commit `3b06e33` "wip" 2026-09-27T18:08:57Z.
- Contents: Python-oriented repo — `.omh/`, `plugins/`, `docs/`, `examples/`, `pyproject.toml`, `uv.lock`. Skills named `omh-deep-research`, `omh-ralplan`, `omh-ralplan-driver`, `omh-deep-interview`, `omh-ralph`, `omh-ralph-driver`, `omh-ralph-task`, `omh-triage`, `omh-triage-driver`, `omh-autopilot`; optional plugin `plugins/omh/` (hooks-based role injection, atomic state, evidence gathering; Python 3.10+ / pyyaml). Install: `hermes skills tap add witt3rd/oh-my-hermes` + `hermes skills install …` or copy skills into `~/.hermes/skills/omh/`. Requires Hermes Agent v0.7.0+. Has `docs/omc-comparison.md` ("Origins and design choices vs OMC").
- Takeaway: OHM is a **rewrite/port** of OMC's methodology for another harness (Hermes Agent), not a fork or mirror. It confirms the "rebuild for another harness" precedent the task mentions; our fork plan is different — it is a **private in-sync mirror** of the full OMC repo plus a thin router/driver layer.

### Existing `Agentic-Resources` mirrors (read back via `repo.list` + `repo.view`)

`client.repo.list({ owner: "Agentic-Resources", limit: 100 })` returned **8 repos** (`truncated: false`):
`moore-automata`, `moore-automata-evals`, `moore-automata-sm`, `oh-my-opencode` (umbrella, private, Rust, default `main`), `opencode` (private, `dev`), `omo-desktop` (private, `main`), `oh-my-openagent` (private, `dev`), `oh-my-openagent-pi` (private, `main`).
**None of the four mirrors is a GitHub fork** (`fork: false`, `parent: null`); all are private and track upstream branches matching upstream defaults. The umbrella `Agentic-Resources/oh-my-opencode` was created separately (private, non-fork).

Pattern recorded in `docs/upstream-mirrors.md` and `scripts/sync-upstreams.sh` and observed in `Agentic-Resources/oh-my-openagent/.github/workflows/sync-upstream.yml`:

- Local umbrella carries the mirrors as **top-level git submodules** (`.gitmodules`): `oh-my-openagent` (`dev`, upstream `code-yeongyu/oh-my-openagent`), `oh-my-openagent-pi` (`main`, upstream `code-yeongyu/senpi`), `omo-desktop` (`main`, distribution mirror, no git upstream), `opencode` (`dev`, upstream `anomalyco/opencode`).
- Every mirror clone has `origin = https://github.com/Agentic-Resources/<mirror>.git` and `upstream = https://github.com/<public-upstream>.git`.
- Each mirror has its own `.github/workflows/sync-upstream.yml` (cron `23 */6 * * *` + `workflow_dispatch`, `permissions: contents: write`) that adds `upstream`, `git fetch upstream <branch>`, `git rebase upstream/<branch>`, `git push --force-with-lease origin <branch>`. The sync workflow commit sits on top of upstream history and is replayed on each rebase.
- `scripts/sync-upstreams.sh` (workspace) loops the four dirs with a bash associative array `branches=([oh-my-openagent]=dev [oh-my-openagent-pi]=main [opencode]=dev [omo-desktop]=main)`: fetch/pull `origin`, fetch and `merge --ff-only`/`rebase` `upstream/<branch>` (else "manual reconcile needed"), then `git update-index --cacheinfo 160000,<sha>,<dir>` to update the umbrella gitlink.
- `docs/upstream-mirrors.md` records the reason for mirrors instead of GitHub forks: **GitHub forks of public repositories inherit public visibility**, so a private fork requires creating a private repository and pushing the branches.

---

## 3. Fork plan (approval-gated — DO NOT RUN until the user signs off)

Target: `Agentic-Resources/oh-my-claudecode` — private, non-fork in-sync mirror of `Yeachan-Heo/oh-my-claudecode`, branch **`main`** (matches upstream default), optional submodule `oh-my-claudecode/` in `oh-my-opencode-4`.

Identity at read time (read-only `auth.status` / `org.list`): GitHub login `langmatter`, token source `gh`, scopes `gist`, `read:org`, `repo`, `workflow`; orgs include `Agentic-Resources`. Every mutating GitHub CLI call must go through `%USERPROFILE%\.local\bin\gh-write.cmd` (rate-limit governor), and API writes should be issued once (never burst/retry). **Nothing below has been run.**

### Step 0 — Preflight (read-only)

```js
// github skill SDK, read-only
const { client } = await import("$LOCALAPPDATA/Programs/omo/resources/omo-runtime/shared/skills/github/scripts/sdk.ts");
await client.repo.view({ repo: "Agentic-Resources/oh-my-claudecode" })      // expect not_found today
await client.repo.view({ repo: "Yeachan-Heo/oh-my-claudecode" })            // record latest main SHA
await client.repo.list({ owner: "Agentic-Resources", limit: 100 })          // expect no oh-my-claudecode
```

### Step 1 — Create the private repo (API only; no clone/push)

**Recommended (mirror):** `repo.create`, because a GitHub fork of a public repo cannot be made private.

```js
await client.repo.create({
  owner: "Agentic-Resources",
  name: "oh-my-claudecode",
  visibility: "private",
  description: "Private in-sync mirror of Yeachan-Heo/oh-my-claudecode (Oh My Claude Code)",
});
```

Then read back with `client.repo.view({ repo: "Agentic-Resources/oh-my-claudecode" })` (expected `private: true`, `fork: false`, default branch set by first push). Optional `repo.edit` for merge settings to match the other mirrors (leave defaults unless the user wants otherwise); do not set topics unless asked (existing private mirrors carry none).

**Rejected alternative:** `client.repo.fork({ repo: "Yeachan-Heo/oh-my-claudecode", org: "Agentic-Resources" })`. GitHub forks of public repos remain public (`visibility` cannot be made private without special handling) and would not match the existing non-fork mirrors. Only reconsider if the user explicitly wants a GitHub fork instead of a mirror.

### Step 2 — Local clone and first push (git; never commit/push without approval)

```bash
# Private staging dir outside the umbrella (or wherever the user prefers)
mkdir -p "$TEMP/omc-mirror" && cd "$TEMP/omc-mirror"
git clone https://github.com/Yeachan-Heo/oh-my-claudecode.git oh-my-claudecode
cd oh-my-claudecode
git remote rename origin upstream
git remote add origin https://github.com/Agentic-Resources/oh-my-claudecode.git

# Push the tracked branch(es) only — NOT all >500 upstream auth/temp branches
git push -u origin main
git push origin --tags            # at minimum v5.28.0; full tag set is small
# Optional, only if the user wants the integration branch tracked too:
git push origin dev
```

Notes:
- First push to `main` sets the private repo's default branch to `main` (matches upstream).
- Do **not** use `git push --mirror` against the new private repo: upstream has >500 branches (mostly `auth/*`/`authorize/*`/`backmerge/*` temporary branches; `branch.list` returned 500 with `truncated: true`). Pushing them would bloat the private repo and clutter Actions.
- History is preserved in full (regular clone, no shallow filter) as in the other mirrors.

### Step 3 — Add the sync workflow commit on top of `main`

Create `.github/workflows/sync-upstream.yml` in the mirror clone, modelled on `Agentic-Resources/oh-my-openagent`, with upstream/branch swapped:

```yaml
name: sync-upstream
on:
  schedule:
    - cron: '23 */6 * * *'
  workflow_dispatch:
permissions:
  contents: write
jobs:
  sync:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - name: Sync from upstream Yeachan-Heo/oh-my-claudecode
        run: |
          git remote add upstream https://github.com/Yeachan-Heo/oh-my-claudecode.git || true
          git fetch upstream main
          git rebase upstream/main
          git push --force-with-lease origin main
```

```bash
git add .github/workflows/sync-upstream.yml
git commit -m "chore: add upstream sync workflow"
git push origin main
```

Risks / side effects to approve:
- **Upstream CI/workflows come along with the code.** Upstream `.github/workflows/` contains 9 workflows (`ci.yml` triggers on `push` to `main`/`dev` and `v*` tags; `auto-label.yml`, `pr-check.yml`, `cleanup.yml`, `stale.yml`, `generated-artifact-authorization.yml`, `release.yml` (`workflow_dispatch` only), `five-hour-guard-macos.yml`, `upgrade-test.yml`). In the private mirror, pushing `main` will trigger upstream `ci.yml` and consume org Actions minutes (some jobs may need secrets/network not available). Options: (a) accept the CI runs, or (b) after the first push, disable selected workflows in the mirror with `client.workflow.disable({ repo, workflow: "ci.yml" })` (or similar for each) — **user decision**.
- `git rebase upstream/main` rewrites the mirror-only sync commit each run and force-pushes with lease (`--force-with-lease`). That matches the existing mirrors; it requires the workflow's token to have `contents: write` and Actions enabled for the new repo.
- `sync-upstream.yml` does not exist upstream today (checked: 404), so no conflict on rename.

### Step 4 — Optional submodule in the umbrella (`oh-my-opencode-4`) — only after approval

```bash
cd "<path-to-workspace>/oh-my-opencode"
git submodule add -b main https://github.com/Agentic-Resources/oh-my-claudecode.git oh-my-claudecode
# resulting .gitmodules entry:
#   [submodule "oh-my-claudecode"]
#       path = oh-my-claudecode
#       url = https://github.com/Agentic-Resources/oh-my-claudecode.git
#       branch = main
```

Then update the umbrella (plan only; not applied):
- `scripts/sync-upstreams.sh`: add `[oh-my-claudecode]=main` to `branches=(...)` and `oh-my-claudecode` to the `for dir in ...` list.
- `docs/upstream-mirrors.md`: add a row `oh-my-claudecode/ | Agentic-Resources/oh-my-claudecode | Yeachan-Heo/oh-my-claudecode | main | …`.
- `README.md`: extend the mirror table with the `oh-my-claudecode/` row.
- Commit pointers later with the existing flow: `./scripts/sync-upstreams.sh` then `git add .gitmodules oh-my-claudecode … && git commit -m "chore: sync submodule pointers"`.
- Alternative if the user prefers not to add another submodule: a plain top-level clone dir or separate checkout; less consistent with the current umbrella pattern.

### Step 5 — Verification after approval

```js
await client.repo.view({ repo: "Agentic-Resources/oh-my-claudecode" })  // private:true, fork:false, defaultBranch:"main"
await client.repo.list({ owner: "Agentic-Resources", limit: 100 })      // now 9 repos including oh-my-claudecode
await client.commit.list({ repo: "Agentic-Resources/oh-my-claudecode", limit: 2 }) // top: sync workflow commit; parent: upstream 60ad965…
```

Plus `git -C oh-my-claudecode remote -v` showing `origin` (private) + `upstream` (public), and a dry `workflow_dispatch` of `sync-upstream` to confirm the rebase/push cycle works.

### Mirror sync script summary

Per-mirror GitHub Action handles periodic sync (`23 */6 * * *`) exactly like the other four. The umbrella's `scripts/sync-upstreams.sh` keeps submodule pointers current. No custom code changes to OMC are needed for the mirror itself; the private repo should stay a clean rebase of `upstream/main` plus the single sync-workflow commit (and nothing else).

---

## 4. Thin Claude-model layer design

### 4.1 Context and the "jev?" question

- The user's phrase "jev?" is **unconfirmed**; two real things match it, both from TypeSafe:
  1. **`typesafe/jev-router` on OpenRouter** ("TypeSafe: Jev Router"): *"Jev Router picks the best model and reasoning effort for each request, balancing quality, speed, and cost. It runs on Jev, TypeSafe's first System One model"*. OpenRouter reports pricing `-1` for prompt/completion (variable — billed at the routed model's rate), context 1,000,000, tool support `true`, and lists chat-completions/completions/messages/responses endpoints; **but** `/api/v1/models/typesafe/jev-router/endpoints` currently returns `"endpoints": []` and a direct `/models/typesafe/jev-router` GET returns 404 — i.e., **no live endpoint is listed at research time**, so test one real request before choosing it.
  2. **OMC's Jev judgment service** (`docs/JEV.md`): optional TypeSafe System One API used by OMC hooks for calibrated decisions (skill triggering, **model-routing**, loop continuation, context pruning, completion verdicts). Zero egress by default; enabled with `TYPESAFE_API_KEY` + explicit `OMC_JEV` / `OMC_JEV_PROFILE`; shadow/active/off; heuristic fallback. It is **not** a per-turn chat model and not a fixed-price "dummy" model.
- Other OpenRouter meta-routers with the same variable-price semantics: `openrouter/auto` (2M ctx, tools; flagships general router), `openrouter/auto-code` (coding-agent router), `openrouter/pareto-code` (coding shortlist), `openrouter/auto-beta`, `openrouter/free` ($0, 200K ctx, tools, random free models), `openrouter/fusion` (tools false).

So the plan treats "router/dummy model" as **user-selectable**: either a meta-router (Jev Router / `openrouter/auto-code`, variable cost, routes internally) or a cheap/fast fixed-price model used as the dispatcher.

### 4.2 Fast / cheap router-model candidates (user picks one)

**From OpenCode's catalog checked into this workspace** (`opencode/packages/ai/src/providers/catalog/` — `opencode.json`, `anthropic.json`, `openai.json`; prices are USD per 1M tokens, `cost.text.input/output.price`; all listed models support tools):

| Candidate id (catalog) | Protocol | Input $/M | Output $/M | Context |
| --- | --- | --- | --- | --- |
| `deepseek-v4.1-flash` | chat-completions | 0.12 | 0.48 | 1,000,000 |
| `qwen3.8-omni-flash` | chat-completions | 0.113 | 0.382 | 1,000,000 |
| `claude-haiku-5-5` | messages | 0.10 | 0.50 | 1,000,000 |
| `qwen3.8-flash` | messages | 0.15 | 0.47 | 1,000,000 |
| `gpt-5-nano` | responses | 0.05 | 0.40 | 400,000 |
| `gpt-6-luna` | responses | 0.10 | 0.50 | 1,050,000 |
| `gpt-5.4-nano` | responses | 0.20 | 1.25 | 400,000 |
| `gpt-5.1-codex-mini` | responses | 0.25 | 2.00 | 400,000 |
| `gemini-3.5-flash-lite` | interactions | 0.30 | 2.50 | 1,000,000 |
| `gemini-3-flash` | generate-content | 0.50 | 3.00 | 1,000,000 |
| `deepseek-v4.1-flash-free`, `glm-5.3-flash-free`, `ling-3.0-flash-free`, … (many `*-free`) | various | 0 | 0 | 190K–1M |

**From OpenRouter live catalog** (`GET https://openrouter.ai/api/v1/models`, fetched read-only; 482 models returned; `tools` = `supported_parameters` includes `tools`):

| OpenRouter model id | Input $/M | Output $/M | Context | Tools |
| --- | --- | --- | --- | --- |
| `qwen/qwen3.7-flash` | 0.030 | 0.130 | 1,000,000 | yes |
| `mistralai/mistral-5-nano` | 0.042 | 0.120 | 1,048,576 | yes |
| `z-ai/glm-5.3-flash` | 0.042 | 0.184 | 1,048,576 | yes |
| `openai/gpt-5-nano` | 0.050 | 0.400 | 400,000 | yes |
| `anthropic/claude-haiku-5.5` | 0.100 | 0.500 | 1,000,000 | yes |
| `openai/gpt-6-luna` | 0.100 | 0.500 | 1,050,000 | yes |
| `deepseek/deepseek-v4.1-flash` | 0.130 | 0.590 | 1,048,576 | yes |
| `google/gemini-3.5-flash-lite` | 0.300 | 2.500 | 1,048,576 | yes |
| `deepseek/deepseek-v4.1-flash-1214:tee` (**current locked model**) | 0.550 | 1.400 | 1,048,576 | yes |
| `deepseek/deepseek-v4.1-flash-1214` (non-TEE) | 0.034 | 0.600 | 1,048,576 | yes |
| `typesafe/jev-router` (meta-router) | variable (-1) | variable (-1) | 1,000,000 | yes |
| `openrouter/auto-code` (meta-router, coding agents) | variable (-1) | variable (-1) | 2,000,000 | yes |
| `openrouter/auto` (meta-router) | variable (-1) | variable (-1) | 2,000,000 | yes |
| `openrouter/pareto-code` (meta-router) | variable (-1) | variable (-1) | 2,000,000 | yes |
| `openrouter/free` (free-models router) | 0 | 0 | 200,000 | yes |

Selection guidance (for the user to decide): if the layer only classifies/dispatches (chooses skill/alias/tier or writes a one-line `claude -p` invocation), the cheapest reliable tool-capable model is enough (`openai/gpt-5-nano`, `qwen/qwen3.7-flash`, `mistralai/mistral-5-nano`, or `anthropic/claude-haiku-5.5` if a Claude model is required). Free models are zero-cost but rate-limited/less reliable — flag for non-critical routing only. If the user wants a self-routing model, `typesafe/jev-router` (verify live) or `openrouter/auto-code` route internally and bill at the routed model's rates (so they are not "cheap" in a strict sense).

### 4.3 What "the thin layer" is

Interpretation to confirm with the user: *when the user selects Claude/models, OmO does not add Claude as a second full agent stack; instead a thin layer exposes one fast "router/dummy" model that always dispatches into a Claude Code harness running OMC (Claude Code CLI + the private OMC plugin/fork), which does the real work with OMC's agents/skills/hooks/commands/MCP.*

### 4.4 Architecture options

**Option A — Local loopback proxy/shim translating a router-model turn into an OMC (Claude Code) invocation** (recommended for existing OmO chat UI):
- New loopback service (`127.0.0.1` only), e.g. `omo-claude-shim` (Rust binary in `crates/` or Bun/Node script), exposing:
  - `POST /v1/chat/completions` (OpenAI-compatible; matches `crates/omo-agent/src/provider.rs` `OpenRouterProvider` / `ChatProvider`), and optionally `POST /v1/messages` (Anthropic-compatible, for Claude Code / OMC's own provider profiles).
- Per request: (1) read the latest user turn + minimal session context; (2) optional router preflight: one cheap call to the chosen router model with a tiny JSON schema (`{skill?: string, tier: "haiku"|"sonnet"|"opus", claude_args?: string[], model_alias?: string}`) — timeout ~2 s, deterministic fallback if it fails; or skip the preflight entirely (A1: pure deterministic dispatch); (3) spawn headless Claude Code: `claude -p <prompt> --output-format stream-json --verbose --plugin-dir <oh-my-claudecode path or installed plugin> --model <mapped alias> [--settings <omc settings>] [--resume <claude session id>]` in the workspace cwd; (4) parse `stream-json` events and translate assistant deltas / tool_use / tool_result / final result into OpenAI SSE `chat.completion.chunk`s (and/or Anthropic SSE); stream back to OmO; (5) persist mapping `omo session id ↔ claude session id` for `--resume`.
- Alias mapping: expose one model id (e.g. `router/claude-harness` or `claude-harness`) whose `tier` map resolves OMC's `haiku`/`sonnet`/`opus` to a concrete Claude Code `--model` value or OMC provider profile (`providers.jsonc` `models.opus/sonnet/haiku`). Router model never runs the tools itself; Claude Code/OMC does.
- Pros: existing `omo-code`/desktop chat UI, sessions, tool rows work unchanged behind a provider config; session resumability; reuses full OMC. Cons: `stream-json` ↔ SSE adapter work; Windows process spawn/permissions/auth; headless `-p` limitations (OMC compaction disabled in print mode; `launch.disableJevInPrintMode` sets `OMC_JEV=off`).

**Option B — Env/CLI wrapper (`omo-claude` launcher)** (lowest effort proof of value):
- Thin script/binary that sets the selected model alias and OMC/Claude settings, then execs the real `claude` with the OMC plugin: e.g. `claude --plugin-dir <oh-my-claudecode checkout>` plus env/model flags (verify exact env vars against installed Claude Code 2.1.346 `claude --help` / settings — e.g. `ANTHROPIC_MODEL` and per-tier model vars, `ANTHROPIC_BASE_URL`, `CLAUDE_CONFIG_DIR`). If pointing Claude Code at a non-Anthropic Anthropic-compatible endpoint (e.g. OpenRouter's `/api/v1/messages`, or a local proxy), use OMC's existing `providers.jsonc` profile + `provider-launch.cjs` (`baseUrl`, `apiKey`/`accounts`, `models.*`, `shimNames`, `proxy.*`) rather than inventing new config keys. Optionally expose `omo-code --harness claude` that launches this as an external terminal session.
- Pros: minimal code; uses OMC's designed provider-worker mechanism (`provider-launch.cjs`, `provider-worker.cjs`, `provider-proxy.mjs`); reversible. Cons: separate terminal session, not embedded in the OmO desktop/CLI transcript; model mapping bounded by Claude Code/OMC env settings.

**Option C — Model alias mapping in `omo-core::model`** (user-facing contract for either transport):
- Today `AVAILABLE_MODELS` is exactly one entry (`DEEPSEEK_V41_FLASH_1214_TEE`) and `resolve_model` rejects everything else. Add a *harness mode* (e.g. `omo.jsonc` `"harness": "claude-code"` or a second `ModelSpec` marked as a harness descriptor) whose canonical id is the chosen router model (e.g. `openrouter/openai/gpt-5-nano` or `openrouter/typesafe/jev-router`) and whose `provider` is the local shim; every agent/category/fallback resolves to it; `resolve_model` accepts its aliases. Claude Code/OMC's internal tiers are mapped via an alias table (`haiku`/`sonnet`/`opus` → chosen model / tiers). Keep the existing strict single-model behavior when the harness mode is off.
- Pros: one clear UI/config surface ("Claude harness" model), consistent with the lock model and desktop badge. Cons: touches `crates/omo-core/src/model.rs` (and UI labels) — **code change, out of scope until approved**; the task explicitly forbids touching `crates/omo-desktop/src/main.rs` or `turn.rs` in this pass.

### 4.5 Data flow (Option A minimal)

```
omo-code / omo-desktop chat
   │  POST /v1/chat/completions  (model = router alias, e.g. "claude-harness")
   ▼
omo-claude-shim  (127.0.0.1 loopback)
   │ 1. optional router-model preflight (cheap: gpt-5-nano / jev-router / user pick)
   │    -> { skill?, tier, model_alias? }   (timeout, deterministic fallback)
   │ 2. spawn:  claude -p "<prompt>" --output-format stream-json --verbose
   │             --plugin-dir <oh-my-claudecode>  --model <alias/tier>
   ▼
Claude Code CLI (harness)  ── loads OMC plugin
   ├─ .claude-plugin plugin.json / marketplace / .mcp.json (MCP server t -> bridge/mcp-server.cjs)
   ├─ hooks/hooks.json -> scripts/run.cjs (keyword-detector, skill-injector, session-start, …)
   ├─ agents/ (19) · skills/ (100+) · commands/ (22)
   └─ model tier routing (haiku/sonnet/opus) via alias table / OMC providers.jsonc
   │  stream-json events (assistant deltas, tool_use, tool_result, result)
   ▼
omo-claude-shim -> OpenAI SSE chunks / final message -> omo-code / omo-desktop session
```

### 4.6 Minimal vs full port

| Scope | What it adds | Touches code? |
| --- | --- | --- |
| **M0 (this plan)** | Private OMC mirror + sync workflow + docs (no functional layer) | only docs/.gitmodules/scripts after approval |
| **M1 (minimal)** | Option B wrapper/launcher + OMC plugin install/verify on Windows; alias mapping via env/OMC `providers.jsonc`; documented smoke test (`claude -p …` with OMC plugin) | small wrapper script only |
| **M2 (medium)** | Option A loopback shim (`ChatProvider`-compatible) + router preflight call + alias map; OmO config to point at shim; session resume mapping | new shim crate/script + provider config |
| **Full port** | Rust-native `ClaudeHarnessProvider` implementing `ChatProvider` in `crates/omo-agent/src/provider.rs` (stream-json → streaming chunks), model harness mode in `omo-core::model`, desktop/CLI badge + mode switch, tests | yes — separate approved task; still leave `omo-desktop/src/main.rs` and `turn.rs` untouched unless explicitly approved |

### 4.7 Open questions for the user

1. **Meaning of "when the user uses Claude models":** (a) user picks Claude/Anthropic models in OmO and the thin layer routes/dispatches into OMC; (b) everything is pinned to the cheapest router/dummy model while OMC is only the harness; or (c) a configurable harness mode.
2. **Which router/dummy model id?** `typesafe/jev-router` (verify live — endpoints list empty today), `openrouter/auto-code`, `openai/gpt-5-nano`, `qwen/qwen3.7-flash`, `anthropic/claude-haiku-5.5`, `mistralai/mistral-5-nano`, `openrouter/free`, or keep the current locked DeepSeek TEE? Should routing failures fall back to a fixed-order list?
3. **Should OMC's internal tiers (`haiku`/`sonnet`/`opus`) all map to the one router model, to three cheap models, or to real Claude models?** Should Jev (`OMC_JEV`) be on/off (default off, zero egress)?
4. **Claude Code auth:** does the user have Claude Max/Pro (OAuth) or an Anthropic API key for the harness, or should OMC run on a third-party Anthropic-compatible endpoint (OpenRouter `/api/v1/messages`, OpenCode Zen, etc.) via `providers.jsonc`?
5. **Mirror shape:** confirm `Agentic-Resources/oh-my-claudecode` private **create+push mirror** (not a GitHub fork), branch `main` only (recommended) or also `dev`, tags `v5.x` pushed; submodule path `oh-my-claudecode/` in `oh-my-opencode-4`.
6. **Upstream CI in the mirror:** accept upstream `ci.yml` etc. running on push, or disable non-sync workflows after creation?
7. **License/attribution:** keep upstream `LICENSE` (MIT + appended EPL-2.0/MIT/BSD-2-Clause third-party notices) and `NOTICE` untouched in the private mirror? (Private use only; note EPL-2.0 obligation if the bundled `elkjs` code is ever redistributed.)
8. **Integration depth:** M1 wrapper first, or go straight to M2 loopback shim / full Rust port? Should the desktop/CLI keep the single-model lock UI and just add a "Claude harness" mode?
9. **Naming:** what should the model/alias be called (`claude-harness`, `router`, `jev`)? "jev?" is currently an unconfirmed name for both `typesafe/jev-router` and OMC's Jev service.
10. **Windows prerequisites:** `omc team` needs tmux (`psmux` via `winget install psmux`); `/omc-setup` needs `jq`. Install these, or scope the layer to single-session workflows only?

---

## 5. Explicit approval checklist

Nothing below has been executed. Each item needs the user's explicit approval before it is run.

- [ ] **A1 — Create repo:** approve `client.repo.create({ owner: "Agentic-Resources", name: "oh-my-claudecode", visibility: "private", description: "Private in-sync mirror of Yeachan-Heo/oh-my-claudecode (Oh My Claude Code)" })` (or `gh-write.cmd repo create` route). Confirm not a GitHub fork.
- [ ] **A2 — First push:** approve local mirror clone + `git push -u origin main` + `git push origin --tags` (+ optional `dev`).
- [ ] **A3 — Sync workflow:** approve adding and pushing `.github/workflows/sync-upstream.yml` on top of `main` (rebase + force-with-lease), and decide whether to disable upstream `ci.yml`/other workflows in the mirror.
- [ ] **A4 — Submodule:** approve `git submodule add -b main https://github.com/Agentic-Resources/oh-my-claudecode.git oh-my-claudecode` plus edits to `.gitmodules`, `scripts/sync-upstreams.sh`, `docs/upstream-mirrors.md`, `README.md`, and committing the pointer (push only if asked).
- [ ] **A5 — Thin layer:** approve the design option (A loopback shim / B env-CLI wrapper / C alias mapping / combination), the chosen router/dummy model id, and scope (M1 / M2 / full port); confirm any code edits to `crates/` are allowed as a separate task.
- [ ] **A6 — Local harness install/auth:** approve installing/pointing the OMC plugin (marketplace from the private mirror or `npm i -g oh-my-claude-sisyphus`), `omc setup` / `/omc-setup`, and setting Claude Code auth (existing login vs API key) and optional `psmux`/`jq`.

### First steps after approval (in order)

1. Re-run Step 0 read-only preflight (repo absent; upstream `main` SHA); create the private repo (`A1`) and read back `repo.view`.
2. Clone mirror, rename origin→upstream, push `main` + tags (`A2`), verify `defaultBranch: "main"`, `private: true`.
3. Add and push `sync-upstream.yml` (`A3`); read back `workflow.list`; smoke-test `workflow_dispatch`.
4. Add submodule `oh-my-claudecode/` and update `scripts/sync-upstreams.sh` + docs (`A4`); commit (no push unless asked).
5. With `A5` chosen: implement M1 wrapper first and run a smoke test (`claude -p` with the OMC plugin in a scratch repo); then M2 shim or full port in follow-up tasks.
6. Report results and any deviations back to the user.

---

## Verification performed (read-only, at plan-writing time)

- `client.repo.list({ owner: "Agentic-Resources", limit: 100 })` → `truncated: false`, **8 repos**: `moore-automata`, `moore-automata-evals`, `moore-automata-sm`, `oh-my-opencode`, `opencode`, `omo-desktop`, `oh-my-openagent`, `oh-my-openagent-pi`. **No `oh-my-claudecode`** → nothing was created.
- `client.repo.view({ repo: "Agentic-Resources/oh-my-claudecode" })` → `SurfaceError: GET /repos/Agentic-Resources/oh-my-claudecode 404: Not Found` (`kind: not_found`).
- `client.repo.view({ repo: "Yeachan-Heo/oh-my-claudecode" })` → stars 41,411, default `main`, `fork: false`, `private: false`; latest commit `60ad965` at 2026-12-21T11:44:04Z; `LICENSE` + `package.json` MIT; size 202,923 KB; 19 agents, 22 commands, 100+ skills, `hooks/hooks.json`, `.mcp.json`, `.claude-plugin/{plugin,marketplace}.json`.
- No git write commands were executed; no GitHub mutation/creating calls were made; the only workspace file written is `docs/plans/oh-my-claude-code-fork-plan.md`.
