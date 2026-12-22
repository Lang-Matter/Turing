# OpenCode-Native Subagents — Implementation Plan (Oh My OpenCode Rust app)

Date: 2026-12-21. Scope: `crates/omo-core`, `crates/omo-agent`, new test file `crates/omo-agent/tests/native_subagents_tests.rs`.
Out of scope: `crates/omo-desktop/src/main.rs`, `crates/omo-desktop/src/turn.rs`, git/GitHub writes.
Read in full for this plan: `docs/plans/opencode-subagent-spec.md`, `docs/plans/native-subagent-audit.md`,
`crates/omo-core/src/{config,session,tools,agents,plugins,model,memory,util}.rs`,
`crates/omo-agent/src/{app,app_tools,provider}.rs`, `crates/omo-agent/tests/autonomy_tests.rs`,
`crates/omo-cli/src/main.rs`, `crates/omo-desktop/src/{main,turn}.rs` (read-only for API compatibility).

## Decision summary

- **R1 depth**: primary env var `OMO_SUBAGENT_DEPTH`, alias `OPENCODE_SUBAGENT_DEPTH`; unset/empty/`unlimited`/`0` = **unlimited** (default); positive `N` = max nesting depth. Parser `omo_core::config::parse_subagent_depth`; guard in `App::plan_task_child`; error mirrors OpenCode's shape with our knob name.
- **R2 engine**: every `task`/`call_omo_agent` child is an owned **child `App`** over a persisted child `Session` (`parent_id`, `depth`, `active_agent`, `reasoning="auto"`) and runs the exact main entrypoint `App::run_with_loop` → `run_turn_cancellable` → private `run_turn_internal` with no visibility change and no engine fork.
- **R3 options**: keep tool name `task` (plus `call_omo_agent`), add OpenCode-style `agent`/`description`/`model`/`sessionID` schema fields as aliases; follow-up by `sessionID` with parent-ownership check; model override validated against the single-model lock; `primary` agents refused; sync background fallback kept.
- **R4**: all main-workflow changes and OpenCode mismatches are listed in the next section.

## DEVIATIONS / REQUIRED WORKFLOW CHANGES TO SURFACE

### A. Changes to existing main-session workflow (required, must be accepted)

1. **Tool dispatch signatures gain `cancel`**: `App::execute_tool` (`app.rs:2228`) and `App::execute_stateful_tool` (`app_tools.rs:159`) gain `cancel: Option<&std::sync::atomic::AtomicBool>`; `run_turn_internal` (`app.rs:2095`) passes its `cancel` at `app.rs:2194`, `execute_tool` passes it at `app.rs:2248`, `run_direct_subagent` (`app_tools.rs:752`) passes its existing `cancel` at `app_tools.rs:767`. No external callers exist (verified by grep).
2. **New `App.depth: usize`** (root `0` in `App::open`, `app.rs:153`) and **`Config.subagent_depth: SubagentDepthLimit`** loaded in `Config::load` (`config.rs:245`).
3. **Session schema**: `Session` (`session.rs:87`) gains `#[serde(default)] parent_id: Option<String>` and `#[serde(default)] depth: usize`; `Session::new` (`session.rs:108`) uses new `util::unique_id("ses")` instead of `short_id("ses", now_unix() & 0xffff)` (current code collides when two sessions are created in one second — fatal for subagents). Old session JSON still loads via serde defaults.
4. **Child sessions hidden from default pickers without changing `SessionSummary`**: desktop constructs an exhaustive `SessionSummary { ... }` literal at `omo-desktop/src/main.rs:681` (file untouchable), so do **not** add fields to `SessionSummary` (`session.rs:227`). Instead add `SessionStore::latest_root_for_cwd(cwd, exclude_id)` (loads candidates, skips `parent_id.is_some()`) and use it in `App::open` (`SessionPick::Latest`) and `/resume` default; `/resume <id>` rejects a child with `Cannot resume subagent session {id} as a main session.` `/sessions` still lists children; `session_list` tool unchanged.
5. **`task` arm execution switches from `run_subagent` to child engine**: consequences: full plugin-filtered toolset incl. `task` (was 5/9-tool allow-list), full `App::system_prompt` (was ad-hoc string), `complete_streaming` (was blocking `complete`), `effective_reasoning` auto (was static agent level/`"high"`), auto-compaction + stateful tools + cancel + session save, 24-step limit per turn (was 12). `AgentSpec.read_only` no longer restricts tools (prompt-only), `can_delegate` stays unenforced, `load_skills` is appended to the new child's initial prompt instead of the system prompt (each ≤6000 chars; follow-ups do not repeat it).
6. **`App::system_prompt`** (`app.rs:690`) adds an `Available subagents (task agent field):` block: non-primary agents+categories sorted by id (`- id: description`, fallback `This subagent should only be called when explicitly requested.`). `subagent_roles_line` (`app.rs:2055`) also filters out `AgentMode::Primary`. Main-session prompts gain these lines.
7. **`SubagentRun`** (`app.rs:43`) gains `session_id: String`, `parent_id: String`, `description: String`, `depth: usize`; `plugin-subagents` tool ownership/plugin count unchanged; desktop/CLI compile unchanged (no `SubagentRun` literals outside `app_tools.rs:391`).
8. **Tool result text**: completed `task` returns `Subagent {agent_id} finished (sessionID: {session_id}).\n\n{text}` (keeps `direct_subagent_runs` `contains("FOUND")` and gives the model an id for follow-up); child `create_goal`/`goal` loops now behave like a main prompt (`run_with_loop`).
9. **`App::open` rejects subagent child sessions** (`SessionPick::Id`): any session with `parent_id.is_some()` returns `Err("Cannot resume subagent session {id} as a main session.")` (consistent with `/resume`); CLI `--resume <child-id>` and the desktop session switch surface that error. The desktop sidebar still lists child sessions because `SessionSummary` is unchanged.
10. **Perf caching in `app.rs`**: `find_computer_engine()` caches a positive hit in `OnceLock` (negative results are re-probed); `rustc_version_cached()` (`OnceLock`, only when `rustc --version` exits 0) replaces the per-snapshot `rustc --version` probe in `doctor_report()` (fixed the live ~140 ms snapshot lag); `App::open` canonicalizes `session.active_agent` to its resolved id (legacy `main` → `sisyphus`).
11. **Follow-up semantics**: a follow-up without `agent`/`subagent_type`/`category` keeps the child's existing `active_agent` (it does not reset to the tool default); a non-empty `description` on follow-up also updates the child's persisted title.
12. **Sync background result text** carries the child id: `Background task {id} completed synchronously in this single-process runner. sessionID: {session_id}\n\n{text}`.

### B. OpenCode behaviours not matched (decided deviations)

- **Depth default/zero/config**: OpenCode defaults `experimental.subagent_depth=2`, `0` refuses all, and has no env var; ours defaults **unlimited**, `0` = unlimited (per R1), env-only (no JSONC `experimental.subagent_depth`), error text `Subagent depth limit reached ({limit}). Increase "OMO_SUBAGENT_DEPTH" to allow nested subagents.` (OpenCode names `"experimental.subagent_depth"`).
- **Primary mapping**: OpenCode built-ins primary=`build`,`plan`. Ours: `primary` = `sisyphus`, `prometheus`, `atlas`; `all` = `hephaestus`, `athena`, and every `kind=="category"`; `subagent` = all other named agents. Refusal text matches OpenCode: `Agent {id} cannot run as a subagent`. **Top-level `/agent` selection is unchanged** (OpenCode hides `subagent`-mode agents; hiding would break `autonomy_tests::autonomous_effort_selection`'s `/agent explore`).
- **Unknown agent**: OpenCode fails `Unknown agent: {id}`; we keep today's permissive generic fallback (pinned by `direct_subagent_runs` with `"not-a-real-role"`).
- **Schema requirements**: OpenCode requires `agent`,`description`,`prompt` and names the tool `subagent`; ours keeps `task` (legacy `subagent_type`/`category` accepted, `required:["prompt"]`) because existing prompts/tests call `task`/`call_omo_agent` and `/subagent` builds `subagent_type` args.
- **Synchronous, not background**: `task` blocks and returns completed text; `run_in_background` still runs inline and records a completed `BackgroundTask` as today. No `status:"running"` immediate return, no `<background-result kind="subagent">` synthetic parent message, no join-running-child semantics, no `wait` tool guidance.
- **Model**: one locked model (`model.rs:41`); `model` override is validated by `model::resolve_model` (aliases of the locked model accepted; any other model or `provider/model#variant` rejected with the lock error). No `agent.model`/persistent-variant strip; `ChatRequest::new` always uses `only_model()`.
- **Reasoning**: child `reasoning="auto"` so `effective_reasoning`/`auto_reasoning` selects per child agent+prompt; parent pinned `/thinking` and parent `session.meta` (`force_reasoning`, `btw`, autocompact settings, provider) are not inherited on new children.
- **Prompt framing**: new child user prompt = `"You are a subagent spawned by another session.\n" + prompt` (+ loaded skills); follow-ups use raw prompt. Child system prompt is `App::system_prompt` (not a separate subagent system prompt).
- **No permissions subsystem** (OpenCode `permission.assert("subagent", agent.id)` skipped), no hidden agents, no Code Mode `agent()`/`llm()`/`structured_output`, no `subagent_join`/flags, no desktop child-session timeline changes. Nested runs are **not** appended to the root `App.subagents` Vec (only direct children); nested progress is folded into the direct child's `AgentEvent::Subagent` preview (prevents desktop `live_subagents` leak at `turn.rs` finish_run and cross-level `run_id` collisions). Child cancel sets `SubagentRun.status="cancelled"` but the tool error string is still `Error: subagent '{id}' failed: Stopped by user.`.
- **SubagentRun.steps on step-limit exit**: the fallback counts tool calls (no `Done` event is emitted on the 24-step-limit path), so parallel tool calls in one response can report more than 24; normal exits use `Done.steps` (model requests).
- **Primary refusal names the raw input**: `Agent {target} cannot run as a subagent` (matches OpenCode naming `input.agent`), so an alias such as `plan` is reported as `plan`, not `prometheus`.

## R1 — depth limit: env names, parser, semantics, error

In `crates/omo-core/src/config.rs`:

```rust
pub const SUBAGENT_DEPTH_ENV: &str = "OMO_SUBAGENT_DEPTH";
pub const SUBAGENT_DEPTH_ENV_ALIAS: &str = "OPENCODE_SUBAGENT_DEPTH";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubagentDepthLimit { Unlimited, Max(usize) }
pub fn parse_subagent_depth(raw: Option<&str>) -> SubagentDepthLimit;
pub fn subagent_depth_from_env() -> SubagentDepthLimit;
```

Justification for the names: `OMO_*` matches the app's existing env vars (`OMO_HOME`, `OMO_CODE_HOME`, `OMO_PLUGINS_DIR` in `config.rs:36-43`); the `OPENCODE_SUBAGENT_DEPTH` alias lets OpenCode-ecosystem scripts configure it even though upstream OpenCode has no dedicated depth env var (it only offers `experimental.subagent_depth` via config/JSONC, per spec section (b)).

`Config` (`config.rs:99`) gains `pub subagent_depth: SubagentDepthLimit`, set in `Config::load` (`config.rs:245`) from `subagent_depth_from_env()`. Precedence: trimmed non-empty `OMO_SUBAGENT_DEPTH` wins; if unset/empty, use `OPENCODE_SUBAGENT_DEPTH`; if both unset/empty → unlimited. Parsing table (trim first):

| raw | result |
| --- | --- |
| `None`, `""`, `"unlimited"`, `"infinity"`, `"inf"`, `"none"` (ASCII case-insensitive) | `Unlimited` |
| `"0"` | `Unlimited` |
| positive integer `N` (`usize::from_str`) | `Max(N)` |
| negative, non-numeric, overflow | `Unlimited` + `crate::logging::warn("config", ...)` from `subagent_depth_from_env` (pure parser returns `Unlimited`) |

Depth definition and guard: root `App.depth=0`; each child `App.depth = parent.depth + 1`. `Max(N)` allows spawning iff `self.depth < N` (so `N=1` allows root→child only; `N=2` allows grandchild, matching OpenCode's limit meaning). Check runs in `plan_task_child` before agent/model/session work and before any `SubagentRun`/event/session creation, for both new spawns and follow-ups:

```rust
if let SubagentDepthLimit::Max(limit) = self.config.subagent_depth {
    if self.depth >= limit {
        return Err(format!("Subagent depth limit reached ({limit}). Increase \"OMO_SUBAGENT_DEPTH\" to allow nested subagents."));
    }
}
```

Unit tests (in `config.rs #[cfg(test)] mod tests`, `config.rs:606`): `parse_subagent_depth` covers `None`, `""`, `"  "`, `"unlimited"`, `"UNLIMITED"`, `"inf"`, `"none"`, `"0"`, `"1"`, `"3"`, `"-1"`, `"abc"`, `"999999999999999999999999"`.

## R2 — child session + child App reusing `run_with_loop`/`run_turn_internal`

- **Session** (`session.rs`): add the two serde-default fields plus `pub fn new_child(parent: &Session, cwd: &Path, agent_id: &str, title: &str) -> Self` (calls `Session::new(cwd)`, which already assigns the unique `ses_...` id, then sets `parent_id = Some(parent.id.clone())`, `depth = parent.depth + 1`, `active_agent = agent_id.to_string()`, `reasoning = "auto"`, `title = title.to_string()`; leaves `messages/goal/meta/todo/redo_stack` empty/default and `model_id` locked). `util::unique_id(prefix: &str) -> String` uses a `static AtomicU64` sequence + `now_millis()`.
- **Child App**: in `app.rs` next to `App::open` add `pub(crate) fn child_app(&self, child_session: Session) -> App`. Field mapping: `config: self.config.clone()`, `plugins: self.plugins.clone()` (add `#[derive(Clone)]` to `PluginRegistry`, `plugins.rs:113`), `agents: self.agents.clone()`, `store: SessionStore::new(self.config.paths.sessions_dir.clone())`, `memory: MemoryStore::load(&self.config.paths.memory_dir)`, `todos: child_session.todo.clone()` (before move), `durable_tasks: load_durable_tasks(&self.cwd)`, `team/monitors/background/trigger_state: Default/new`, `credential/credential_error/theme/cwd: clone`, `last_usage: Usage::default()`, `logs: Vec::new()`, `subagents: Vec::new()`, `depth: self.depth + 1`, `session: child_session`. Never call `App::open` for children (it picks/resumes sessions and validates `sisyphus`).
- **Execution**: `run_turn_internal` stays private; child calls public `child.run_with_loop(&child_prompt, provider, &mut child_sink, cancel)` (`app.rs:464`), which is exactly the CLI (`omo-cli/src/main.rs:139`) / desktop (`turn.rs:112`) prompt path and reaches `run_turn_cancellable` → `run_turn_internal` unmodified. Fresh child goal is inactive → one turn; if the child calls `create_goal` mid-turn, the same 25-continuation goal loop applies. This gives identical `system_prompt`, `tool_definitions_json(&self.plugins)`, `complete_streaming`, `effective_reasoning`, `maybe_auto_compact`, 24-step limit, cancel checks, `execute_tool` stateful+FS dispatch, and `save()`.
- **Cancellation threading**: signatures in A.1; `run_turn_internal` passes `cancel` into `execute_tool`; `execute_tool` into `execute_stateful_tool`; task arm passes it to `child.run_with_loop` and to `provider.complete_streaming` inside the child.
- **Recursion safety**: child owns its own `App` built from `&self` before any `&mut self` closure captures `self.subagents`; no re-entrant `&mut self` call on the parent (`execute_stateful_tool(&mut self)` → `self.child_app(&self)` → owned `child.run_with_loop`). Depth is data (`App.depth`), enforced before recursion; synchronous nesting adds one call-stack chain per level (unlimited default is bounded in practice by model turns; numeric cap is the stack guard). `child.subagents` is isolated; root `self.subagents` records direct child only.
- **`SubagentRun` mapping**: push before run with existing fields plus `session_id = child.session.id`, `parent_id = self.session.id`, `description` (same as child title), `depth = self.depth + 1`; `kind = agent.kind or "agent"`, `read_only`, `model = only_model().display_name`. On `Ok(text)` set `status="completed"`, `steps` (captured `Done{steps}` else tool-call count), `duration_ms`, `result = truncate_chars(&text, 12_000)`; on `Err(e)` set `status="cancelled"` if `e=="Stopped by user."` else `"error"`, `duration_ms`, `result="Error: {e}"`; return `Some(Err(format!("subagent '{agent_id}' failed: {e}")))` as today.
- **Event forwarding (`child_sink`)** — never forward child `Status/AssistantDelta/Assistant/ToolCall/ToolResult/Done/Error` verbatim (desktop treats them as active-session events, `turn.rs:199-264`):

| child event | parent `on_event` emission |
| --- | --- |
| `Status(s)` | `Subagent { id: run_id, agent: agent_id, status: "running", steps, preview: s }` (shows child effort/agent line) |
| `ToolCall { name, arguments }` | increment `steps`, update `self.subagents[run_idx].steps`, emit `Subagent` running preview `"{name}: {arguments}"` |
| `ToolResult { name, content }` | `Subagent` running preview `"{name} → {content}"` (truncated 240) |
| `Compacted { removed, .. }` | `Subagent` running preview `"compacted {removed} message(s)"` |
| `Subagent { id: nid, agent: nagent, status, steps: nsteps, preview }` | re-emit under the **direct** `run_id`/`agent_id` with preview `"[{nagent}/{nid}] {status} ({nsteps}): {preview}"` |
| `AssistantDelta`, `Assistant`, `Stopped`, `Error`, `Done` | ignored; `Done.steps` captured for run completion; result/status from `run_with_loop` return |

- **Existing tests that must keep passing**: `autonomy_tests.rs::autonomy_runtime_sequence` (all four sections: effort incl. `/agent explore`, compaction, goal loop, `direct_subagent_runs` incl. unknown-role fallback + Subagent events + `run.model` contains DeepSeek), `app.rs::turn_tests::cancel_retry_and_transactional_tool_stop`, `omo-core` tests in `tools.rs`, `plugins.rs`, `session.rs`, `agents.rs`, `config.rs`, `model.rs`, provider tests; `ScriptedProvider` uses default `complete_streaming` → `complete` (`provider.rs:47-54`), so root/child scripts still work. CLI/desktop event matches (`omo-cli/src/main.rs:71`, `turn.rs:252`) compile unchanged.

## R3 — OpenCode options mapped onto `task` / `call_omo_agent`

Schema in `crates/omo-core/src/tools.rs` (`task` at `:65`, `call_omo_agent` at `:72`), `required: ["prompt"]`: add `agent`, `description`, `model`, `sessionID`; keep `prompt`, `category`, `subagent_type`, `load_skills`, `run_in_background`; `call_omo_agent` adds `description`, `model`, `sessionID` and keeps default target `explore`. Helper `fn non_empty_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str>` treats missing/empty/whitespace as `None` (OpenCode `subagent.ts:224-233` empty-string normalization).

| arg | handling |
| --- | --- |
| `agent` / `subagent_type` / `category` | resolve first non-empty of `agent` → `subagent_type` → `category`; else `call_omo_agent`→`"explore"`, `task`→`"unspecified-low"`; `agents::find_agent` (`agents.rs:151`) resolves id/name/aliases (`@` stripped). Unknown → current generic fallback, `agent_id = raw target`. |
| `description` | child `Session.title` + `SubagentRun.description`; if empty → `util::truncate_chars(first_prompt_line, 60)` (caller guarantees non-empty title before `Session::new_child`). |
| `prompt` | required, non-empty; new child runs `"You are a subagent spawned by another session.\n{prompt}"`; follow-up runs raw prompt. |
| `model` | if Some: `model::resolve_model(raw)`; `Ok(_)` proceeds (locked model), `Err(e)` returns `Some(Err(e))` → `Error: Only one model is available post-install: ...`. |
| `sessionID` (or `session_id`) | follow-up: `self.store.load(id)`; Err → `Subagent session not found: {id}`; `loaded.parent_id != Some(self.session.id)` → `Session {id} is not a child of the current session`. If resolved agent differs from `loaded.active_agent`, set `active_agent = agent_id` and `reasoning = "auto"`; model stays locked; keep history/title/todos/meta; reuse session id. |
| `load_skills` | for new child only, `tools_exec::tool_skill(&self.cwd, s)` appended to initial prompt (≤6000 chars each). |
| `run_in_background` | sync: after success insert `BackgroundTask {status:"completed", result: Some(text)}` and return `Background task {id} completed synchronously in this build (single-process runner). sessionID: {session_id}\n\n{text}`; otherwise return `Subagent {agent_id} finished (sessionID: {session_id}).\n\n{text}`. |

Agent modes in `crates/omo-core/src/agents.rs`: `#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)] pub enum AgentMode { Primary, Subagent, All }` with `as_str`; `AgentSpec.mode: AgentMode`; `BuiltinAgent.mode`; `BUILTINS` (`agents.rs:82`) rows set: **Primary** = `sisyphus`, `prometheus`, `atlas`; **All** = `hephaestus`, `athena`, every `kind=="category"`; **Subagent** = `sisyphus-junior`, `metis`, `momus`, `oracle`, `explore`, `librarian`, `multimodal-looker`, `plan-consultant`, `plan-reviewer`, `omo-native-code-reviewer`, `omo-native-gate-reviewer`, `omo-native-qa-executor`. Child refusal: `if a.mode == AgentMode::Primary { return Err(format!("Agent {} cannot run as a subagent", a.id)); }` before any session/provider work. `find_agent`, `/agent`, `/agents`, `delegatable_agents` behavior otherwise unchanged.

Error messages (returned via `Some(Err(..))` → tool string `"Error: ..."`): depth (R1), `Agent {id} cannot run as a subagent`, `Subagent session not found: {id}`, `Session {id} is not a child of the current session`, model lock error above, missing prompt `{name}: missing 'prompt'`, child failure `subagent '{id}' failed: {e}`. `run_direct_subagent` keeps early cancel check + `Subagents are disabled: enable the plugin with /plugin enable plugin-subagents` gate + mapping `Error:` result to `Err`/`None` to unavailable.

## Ordered implementation steps (each step owns the listed files)

1. **R1 depth config** — `crates/omo-core/src/config.rs`: add `SubagentDepthLimit`, env consts, `parse_subagent_depth`, `subagent_depth_from_env`, `Config.subagent_depth` set in `Config::load`; parser unit tests. (Compile-coupled with 5/6 only through the field read; field is additive.)
2. **Session lineage + ids** — `crates/omo-core/src/util.rs` (`pub fn unique_id(prefix: &str) -> String`), `crates/omo-core/src/session.rs` (`parent_id`, `depth`, `Session::new_child`, `Session::new` uses `unique_id`, `SessionStore::latest_root_for_cwd(&self, cwd: &str, exclude_id: Option<&str>) -> Option<Session>`); tests for unique ids, child linkage/serde defaults, latest-root skip.
3. **Agent modes** — `crates/omo-core/src/agents.rs`: `AgentMode`, fields, `BUILTINS` mapping, unit test for mode table.
4. **Tool schemas** — `crates/omo-core/src/tools.rs`: extend `task`/`call_omo_agent` properties/description; unit test for `task` schema keys and `required == ["prompt"]`.
5. **Child App + engine plumbing** — `crates/omo-core/src/plugins.rs` (`#[derive(Clone)] PluginRegistry` + clone-toggle test); `crates/omo-agent/src/app.rs` (`App.depth`; `App::open` init + `SessionPick::Latest` via `latest_root_for_cwd`; `child_app`; `SubagentRun` fields; `system_prompt` available-subagents block; `subagent_roles_line` primary filter; `/resume` child rejection; `execute_tool` signature/call; `run_turn_internal` passes `cancel` at `:2194`). Steps 5–6 must land together for compilation.
6. **Task arm + follow-up** — `crates/omo-agent/src/app_tools.rs`: `execute_stateful_tool` gains `cancel` and passes through; add `pub(crate) fn plan_task_child(&self, args: &Value, tool_name: &str) -> Result<TaskChildPlan, String>` (struct `{ session: Session, prompt: String, agent_id: String, description: String, is_follow_up: bool }`; implements depth check, target precedence, primary refusal, model validation, follow-up load/ownership/agent-switch, new `Session::new_child`; prefix + `load_skills` on new child only); rewrite `"task" | "call_omo_agent"` arm to record `SubagentRun`, build `child_app`, run `child.run_with_loop` with `child_sink`, update run/events/result, then reload `self.durable_tasks = load_durable_tasks(&self.cwd)`; delete `SubagentOutcome` + `run_subagent` (`app_tools.rs:72-137`) and clean unused imports; `run_direct_subagent` passes `cancel` at `:767`.
7. **Integration tests** — create `crates/omo-agent/tests/native_subagents_tests.rs` (below).

## Test list

Unit (in owning modules): `config::tests::parse_subagent_depth_handles_unlimited_and_numeric_values`; `session::tests::session_ids_are_unique_within_process`, `session::tests::new_child_links_parent_depth_agent_and_defaults`, `session::tests::latest_root_for_cwd_skips_child_sessions`; `agents::tests::agent_modes_match_policy` (primary = sisyphus/prometheus/atlas; all = hephaestus/athena/categories; explore = subagent); `tools::tests::task_schema_accepts_opencode_aliases` (properties `agent`,`description`,`prompt`,`model`,`sessionID`,`category`,`subagent_type`,`load_skills`,`run_in_background`; required `["prompt"]`); `plugins::tests::clone_preserves_runtime_plugin_toggles`.

New integration file `crates/omo-agent/tests/native_subagents_tests.rs`: `static ENV_LOCK: Mutex<()>` serializes all tests that mutate `OMO_SUBAGENT_DEPTH`/`OPENCODE_SUBAGENT_DEPTH` (like `autonomy_tests.rs`'s single-test pattern); `fresh_root(name)` sets isolated `OMO_HOME`, `OMO_CODE_HOME`, `OMO_PLUGINS_DIR`; `RecordingProvider` implements `ChatProvider` with scripted `Mutex<VecDeque<Result<ChatResponse,String>>>` responses shared by `complete_streaming` (records `stream_calls`, `stream_requests`) and `complete` (records `complete_calls`, used for compaction), optional `cancel_on_stream: Option<Arc<AtomicBool>>`; response builders `stop(text)` / `tool_call(id,name,args_json)`. Tests:

1. `nesting_three_levels_with_env_unset_runs_full_workflow`: remove both depth env vars; write `AGENTS.md` marker; `app.run_direct_subagent("explore", "debug the root cause and deadlock", &prov, &mut sink, None)` with scripted depth-first responses: d1 `task`→d2, d2 `task`→d3, d3 `todo_write` then `stop("DEPTH3-OK")`, d2 `stop("DEPTH2-DONE")`, d1 `stop("DEPTH1-DONE")` (6 stream calls). Assert result contains `DEPTH1-DONE` and `sessionID`; root `app.subagents.len()==1` with `depth==1`, `parent_id==root.session.id`; `store.list()` has 3 child sessions with chain `root.id←d1←d2←d3` and `depth` 1/2/3, distinct ids; d3 persisted `todo[0].content=="deep todo"`; **parity** on every stream request: tool names == `omo_core::tools::tool_definitions_json(&app.plugins)` names (includes `task`, `bash`, `write`, `todo_write`), system message contains `Active agent: explore`, `Operating rules:`, `Enabled OmO plugins:`, `Moore automaton:`, `PARITY-AGENTS-MD`, first user message starts with `"You are a subagent spawned by another session.\n"`, `reasoning=="medium"` (auto-selected for explore+hard prompt; old static code gave `"low"`), and `stream_calls > 0` with `complete_calls == 0`; events include `AgentEvent::Subagent` running/completed for `explore` with no child `ToolCall`/`AssistantDelta` leaking to root.
2. `depth_env_zero_and_unlimited_allow_three_levels`: same 3-level chain with `OMO_SUBAGENT_DEPTH` = `"0"` and `"unlimited"` (reopen fresh App each) succeeds; also `OPENCODE_SUBAGENT_DEPTH` alias honored when primary unset/empty.
3. `numeric_depth_cap_refuses_with_opencode_shaped_error`: `OMO_SUBAGENT_DEPTH=2`; d1→d2 spawns, d2's `task` call for d3 gets tool result containing exact `Error: Subagent depth limit reached (2). Increase "OMO_SUBAGENT_DEPTH" to allow nested subagents.`; no third child session, d2's next request sees that error, stream calls == 4, final result completes; `OPENCODE_SUBAGENT_DEPTH=1` with primary unset allows root→d1 but d1's `task` is refused with `(1)`.
4. `follow_up_session_id_reuses_child_history_and_checks_ownership`: start child via `execute_stateful_tool("task", {"agent":"explore","description":"first child","prompt":"FIRST-PROMPT"}, ...)`; assert child title `first child`, first user message prefixed, result includes `sessionID`; follow up with `sessionID` + `prompt:"FOLLOW-UP-PROMPT"` (raw, no prefix) and `agent:"oracle"`; provider's second request contains prior user/assistant messages after system, system contains `Active agent: oracle`; persisted child `active_agent=="oracle"`, `reasoning=="auto"`, second `SubagentRun` has same `session_id`/`parent_id` and `agent=="oracle"`; unknown id → `Subagent session not found: ses_missing`; `app.save()` then `sessionID=app.session.id` → `Session {id} is not a child of the current session`; empty `sessionID:""` creates a new child.
5. `primary_refusal_model_lock_and_normalization`: `run_direct_subagent("sisyphus"/"prometheus"/"atlas", ...)` fails with `Agent {id} cannot run as a subagent` and 0 provider calls; `hephaestus` allowed; `model:"openai/gpt-6.3-astra"` fails with `Only one model is available post-install`; `model:<only_model.id>` and empty `model:""` succeed with request model `only_model().id`; empty `description` → child title == `truncate_chars(first_line, 60)`.
6. `child_uses_main_turn_step_limit`: 24 scripted `ls` tool-call responses; `run_direct_subagent("explore", "loop", ...)` returns text containing `Reached the 24-step tool limit for one turn. Send another prompt to continue.` with `stream_calls == 24` and `SubagentRun.steps == 24`.
7. `child_post_turn_auto_compaction_and_cancel`: save a child `Session::new_child(&app.session, &root, "explore", "preloaded")` with 4 messages and meta `autocompact_max_messages="4"`, `autocompact_keep="2"`; follow-up task with responses `[stop("FINAL"), stop("SUMMARY-PARITY")]`; assert loaded child messages[0] contains `[Compacted` and `SUMMARY-PARITY`, meta `compaction_count=="1"`, `stream_calls==1`, `complete_calls==1`; separately `RecordingProvider` sets cancel during `complete_streaming` and returns `Err("Stopped by user.")`; `run_direct_subagent` returns error containing `Stopped by user.`, `app.subagents.last().status=="cancelled"`, events contain `Subagent` status `cancelled`.

## Verification commands

```powershell
cargo test -p omo-core
cargo test -p omo-agent --lib
cargo test -p omo-agent --test autonomy_tests
cargo test -p omo-agent --test native_subagents_tests
cargo test -p omo-agent
cargo check -p omo-cli
cargo check -p omo-desktop   # compile-only: docs forbid edits to desktop files
```

Also `cargo test -p omo-agent --test native_subagents_tests -- --nocapture` while debugging; all commands run from repo root. No git/GitHub writes.

## Risks and mitigations

- **Unlimited stack recursion**: synchronous nesting grows the Rust call stack per level. The guard is O(1) and pre-recursion; numeric env cap exists for stack protection; provider/tool latency dominates practical depth. Document in `/doctor` note if desired (not required).
- **Session id collisions**: fixed by `util::unique_id`; without it concurrent children in the same second overwrite each other's JSON.
- **Desktop `live_subagents` leak / run-id collision**: avoided by folding nested `Subagent` events into the direct run id and never emitting nested ids; root `subagents` only direct children.
- **Shared `.omo/tasks.json`**: child `task_create`/`task_update` writes whole file from its snapshot; reload parent `durable_tasks` after child run (Step 6) to avoid stale-parent clobber.
- **Read-only agents now get write tools**: prompt-level only; if hard enforcement is later needed, gate tools per agent inside `execute_tool` without changing the engine (must keep `task` for nesting).
- **Parent context isolation**: fresh child inherits no parent messages/meta/goal/todos; parent pinned reasoning/btw/compaction settings not inherited; `load_skills` moved to prompt.
- **Env tests race**: serialize with `ENV_LOCK` and restore/remove both env vars after each scenario; `Config::load` captures env at open time.
- **Compile coupling**: `execute_tool`/`execute_stateful_tool` signature change must land with their call sites (Steps 5–6 together); `SessionSummary` untouched to keep desktop's literal at `main.rs:681` compiling.
- **Follow-up while running**: synchronous engine means a child is never running at follow-up time; joining running children is out of scope (deviation).
