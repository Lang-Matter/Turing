# Native Subagent Audit — Oh My OpenCode Rust app

Audit date: 2026-12-21  
Scope: read-only review of the current Rust app's subagent path and main turn engine, to prepare an OpenCode-native subagent implementation.  
Baseline files inspected: `crates/omo-core/src/tools.rs` (258 lines), `crates/omo-core/src/plugins.rs` (343 lines), `crates/omo-agent/src/app_tools.rs` (782 lines), `crates/omo-agent/src/app.rs` (2347 lines), `crates/omo-agent/tests/autonomy_tests.rs` (199 lines), plus read-only reference from the vendored OpenCode source under `opencode/packages/core/src/`.

Terminology used below:
- **Root turn**: an interactive prompt typed into `omo-code` / the desktop composer, executed by `App::run_with_loop` → `run_turn_cancellable` → `run_turn_internal`.
- **Current subagent**: execution through the `task` / `call_omo_agent` tool arm in `execute_stateful_tool` or through `/subagent` → `App::run_direct_subagent`, both using the free function `run_subagent` in `app_tools.rs`.

---

## (a) Task tool definition, schema, description, and plugin/tool registry

### Tool specs (`crates/omo-core/src/tools.rs`)

- `ToolSpec` is `{ name: &'static str, description: &'static str, parameters: Value }` (`crates/omo-core/src/tools.rs:4-9`).
- `simple(...)` builds a JSON-Schema object with `type: "object"`, `properties`, and `required` (`crates/omo-core/src/tools.rs:11-21`).
- All built-in tools are returned by `tool_specs()` (`crates/omo-core/src/tools.rs:23-205`).
- The `task` tool definition (`crates/omo-core/src/tools.rs:65-71`):
  - Name: `task`.
  - Description: `"Delegate a self-contained task to a category worker or named subagent."` (`crates/omo-core/src/tools.rs:65`).
  - Parameters:
    - `prompt: string` — required (`crates/omo-core/src/tools.rs:66,71`).
    - `category: string` — description lists `architect | deep | quick | unspecified-low | unspecified-high | visual-engineering` (`crates/omo-core/src/tools.rs:67`).
    - `subagent_type: string` — description lists `explore | plan-consultant | omo-native-code-reviewer | ...` (`crates/omo-core/src/tools.rs:68`).
    - `load_skills: string[]` (`crates/omo-core/src/tools.rs:69`).
    - `run_in_background: boolean` (`crates/omo-core/src/tools.rs:70`).
  - There is **no** `description`, `sessionID`/`session_id`, `model`, `task_id`, or depth/nesting field in the schema (`crates/omo-core/src/tools.rs:65-71`).
- The compatibility tool `call_omo_agent` is defined immediately after (`crates/omo-core/src/tools.rs:72-76`): description `"Compatibility path to spawn the read-only explore agent."`, parameters `prompt` (required), `subagent_type`, `run_in_background`.
- Related background tools: `background_output` (`crates/omo-core/src/tools.rs:77-80`) and `background_cancel` (`crates/omo-core/src/tools.rs:81-84`).
- `enabled_tool_specs(registry)` filters `tool_specs()` by `registry.is_tool_enabled(t.name)` (`crates/omo-core/src/tools.rs:209-213`).
- `tool_definitions_json(registry)` converts enabled specs into OpenAI-style `{"type":"function","function":{name,description,parameters}}` entries (`crates/omo-core/src/tools.rs:216-232`).

### Plugin registry (`crates/omo-core/src/plugins.rs`)

- `plugin-subagents` is a pre-included, enabled-by-default orchestration plugin owning the tools `["task", "call_omo_agent", "background_output", "background_cancel"]` and commands `["/subagent", "/subagents"]` (`crates/omo-core/src/plugins.rs:86`).
- Tool ownership is resolved by `plugin_for_tool(tool)` which finds the first `PluginSpec` whose `tools` contains the name (`crates/omo-core/src/plugins.rs:266-271`).
- `is_tool_enabled(tool)` returns `self.is_enabled(&spec.id)` for owned tools and `true` for tools with no owning plugin (`crates/omo-core/src/plugins.rs:279-284`).
- `PluginRegistry::from_config` builds specs from `builtin_plugins()` plus optional `plugin.json` files from `config.paths.plugins_dir`, then fills `enabled` from config overrides or `default_enabled` (`crates/omo-core/src/plugins.rs:158-195`).
- `PluginRegistry` currently has no `Clone` derive (`crates/omo-core/src/plugins.rs:113-118`); its fields are all clonable except that no derive exists yet (relevant to the child-App seam in section (e)).
- `enabled_tools()` lists all tool names belonging to enabled plugins (`crates/omo-core/src/plugins.rs:224-238`).
- Registry tests that must remain green:
  - `builtin_registry_has_core_and_plugins` asserts 6 core specs, ≥22 plugins, `core-agent-loop` and `plugin-moore-automaton` enabled, `plugin-team-mode` disabled (`crates/omo-core/src/plugins.rs:320-331`).
  - `core_cannot_be_disabled_and_plugins_can` asserts `core-tools` can't be disabled and `plugin-web` toggles `web_fetch` visibility (`crates/omo-core/src/plugins.rs:333-343`).
  - `every_plugin_tool_has_a_spec` asserts every tool named by every built-in plugin has a spec in `tool_specs()` (`crates/omo-core/src/tools.rs:238-245`).
  - `registry_gates_tool_specs` asserts `computer` and `web_fetch` gating through `enabled_tool_specs` (`crates/omo-core/src/tools.rs:247-257`).

---

## (b) Current subagent implementation (`crates/omo-agent/src/app_tools.rs`, `crates/omo-agent/src/app.rs`)

### `SubagentOutcome` and `run_subagent` (`app_tools.rs`)

- `SubagentOutcome` is just `{ text: String, steps: usize }` (`crates/omo-agent/src/app_tools.rs:72-75`).
- `run_subagent` signature (`crates/omo-agent/src/app_tools.rs:77-85`):
  ```rust
  pub fn run_subagent(
      provider: &dyn ChatProvider,
      system: &str,
      prompt: &str,
      cwd: &Path,
      read_only: bool,
      reasoning: &str,
      on_step: &mut dyn FnMut(usize, &str, &str),
  ) -> Result<SubagentOutcome, String>
  ```
  It has **no** `cancel`, no `App`/`Session`, no `plugins` registry, no `parentID`, and no depth argument (`crates/omo-agent/src/app_tools.rs:77-85`).
- Tool allow-list is hardcoded (`crates/omo-agent/src/app_tools.rs:86-90`):
  - read-only: `["read", "grep", "glob", "ls", "skill"]`.
  - otherwise: `["read", "write", "edit", "bash", "grep", "glob", "ls", "web_fetch", "skill"]`.
- Tool definitions are built from unfiltered `tools::tool_specs()` and then filtered to the hardcoded allow-list (`crates/omo-agent/src/app_tools.rs:91-100`). Plugin enablement is not consulted; `task` is never in the allow-list, so a subagent cannot spawn another subagent.
- Message state is a local `Vec<ChatMessage>` containing only `system` + `user` (`crates/omo-agent/src/app_tools.rs:101-104`); it is discarded when the function returns.
- Loop limit is `let max_steps = 12usize;` (`crates/omo-agent/src/app_tools.rs:105`), then `for step in 1..=max_steps` (`crates/omo-agent/src/app_tools.rs:106`).
  - **Correction to task brief:** the code uses **12** steps, not 8 (`crates/omo-agent/src/app_tools.rs:105`).
- Each step builds `ChatRequest::new(messages.clone(), defs.clone(), reasoning)` and calls blocking `provider.complete(&req)` (`crates/omo-agent/src/app_tools.rs:107-108`). It does not use `complete_streaming`.
- Final answer path: if `resp.tool_calls.is_empty()`, trims content, falls back to `"(subagent returned no text)"`, emits `on_step(step, "final", ...)`, and returns `SubagentOutcome { text, steps }` (`crates/omo-agent/src/app_tools.rs:109-117`).
- Tool execution path: pushes assistant message with tool calls (`crates/omo-agent/src/app_tools.rs:118-121`), then for each tool call repairs arguments, calls `on_step`, and executes only `tools_exec::execute_fs_tool(cwd, &tc.name, &args)`; unknown tools produce `"Error: tool '{}' is not available to subagents"` (`crates/omo-agent/src/app_tools.rs:122-130`).
  - `tools_exec::execute_fs_tool` handles only `read`, `write`, `edit`, `bash`, `grep`, `glob`, `ls`, `web_fetch`, `skill`, `comment_check` (`crates/omo-agent/src/tools_exec.rs:621-641`). It does not dispatch stateful tools (`create_goal`, `memory_*`, `todo_write`, `task`, `session_*`, `lsp_*`, `team_*`, `monitor_*`, etc.).
- On exhausting 12 steps, emits `on_step(max_steps, "limit", ...)` and returns `"(subagent reached its step limit)"` with `steps: max_steps` (`crates/omo-agent/src/app_tools.rs:132-136`).

### `task` / `call_omo_agent` arm in `execute_stateful_tool` (`app_tools.rs`)

`App::execute_stateful_tool(&mut self, name, args, provider, on_event)` is defined at `crates/omo-agent/src/app_tools.rs:159-164` (it returns `Option<String>`; `None` means fall back to `execute_fs_tool`). Note it does **not** take a cancel flag.

The `"task" | "call_omo_agent"` arm spans `crates/omo-agent/src/app_tools.rs:337-486`:

1. **Prompt validation**: reads `prompt`; rejects empty prompt with `"{name}: missing 'prompt'"` (`crates/omo-agent/src/app_tools.rs:338-341`).
2. **Target resolution** (`crates/omo-agent/src/app_tools.rs:342-350`): `subagent_type` wins, then `category`, then `call_omo_agent` defaults to `"explore"`, else `"unspecified-low"`.
3. **Agent lookup**: `agents::find_agent(&self.agents, target).cloned()` (`crates/omo-agent/src/app_tools.rs:352`). `AgentSpec` has `id`, `name`, `kind`, `description`, `reasoning`, `model_id`, `model_display`, `read_only`, `can_delegate`, `prompt` (`crates/omo-core/src/agents.rs:5-17`). `find_agent` matches by id (`crates/omo-core/src/agents.rs:151` ff.).
4. **Ad-hoc system prompt** (`crates/omo-agent/src/app_tools.rs:353-375`):
   - Known agent: `"You are the {id} subagent ({kind}). Model: {display}. Workspace: {cwd}.\n{agent.prompt}\nWork only on the delegated task and return a concise, evidence-backed result."`.
   - Unknown target: generic `"You are a delegated subagent..."` prompt with `read_only` forced `false` (`crates/omo-agent/src/app_tools.rs:366-374`).
   - This does **not** call `App::system_prompt`; it omits operating rules, AGENTS.md, memory recall, enabled plugin list, skills list from plugin registry, todos, BTW note, and Moore state (`crates/omo-agent/src/app.rs:689-758`).
5. **Skill loading**: for each `load_skills` entry, calls `tools_exec::tool_skill` and appends up to 6000 chars to the system prompt (`crates/omo-agent/src/app_tools.rs:376-381`).
6. **Reasoning selection**: uses `agent.reasoning` if valid per `model::normalize_reasoning`, otherwise `"high"` (`crates/omo-agent/src/app_tools.rs:382-386`). It never calls `effective_reasoning` / `auto_reasoning`, so no prompt-difficulty or goal-aware escalation (`crates/omo-agent/src/app.rs:271-331`).
7. **`SubagentRun` recording**: computes `run_seq = self.subagents.len() + 1`, `run_id = "sub_{unix%100000}_{seq}"`, and pushes a `SubagentRun` with `status: "running"`, `steps: 0`, empty result, `model: model::only_model().display_name` (`crates/omo-agent/src/app_tools.rs:388-402`; struct definition `crates/omo-agent/src/app.rs:42-54`).
8. **Events/logging**: emits `AgentEvent::Subagent { id, agent, status: "running", steps: 0, preview: truncated prompt }` (`crates/omo-agent/src/app_tools.rs:403-409`) and logs start with reasoning/read_only (`crates/omo-agent/src/app_tools.rs:410-413`).
9. **Execution with step callback**: creates `step_cb` that updates `self.subagents[run_idx].steps` and emits `AgentEvent::Subagent { status: "running", steps, preview: "{label}: {preview}" }` (`crates/omo-agent/src/app_tools.rs:414-428`), then calls `run_subagent(provider, &system, &prompt, &self.cwd, read_only, &reasoning, &mut step_cb)` (`crates/omo-agent/src/app_tools.rs:429`).
10. **Result handling** (`crates/omo-agent/src/app_tools.rs:431-484`):
    - Success: updates `run.status = "completed"`, `steps`, `duration_ms`, `result` truncated to 12,000 chars, emits `AgentEvent::Subagent { status: "completed", ... }`, logs timing (`crates/omo-agent/src/app_tools.rs:433-448`).
    - `run_in_background`: inserts a `BackgroundTask` with `status: "completed"` and returns text prefixed with `"Background task {id} completed synchronously in this build (single-process runner)."` (`crates/omo-agent/src/app_tools.rs:449-462`). `BackgroundTask` is `{id, description, status, result}` (`crates/omo-agent/src/app.rs:70-75`).
    - Error: updates run to `status = "error"`, records `"Error: {e}"`, emits `AgentEvent::Subagent { status: "error" }`, returns `Some(Err(format!("subagent '{agent_id}' failed: {e}")))` which is stringified by `execute_stateful_tool` at `crates/omo-agent/src/app_tools.rs:749`.
- `background_output` reads `self.background` (`crates/omo-agent/src/app_tools.rs:487-501`); `background_cancel` marks status `"cancelled"` (`crates/omo-agent/src/app_tools.rs:502-512`).

### `App::run_direct_subagent` (`app_tools.rs`)

- Defined at `crates/omo-agent/src/app_tools.rs:752-772`.
- Checks `cancel` once at entry and returns `Err("Stopped by user.")` if already set (`crates/omo-agent/src/app_tools.rs:760-762`).
- Gates on plugin state: `if !self.plugins.is_tool_enabled("task")` returns `"Subagents are disabled: enable the plugin with /plugin enable plugin-subagents"` (`crates/omo-agent/src/app_tools.rs:763-765`).
- Builds `{"subagent_type": agent_arg, "prompt": prompt}` and calls `self.execute_stateful_tool("task", &args, provider, on_event)` (`crates/omo-agent/src/app_tools.rs:766-767`).
- Maps a returned string starting with `"Error:"` to `Err`, otherwise `Ok`; `None` becomes `"subagent role '{agent_arg}' is unavailable"` (`crates/omo-agent/src/app_tools.rs:767-771`).
- Callers:
  - CLI: `/subagent` outcome triggers `app.run_direct_subagent(&agent, &prompt, &provider, &mut callback, None)` (`crates/omo-cli/src/main.rs:152-159`).
  - Desktop worker: `WorkerJob::Subagent` calls `app.run_direct_subagent(..., Some(cancel.as_ref()))` (`crates/omo-desktop/src/turn.rs:117-119`).
  - Slash handler sets `out.direct_subagent = Some((a.id, prompt))` for `/subagent <agent> <prompt>` (`crates/omo-agent/src/app.rs:1118-1137`).

### App state (`app.rs`)

- `SubagentRun` fields (`crates/omo-agent/src/app.rs:42-54`): `id`, `agent`, `kind`, `read_only`, `prompt`, `status`, `steps`, `duration_ms`, `result`, `model`.
  - It has **no** `session_id`, `parent_id`, `description`, `depth`, `started_at`, or per-tool trace.
  - It derives only `Clone, Debug` (`crates/omo-agent/src/app.rs:42`), not `Serialize`/`Deserialize`.
- `App { ... pub cwd: PathBuf, pub subagents: Vec<SubagentRun> }` (`crates/omo-agent/src/app.rs:96-116`).
- `App::open` initializes `subagents: Vec::new()` (`crates/omo-agent/src/app.rs:196-216`), so subagent runs are in-memory only for the current process; they are never persisted with the session.
- `App::save()` persists `self.session` via `SessionStore::save` (`crates/omo-agent/src/app.rs:224-226`). `SessionStore::save` writes `<id>.json` + updates `_index.json` (`crates/omo-core/src/session.rs:290-303`).
- `Session` struct fields (`crates/omo-core/src/session.rs:87-105`) contain `id`, `title`, `cwd`, timestamps, `messages`, `automaton`, `goal`, `model_id`, `reasoning`, `active_agent`, `todo`, `meta`, `redo_stack` — there is **no** `parent_id`/`parentID` field.
- Grep across `crates/omo-core/src` and `crates/omo-agent/src` finds no `parent_id`, `parentID`, `subagent_depth`, `depth` tracking, or `OMO_DEPTH`-style env var (only unrelated matches like `--max-depth` in slash help and `session_id` tool args in `crates/omo-core/src/slash.rs:31`, `crates/omo-core/src/tools.rs:132,140`).

---

## (c) Main session turn workflow — what a subagent must reuse

### Entry points and call graph (`crates/omo-agent/src/app.rs`)

- `run_with_loop(input, provider, on_event, cancel)` (`crates/omo-agent/src/app.rs:463-499`):
  - Runs one turn via `run_turn_cancellable` (`crates/omo-agent/src/app.rs:470`).
  - If `goal_loop_enabled()` (`app.rs:455-457`) and `session.goal.is_active()` (`app.rs:480`), loops on `session.goal.continuation_prompt()` (`app.rs:489`) up to `goal_max_iterations()` (default 25, clamped 1..=200; `app.rs:459-461`, checked at `app.rs:483-488`), calling `run_turn_cancellable` per continuation (`app.rs:493-496`).
  - Cancel is checked before each continuation (`app.rs:477-479`).
  - CLI interactive prompts call `run_with_loop` (`crates/omo-cli/src/main.rs:139`); desktop `WorkerJob::Turn` calls `run_with_loop` (`crates/omo-desktop/src/turn.rs:112`).
- `run_turn(input, provider, on_event)` calls `run_turn_cancellable(..., None)` (`crates/omo-agent/src/app.rs:2065-2072`).
- `run_turn_cancellable(input, provider, on_event, cancel)` calls `run_turn_internal(..., push_user = true)` (`crates/omo-agent/src/app.rs:2074-2082`).
- `retry_turn_cancellable(...)` calls `run_turn_internal(..., push_user = false)` so retry does not duplicate the user message (`crates/omo-agent/src/app.rs:2084-2092`).
- `run_turn_internal` is a **private** `fn` in `app.rs` (`crates/omo-agent/src/app.rs:2094-2101`). Because `app_tools.rs` is a sibling module, it currently cannot call it without changing visibility to `pub(crate)`.

### Exact sequence inside `run_turn_internal` (`crates/omo-agent/src/app.rs:2094-2225`)

1. Trim prompt; reject empty (`crates/omo-agent/src/app.rs:2102-2105`).
2. Compute effort with `self.effective_reasoning(&prompt)`; remove `force_reasoning` meta and store `last_effort` (`crates/omo-agent/src/app.rs:2106-2109`).
3. Resolve active agent id/name from `session.active_agent` and `agents` (`crates/omo-agent/src/app.rs:2110-2111`), log turn start (`crates/omo-agent/src/app.rs:2112-2115`).
4. Advance Moore automaton and trigger state with `"prompt"` (`crates/omo-agent/src/app.rs:2116-2117`).
5. Emit `AgentEvent::Status("{model} [{effort}] · {agent_name}")` (`crates/omo-agent/src/app.rs:2118-2121`).
6. If `push_user`, push `ChatMessage::user(prompt)` into session (`crates/omo-agent/src/app.rs:2122-2124`).
7. Build the system prompt once via `self.system_prompt(&prompt)` (`crates/omo-agent/src/app.rs:2125`).
8. Set `max_steps = 24usize` (`crates/omo-agent/src/app.rs:2126`).
9. Loop (`crates/omo-agent/src/app.rs:2129-2202`):
   - Check cancel before each model request; return `Err("Stopped by user.")` (`crates/omo-agent/src/app.rs:2130-2132`).
   - If `steps >= max_steps`, return the final string `"Reached the {max_steps}-step tool limit for one turn. Send another prompt to continue."` as `Ok` (`crates/omo-agent/src/app.rs:2133-2137`).
   - Increment `steps`, advance automaton/trigger `"model_request"` (`crates/omo-agent/src/app.rs:2138-2140`).
   - Build message list `[system, ...session.messages]` (`crates/omo-agent/src/app.rs:2141-2143`).
   - Build `ChatRequest::new(messages, tools::tool_definitions_json(&self.plugins), &effort)` — the full plugin-filtered tool list, including `task` when `plugin-subagents` is enabled (`crates/omo-agent/src/app.rs:2144-2148`, `crates/omo-core/src/tools.rs:216-232`).
   - Call `provider.complete_streaming(&req, &mut |delta| on_event(AgentEvent::AssistantDelta(delta)), cancel)` (`crates/omo-agent/src/app.rs:2149-2155`).
   - Store `self.last_usage = resp.usage.clone()` (`crates/omo-agent/src/app.rs:2156`).
   - If no tool calls:
     - Normalize empty content to `"(empty response)"` (`crates/omo-agent/src/app.rs:2157-2162`).
     - Push assistant message to session (`crates/omo-agent/src/app.rs:2163`).
     - If goal active, increment `goal.iterations` and `updated_at` (`crates/omo-agent/src/app.rs:2164-2167`).
     - Advance automaton/trigger `"turn_completed"` (`crates/omo-agent/src/app.rs:2168-2169`).
     - Emit `AgentEvent::Assistant(content)` (`crates/omo-agent/src/app.rs:2170`).
     - Call `self.maybe_auto_compact(provider, on_event)` (`crates/omo-agent/src/app.rs:2171`).
     - Emit `AgentEvent::Done { usage, steps }` and return content (`crates/omo-agent/src/app.rs:2172-2176`).
   - Otherwise push assistant message with tool calls (`crates/omo-agent/src/app.rs:2178-2179`), then for each tool call:
     - Check cancel; if cancelled, push `"Stopped by user."` tool results for this and all remaining calls, then return `Err("Stopped by user.")` (`crates/omo-agent/src/app.rs:2180-2186`).
     - Advance automaton/trigger `"tool_request"` (`crates/omo-agent/src/app.rs:2187-2188`).
     - Emit `AgentEvent::ToolCall { name, arguments (truncated 300) }` (`crates/omo-agent/src/app.rs:2189-2192`).
     - Execute via `self.execute_tool(tc, provider, on_event)` (`crates/omo-agent/src/app.rs:2193`).
     - Push tool result into session (`crates/omo-agent/src/app.rs:2194`).
     - Advance automaton/trigger `"tool_result"` and emit `AgentEvent::ToolResult { name, content (truncated 600) }` (`crates/omo-agent/src/app.rs:2195-2200`).
10. After the loop closure finishes, log elapsed time, call `self.save()` on success, on `"Stopped by user."` (after emitting `AgentEvent::Stopped`), and on any other error (after automaton `"error"`, trigger `"error"`, and `AgentEvent::Error`) (`crates/omo-agent/src/app.rs:2204-2224`).

### `execute_tool` and `execute_stateful_tool` dispatch (`app.rs`, `app_tools.rs`)

- `execute_tool` (`crates/omo-agent/src/app.rs:2227-2257`):
  - Repairs tool arguments (`crates/omo-agent/src/app.rs:2233`).
  - Enforces plugin gating: if `!self.plugins.is_tool_enabled(&tc.name)`, returns `"Tool '{name}' is disabled (plugin '{owner}' is off). Ask the user to enable it with /plugin enable {owner}."` (`crates/omo-agent/src/app.rs:2234-2244`).
  - Tries `self.execute_stateful_tool(&tc.name, &args, provider, on_event)` first, then falls back to `tools_exec::execute_fs_tool(&self.cwd, &tc.name, &args)`, else `"Error: unknown tool '{}'"` (`crates/omo-agent/src/app.rs:2245-2251`).
  - Logs slow non-bash tools (`crates/omo-agent/src/app.rs:2252-2255`).
- Therefore the root session gets plugin gating + stateful tools + FS tools; the current `run_subagent` bypasses `execute_tool`/`execute_stateful_tool` entirely (`crates/omo-agent/src/app_tools.rs:125-128`).

### `system_prompt` (`crates/omo-agent/src/app.rs:689-758`)

`App::system_prompt(user_query)` composes, in order:
1. Identity/model/workspace/date line (`crates/omo-agent/src/app.rs:689-699`).
2. Active agent id/kind/description/prompt (`crates/omo-agent/src/app.rs:700-705`).
3. Operating rules: read before edit, gather facts, verify on real surface, use `todo_write`/goal tools, never invent contents, slash commands are human-only (`crates/omo-agent/src/app.rs:706-713`).
4. Goal continuation prompt if active (`crates/omo-agent/src/app.rs:714-717`).
5. `AGENTS.md` project instructions from `cwd`, truncated to 6000 chars (`crates/omo-agent/src/app.rs:718-723`).
6. Memory recall context via `self.memory.recall_context(user_query, 4)` (`crates/omo-agent/src/app.rs:724-728`).
7. Enabled OmO plugin ids (`crates/omo-agent/src/app.rs:729-736`).
8. Enabled skills list from `self.plugins.enabled_skills()` (`crates/omo-agent/src/app.rs:737-740`).
9. Current todos (`crates/omo-agent/src/app.rs:741-746`).
10. `btw` note from session meta (`crates/omo-agent/src/app.rs:747-749`).
11. Moore automaton state line (`crates/omo-agent/src/app.rs:750-757`).

### Auto effort (`app.rs:266-331`)

- `effort_policy()` returns `"auto"` when session reasoning is `"auto"` or empty, else the pinned value (`crates/omo-agent/src/app.rs:266-269`).
- `auto_reasoning(prompt)` (`crates/omo-agent/src/app.rs:271-316`):
  - Starts from active agent's `reasoning` default (max/xhigh/high/medium/low/off; default high) (`crates/omo-agent/src/app.rs:272-280`).
  - Escalates one level for hard keywords (`architect`, `debug`, `root cause`, `concurren`, `race`, `deadlock`, `migrat`, `security`, `audit`, `refactor`, `design`, `optimi`, `profile`, `prove`, `proof`, `algorithm`, `invariant`, `multi-crate`, `protocol`, `compiler`, `unsafe`, `fuzz`, `diagnose`, `troubleshoot`, `benchmark`) or prompts >1200 chars (`crates/omo-agent/src/app.rs:282-293`).
  - Escalates to index 3+ when goal active, and +1 again if goal iterations ≥3 (`crates/omo-agent/src/app.rs:294-301`).
  - Forces max (index 5) for `"ultracode"` or agent level `max` (`crates/omo-agent/src/app.rs:302-304`).
  - Downshifts trivial short prompts (<120 chars) one level when not hard/goal (`crates/omo-agent/src/app.rs:285-291,305-307`).
  - Forces index 1 for agent level `low` when not hard/goal (`crates/omo-agent/src/app.rs:308-310`), and 0 for `off` (`crates/omo-agent/src/app.rs:311-313`).
  - Returns `model::REASONING_LEVELS[idx]` (`crates/omo-agent/src/app.rs:314-315`; levels defined at `crates/omo-core/src/model.rs:24`).
- `effective_reasoning(prompt)` (`crates/omo-agent/src/app.rs:318-331`):
  - Honors `session.meta["force_reasoning"]` if valid (`318-323`), else pinned `session.reasoning` if not `"auto"` (`324-329`), else `auto_reasoning(prompt)` (`330`).

### Auto compaction (`app.rs:333-453`)

- `compaction_settings()` reads `session.meta`: `autocompact` (on unless `"off"`/`"false"`), `autocompact_pct` default 60 clamped 10..95, `autocompact_keep` default 12 min 2, `autocompact_max_messages` default 120 min keep+2 (`crates/omo-agent/src/app.rs:333-345`).
- `needs_auto_compact()` returns reason if message count exceeds max or estimated tokens exceed `context_window * pct / 100` (`crates/omo-agent/src/app.rs:347-362`).
- `compact_with_provider(...)` builds a summary request with `reasoning = "low"` (`crates/omo-agent/src/app.rs:364-424`), updates session via `compact_with_summary`, advances automaton `"compacted"`, stores `last_compacted_at` and increments `compaction_count`, calls `self.save()`, emits `AgentEvent::Status` and `AgentEvent::Compacted` (`crates/omo-agent/src/app.rs:364-424`).
- `maybe_auto_compact(provider, on_event)` runs `compact_with_provider` when `needs_auto_compact()` returns `Some(reason)` (`crates/omo-agent/src/app.rs:426-434`). Called after a final assistant answer in `run_turn_internal` (`crates/omo-agent/src/app.rs:2171`).

### Subagent vs root turn — reuse checklist

| Requirement for "identical to typing a prompt" | Root implementation | Current subagent | Needed for native subagent |
|---|---|---|---|
| System prompt | `App::system_prompt` (`app.rs:689-758`): identity, active agent, rules, goal, AGENTS.md, memory, plugins, skills, todos, btw, Moore | Ad-hoc string in task arm (`app_tools.rs:353-375`) + load_skills append (`376-381`) | Build child session with `active_agent = target` and call `system_prompt` through child `App` (or extract engine) |
| Full tool list incl. `task` | `tools::tool_definitions_json(&self.plugins)` (`app.rs:2144-2148`, `tools.rs:216-232`) gated by `is_tool_enabled` (`plugins.rs:279-284`) | Hardcoded 5/9-tool allowlist over unfiltered `tool_specs()` (`app_tools.rs:86-100`); `task` impossible | Reuse `tool_definitions_json` via child turn engine; `execute_tool` enforces gating (`app.rs:2234-2244`) |
| Auto effort | `effective_reasoning` → `auto_reasoning` (`app.rs:271-331`), called at `app.rs:2107` | Static agent default or `"high"` (`app_tools.rs:382-386`) | Child session `reasoning = "auto"` + child `active_agent`; engine computes effort from prompt |
| Auto compaction | `maybe_auto_compact` after final answer (`app.rs:2171`, `426-434`, `347-362`) | None; local message vec discarded (`app_tools.rs:101-104`) | Reuse engine; child session defaults enable it (`app.rs:333-345`) |
| Streaming | `provider.complete_streaming(..., on_event(AssistantDelta), cancel)` (`app.rs:2149-2155`) | Blocking `provider.complete` (`app_tools.rs:108`) | Reuse engine; tests' `ScriptedProvider` inherits default `complete_streaming` → `complete` (`provider.rs:47-54`) |
| Step limit | 24 steps/turn (`app.rs:2126`) + goal continuation loop max 25 (`app.rs:459-461,483-496`) | 12 steps hard-coded (`app_tools.rs:105`), returns limit string (`132-136`) | Reuse engine's 24-step limit; decide whether child gets goal loop (fresh child goal inactive) |
| Cancel | Checked before model request (`app.rs:2130-2132`), before each tool call (`2180-2186`), passed into streaming (`2154`) | Only checked before start (`app_tools.rs:760-762`); no cancel in `run_subagent`/`execute_stateful_tool` | Thread `cancel` through `execute_tool`/`execute_stateful_tool` into child engine call |
| Session persistence | `run_turn_internal` calls `self.save()` at `2207,2213,2220`; `SessionStore::save` writes JSON + index (`session.rs:290-303`) | None; only in-memory `SubagentRun` (`app.rs:115`, never serialized) | Child `App` owns child `Session`; engine saves it; add `Session.parent_id` |
| Stateful tools | `execute_tool` tries `execute_stateful_tool` then FS (`app.rs:2245-2251`) | Only `execute_fs_tool` (`app_tools.rs:125-128`), so goal/memory/todo/task/session/lsp/web_search/team/monitor unavailable | Reuse engine's `execute_tool`, which automatically includes stateful tools and nesting via `task` |
| Goal loop | `run_with_loop` (`app.rs:463-499`) | None | Use `run_with_loop` on fresh child (goal inactive → one turn) or `run_turn_cancellable` |
| Events/usage | Full `AgentEvent` stream (`app.rs:21-33`) and `last_usage` (`app.rs:2156`) | Only `AgentEvent::Subagent` (`app_tools.rs:403-409,421-427,441-447,474-480`) | Wrap child events so child ToolCall/ToolResult/AssistantDelta do not render as parent events (see (f)) |

---

## (d) Current gaps vs OpenCode's native subagent feature

OpenCode reference read-only in this workspace (`opencode/packages/core/src/tool/plugin/subagent.ts`):
- Input schema: `agent`, `description`, `prompt`, optional `model`, optional `sessionID` for follow-up (`opencode/packages/core/src/tool/plugin/subagent.ts:36-50`).
- Output schema: `{ sessionID, status: "running", output }` (`opencode/packages/core/src/tool/plugin/subagent.ts:52-56`).
- Description promises: spawns agent in a child session, always background with a `sessionID`, follow-ups by re-calling with `sessionID` (`opencode/packages/core/src/tool/plugin/subagent.ts:57-68`).
- Depth limit: `SubagentDepth.reached(parent, sessions, config)` with default `experimental.subagent_depth = 2` (`opencode/packages/core/src/tool/plugin/subagent.ts:101-109`; `opencode/packages/core/src/session/subagent-depth.ts:13-22`).
- Child session creation carries `parentID: context.sessionID`, `title: input.description`, `agent`, `model` (`opencode/packages/core/src/tool/plugin/subagent.ts:160-168`).
- Parent validation: follow-up `sessionID` must exist and have `parentID === context.sessionID` (`opencode/packages/core/src/tool/plugin/subagent.ts:123-137`).

Gaps in the Rust app, with evidence:

1. **No nesting / depth tracking**
   - `run_subagent` tool allow-list excludes `task` (`crates/omo-agent/src/app_tools.rs:86-90`).
   - Tool execution in `run_subagent` only calls `execute_fs_tool`; a `task` call would hit the `None` branch and return `"Error: tool 'task' is not available to subagents"` (`crates/omo-agent/src/app_tools.rs:125-128`).
   - No depth field on `App` (`crates/omo-agent/src/app.rs:96-116`), `SubagentRun` (`42-54`), `Session` (`crates/omo-core/src/session.rs:87-105`), `Config` (`crates/omo-core/src/config.rs:98-111`), or env var anywhere in `crates/` (grep found none).
   - `AgentSpec.can_delegate` exists (`crates/omo-core/src/agents.rs:15`) but is never consulted in the task arm (`crates/omo-agent/src/app_tools.rs:337-486`).

2. **Stripped limited-tool loop**
   - Hardcoded allow-lists of 5 (read-only) or 9 tools (`crates/omo-agent/src/app_tools.rs:86-90`), ignoring plugin enablement and all stateful tools.
   - Step limit is 12 (`crates/omo-agent/src/app_tools.rs:105`), not the root turn's 24 (`crates/omo-agent/src/app.rs:2126`). (The task brief said "8-step"; the actual code is 12.)
   - Uses blocking `provider.complete` (`crates/omo-agent/src/app_tools.rs:108`) instead of `complete_streaming` (`crates/omo-agent/src/app.rs:2149-2155`).
   - No `system_prompt` reuse, no AGENTS.md/memory/plugin/todo context (`crates/omo-agent/src/app_tools.rs:353-375` vs `crates/omo-agent/src/app.rs:689-758`).
   - No auto-compaction, no automaton steps, no usage tracking (`crates/omo-agent/src/app_tools.rs:77-136` vs `crates/omo-agent/src/app.rs:2116-2210`).
   - No prompt-based auto reasoning (`crates/omo-agent/src/app_tools.rs:382-386` vs `crates/omo-agent/src/app.rs:271-331`).

3. **No child session / parentID**
   - `Session` has no parent field (`crates/omo-core/src/session.rs:87-105`); `Session::new` always creates a top-level id (`crates/omo-core/src/session.rs:108-127`).
   - Subagent messages live only in a function-local `Vec<ChatMessage>` (`crates/omo-agent/src/app_tools.rs:101-104`); only `SubagentRun` metadata is retained in memory (`crates/omo-agent/src/app_tools.rs:391-402`) and it is not persisted (`crates/omo-agent/src/app.rs:42-54,115,215`).
   - No `sessionID` returned to the calling agent; `task` returns the raw final text (`crates/omo-agent/src/app_tools.rs:463-465`) or background text (`460-462`).

4. **No depth env var / config**
   - No `subagent_depth` anything in `crates/` (grep result only in `opencode/`), and `Config` has no field for it (`crates/omo-core/src/config.rs:98-111`).
   - OpenCode uses `experimental.subagent_depth` with default 2 (`opencode/packages/core/src/session/subagent-depth.ts:13`).

5. **No follow-up / sessionID / model / description options**
   - `task` schema lacks `description`, `sessionID`/`session_id`, and `model` (`crates/omo-core/src/tools.rs:65-71`); `call_omo_agent` lacks them too (`crates/omo-core/src/tools.rs:72-76`).
   - Task arm never reads `description`, `sessionID`, or `model` (`crates/omo-agent/src/app_tools.rs:337-486`); `run_id` is generated locally (`388-389`) and only used for events/`SubagentRun`, not returned to the model.
   - Only one model is supported post-install (`crates/omo-core/src/model.rs:41`; doctor asserts `AVAILABLE_MODELS.len() == 1` at `crates/omo-agent/src/app.rs:597-601`), so a `model` option must be accepted/validated or explicitly rejected rather than silently routed.
   - No child-session reuse/continuation path: every call starts a fresh local message vec (`crates/omo-agent/src/app_tools.rs:101-104`).

6. **No real background execution**
   - `run_in_background` still runs synchronously inside the current tool call and then records a completed background task (`crates/omo-agent/src/app_tools.rs:449-462`; `crates/omo-agent/src/app.rs:70-75`).
   - `background_cancel` only flips status on the already-completed map entry (`crates/omo-agent/src/app_tools.rs:502-512`), not a live run.

7. **Missing `/subagent` follow-up / options**
   - `/subagent` parses only `name` + prompt and sets `direct_subagent` (`crates/omo-agent/src/app.rs:1118-1137`); `SlashOutcome::direct_subagent` is `Option<(String, String)>` (`crates/omo-agent/src/app.rs:36-40`), with no description/session model.

---

## (e) Recommended seam: recursive turn engine on a child App/session

Goal: make the `task` tool and `/subagent` run the exact same engine as `omo-code` typing a prompt, with depth and parent linkage propagated, while keeping today's tests and CLI/desktop event contracts stable.

### Proposed types/data changes

1. **`Session.parent_id: Option<String>`** — `crates/omo-core/src/session.rs:87-105`
   - Add `#[serde(default)] pub parent_id: Option<String>` so existing session JSON loads unchanged (`Session` is serialized/deserialized at `crates/omo-core/src/session.rs:86-105`; store save/load at `290-312`).
   - Set `None` in `Session::new` (`crates/omo-core/src/session.rs:108-127`).
   - Optionally include in `SessionSummary` (`crates/omo-core/src/session.rs:226-233`) so UI/session list can show child sessions; at minimum exclude children from the default "latest" session pick (`crates/omo-agent/src/app.rs:162-168`, see risks).

2. **`App.subagent_depth: usize` and config** — `crates/omo-agent/src/app.rs:96-116`, `crates/omo-core/src/config.rs:98-111`
   - Add `pub subagent_depth: usize` to `App`; initialize `0` in `App::open` (`crates/omo-agent/src/app.rs:196-216`).
   - Add `subagent_depth: usize` to `Config` (default 2, matching `opencode/packages/core/src/session/subagent-depth.ts:13`) and/or read an env var such as `OMO_SUBAGENT_DEPTH` alongside existing env reads in `crates/omo-core/src/config.rs:36-43` (and key env lookups at `crates/omo-core/src/config.rs:449,456,565`).
   - Child App gets `depth = self.subagent_depth + 1`; task arm rejects when `self.subagent_depth >= limit`.
   - Also honor `AgentSpec.can_delegate`: reject target with `can_delegate == false` when the caller is already a subagent (or at depth ≥1), while preserving root behavior if root `sisyphus` delegates to e.g. `explore` (`crates/omo-core/src/agents.rs:83-108`; note most leaf agents already have `can_delegate: false`).

3. **`SubagentRun` extension** — `crates/omo-agent/src/app.rs:42-54`
   - Add `session_id: Option<String>`, `parent_id: Option<String>`, `description: Option<String>`, `depth: usize` (and optionally `started_at`).
   - Keep existing fields `id`, `agent`, `kind`, `read_only`, `prompt`, `status`, `steps`, `duration_ms`, `result`, `model` so CLI/desktop consumers continue to compile (`crates/omo-cli/src/main.rs:71`, `crates/omo-desktop/src/turn.rs:253-264`).
   - Consider deriving `Serialize, Deserialize` only if runs should persist; default keep in-memory to avoid session schema churn.

4. **`SubagentOutcome`**: either keep `{ text, steps }` (`crates/omo-agent/src/app_tools.rs:72-75`) and add `session_id`/`status`, or replace its use inside the task arm with the child turn result (string) plus child `Session.id`. Keep the type or remove only if no external caller uses it (grep shows only `app_tools.rs:72,85,116,133,434`).

5. **`PluginRegistry` Clone** — `crates/omo-core/src/plugins.rs:113-118`
   - Add `#[derive(Clone)]` (fields `Vec<PluginSpec>` where `PluginSpec: Clone` at `crates/omo-core/src/plugins.rs:21-23`, `BTreeMap`, `Vec<String>` are all clonable). This lets a child App inherit runtime `/plugin enable` toggles exactly; alternatively call `PluginRegistry::from_config(&self.config)` (`crates/omo-core/src/plugins.rs:158-195`), which re-reads config/dir manifests.

### Proposed functions and ownership

1. **Make the engine callable from `app_tools.rs`**
   - Change `fn run_turn_internal` visibility to `pub(crate) fn run_turn_internal` (`crates/omo-agent/src/app.rs:2094`), or add a thin `pub(crate) fn run_child_turn(...)` method in `app.rs` that delegates. `run_turn_cancellable` and `run_with_loop` are already `pub` (`crates/omo-agent/src/app.rs:463,2074`).

2. **Child App constructor** — new method in `crates/omo-agent/src/app.rs` (next to `open`, `crates/omo-agent/src/app.rs:153-222`):
   ```rust
   pub(crate) fn child_app(&self, child_session: Session) -> App
   ```
   It should clone/share immutable context and give the child isolated mutable state:
   - `config: self.config.clone()` (`Config: Clone`, `crates/omo-core/src/config.rs:98-99`)
   - `plugins: self.plugins.clone()` (with derive above) or `PluginRegistry::from_config(&self.config)`
   - `agents: self.agents.clone()` (`AgentSpec: Clone`, `crates/omo-core/src/agents.rs:5`)
   - `session: child_session`
   - `store: SessionStore::new(self.config.paths.sessions_dir.clone())` (`crates/omo-core/src/session.rs:240`)
   - `memory: MemoryStore::load(&self.config.paths.memory_dir)` (`crates/omo-agent/src/app.rs:179`) or clone after adding Clone to `MemoryStore` (`crates/omo-core/src/memory.rs:13-17`)
   - `todos: Vec::new()` (fresh child todo; `system_prompt` reads `self.todos` at `crates/omo-agent/src/app.rs:741-746` and `todo_write` syncs it at `crates/omo-agent/src/app_tools.rs:282-283`)
   - `durable_tasks: load_durable_tasks(&self.cwd)` or `Vec::new()` (shared `.omo/tasks.json` file risk below)
   - `team: TeamState::default()`, `monitors: BTreeMap::new()`, `background: BTreeMap::new()`, `trigger_state: ThreadTriggerState::default()`
   - `credential: self.credential.clone()`, `credential_error: self.credential_error.clone()`, `theme: self.theme.clone()`, `last_usage: Usage::default()`, `logs: Vec::new()`, `cwd: self.cwd.clone()`
   - `subagents: Vec::new()` (child nested runs tracked via event wrapper in parent, or a shared run list if desired)
   - `subagent_depth: self.subagent_depth + 1`

   Do **not** call `App::open` per child: it selects sessions via `SessionPick` (`crates/omo-agent/src/app.rs:161-171`), mutates config settings (`crates/omo-agent/src/app.rs:217-220`), and validates active agent against `"sisyphus"` (`176-178`).

3. **Child session factory** — new helper in `app_tools.rs` or `session.rs`:
   ```rust
   fn new_child_session(parent: &Session, cwd: &Path, agent_id: &str, description: &str) -> Session
   ```
   - `Session::new(cwd)` (`crates/omo-core/src/session.rs:108-127`)
   - set `parent_id = Some(parent.id.clone())`, `active_agent = agent_id.to_string()`, `reasoning = "auto".to_string()`, `title = description` (or truncated prompt).
   - Leave `goal` default/inactive (`GoalState::default()`), `meta` empty (no `force_reasoning`, `btw`, `autocompact` overrides), `todos` empty, fresh automaton.
   - This yields fresh context identical to OpenCode ("New child sessions start with fresh context", `opencode/packages/core/src/tool/plugin/subagent.ts:66-67`).

4. **Rewrite the task arm execution block** — `crates/omo-agent/src/app_tools.rs:337-486`
   - Keep validation/target/skills parsing (`338-352,376-381`).
   - Resolve parent/child session:
     - If `args["session_id"]` / `args["sessionID"]` provided: load existing child via `self.store.load(id)` (`crates/omo-core/src/session.rs:305-312`), verify `session.parent_id == Some(self.session.id.clone())`, verify it is a subagent session, and reuse it (follow-up). Otherwise create a fresh child session.
   - Depth guard before creating/loading:
     ```rust
     let limit = self.config.subagent_depth; // default 2
     if self.subagent_depth >= limit {
         return Some(Err(format!("Subagent depth limit reached ({limit}).")));
     }
     ```
   - Build child from `self`: `let mut child = self.child_app(child_session);` before creating any closure that borrows `self` mutably.
   - Record parent `SubagentRun` (with `session_id: Some(child.session.id.clone())`, `parent_id: Some(self.session.id.clone())`, `depth: self.subagent_depth + 1`) and emit `AgentEvent::Subagent { status: "running" }` as today (`crates/omo-agent/src/app_tools.rs:388-409`).
   - Replace the `run_subagent(...)` call (`crates/omo-agent/src/app_tools.rs:429`) with the child engine:
     ```rust
     let mut child_event = |ev: AgentEvent| {
         // Map child tool/step activity to parent's SubagentRun steps + AgentEvent::Subagent
         // Do NOT forward child Status/AssistantDelta/Assistant/ToolCall/ToolResult/Done verbatim
         // unless the event schema is extended with a run_id (see risks).
         on_event(AgentEvent::Subagent {
             id: run_id.clone(),
             agent: agent_id.clone(),
             status: "running".into(),
             steps: child_steps,
             preview: child_preview(&ev),
         });
     };
     let outcome = child.run_turn_cancellable(&prompt, provider, &mut child_event, cancel);
     ```
     - `cancel` must be threaded into `execute_stateful_tool` (see next item).
     - Use `run_with_loop` (`crates/omo-agent/src/app.rs:463`) if exact parity with interactive prompt is required; with a fresh inactive child goal (`crates/omo-agent/src/app.rs:480`) it performs one turn anyway.
     - On `Ok(text)`: update `SubagentRun` (`steps` from child turn steps if returned, `duration_ms`, `result` truncated 12k), emit `completed`, handle `run_in_background` compatibility as today (`crates/omo-agent/src/app_tools.rs:433-465`).
     - On `Err(e)`: update run to `error`, emit `AgentEvent::Subagent { status: "error" }`, return `Some(Err(...))` as today (`crates/omo-agent/src/app_tools.rs:467-483`).
     - Return text for the tool result. For OpenCode parity, return a compact JSON/text block including `session_id`, status, and result (while preserving current tests that check result contains subagent output, `crates/omo-agent/tests/autonomy_tests.rs:157-165`).
   - This gives the child `system_prompt` (`crates/omo-agent/src/app.rs:689-758`), `tool_definitions_json` (`crates/omo-core/src/tools.rs:216-232`), `effective_reasoning` (`crates/omo-agent/src/app.rs:318-331`), `maybe_auto_compact` (`crates/omo-agent/src/app.rs:426-434`), streaming (`crates/omo-agent/src/app.rs:2149-2155`), 24-step limit (`crates/omo-agent/src/app.rs:2126`), cancel, `execute_tool` stateful dispatch (`crates/omo-agent/src/app.rs:2227-2257`), and session persistence (`crates/omo-agent/src/app.rs:2207-2220`) automatically.

5. **Thread `cancel` into tool execution** — signatures in `app.rs` and `app_tools.rs`
   - `execute_stateful_tool(&mut self, name, args, provider, cancel: Option<&AtomicBool>, on_event)` at `crates/omo-agent/src/app_tools.rs:159-164`.
   - `execute_tool(&mut self, tc, provider, cancel, on_event)` at `crates/omo-agent/src/app.rs:2227-2232`, forwarding `cancel` from `run_turn_internal` at `crates/omo-agent/src/app.rs:2193`.
   - Task arm passes `cancel` to `child.run_turn_cancellable` / `run_with_loop`; `run_direct_subagent` passes its existing `cancel` (`crates/omo-agent/src/app_tools.rs:752-759`) into `execute_stateful_tool` at `crates/omo-agent/src/app_tools.rs:767`.
   - Alternative: store `cancel` on `App` for the duration of a turn, but explicit parameter avoids stale state across turns and matches existing `run_turn_cancellable` style (`crates/omo-agent/src/app.rs:2074-2082`).

6. **Extend `task` schema** — `crates/omo-core/src/tools.rs:65-71`
   - Add optional `description: string` (3-5 word label, used for child session title as in `opencode/packages/core/src/tool/plugin/subagent.ts:41,165`).
   - Add optional `session_id: string` (or accept both `session_id` and `sessionID` in the arm) for follow-up (`opencode/packages/core/src/tool/plugin/subagent.ts:47-49`).
   - Add optional `model: string` for schema parity; since only one model exists (`crates/omo-core/src/model.rs:41`, `crates/omo-agent/src/app.rs:597-601`), validate it via `model::resolve_model` (`crates/omo-core/src/model.rs:80-84`) and return an explicit error for unsupported values rather than silently ignoring.
   - Keep `prompt`, `category`, `subagent_type`, `load_skills`, `run_in_background` unchanged so existing prompts/tests and `/subagent` compatibility hold (`crates/omo-core/src/tools.rs:65-76`; `crates/omo-agent/src/app_tools.rs:342-352`).
   - Update `call_omo_agent` similarly if follow-up parity is desired (`crates/omo-core/src/tools.rs:72-76`).

7. **`run_direct_subagent`** — `crates/omo-agent/src/app_tools.rs:752-772`
   - Keep the early cancel check and plugin gate (tests rely on `task` plugin being enabled and run recording).
   - Build args including optional `description`/`session_id`/`model`; dispatch through the same task arm, preserving unknown-role fallback behavior (see tests below).
   - Note: current unknown-role fallback runs with `agent_id = target` and `read_only = false` (`crates/omo-agent/src/app_tools.rs:366-374`); keep this to satisfy `direct_subagent_runs` (`crates/omo-agent/tests/autonomy_tests.rs:176-189`).

8. **Tool gating**
   - Root `execute_tool` already enforces `is_tool_enabled` (`crates/omo-agent/src/app.rs:2234-2244`); child engine calls the same `execute_tool`, so nested `task` calls are gated by `plugin-subagents` automatically (`crates/omo-core/src/plugins.rs:86,279-284`).
   - Keep the explicit gate in `run_direct_subagent` (`crates/omo-agent/src/app_tools.rs:763-765`).
   - Depth guard belongs in the task arm (so both model-driven `task` calls and `/subagent` are covered), not only in `run_direct_subagent`.

---

## (f) Risks, edge cases, and tests that must keep passing

### Borrow / recursion risks

1. **Do not call `self.run_turn_internal` on the same `App`.** `execute_stateful_tool(&mut self, ...)` is already executing with `&mut self` (`crates/omo-agent/src/app_tools.rs:159-164`); calling another `&mut self` method re-entrantly is a borrow error and would clobber parent state (`session`, `todos`, `goal`, `messages`, `subagents`, `last_usage`; `crates/omo-agent/src/app.rs:96-116`). Use a separately owned child `App` built from `&self` before invoking `child.run_turn...`.
2. **Field-level borrows inside the task arm.** `self.subagents` is mutated in the step callback (`crates/omo-agent/src/app_tools.rs:416-427`) while `self.cwd`/`self.agents`/`self.plugins` are read (`342-402`). Pre-extract/copy values needed to construct `child` and the `SubagentRun` before creating a closure that captures `&mut self.subagents` (and `on_event`). Avoid calling `self.logging` helpers that take `&self` inside a closure that holds `&mut self.subagents`; log through free `omo_core::logging` functions as today (`crates/omo-agent/src/app_tools.rs:410-413,420`).
3. **`on_event` is `&mut dyn FnMut(AgentEvent)`** (`crates/omo-agent/src/app_tools.rs:159-164`, `crates/omo-agent/src/app.rs:2094-2101`). A wrapper closure can borrow `on_event` mutably and `&mut self.subagents` simultaneously only if the borrow checker sees disjoint captures; otherwise compute steps in a local `Cell`/counter and apply updates after `child.run_turn...` returns, or split an `EventSink` struct. Do not make `AgentEvent` generic over callbacks.
4. **Nested subagents**: a grandchild executes inside `child.execute_tool` which is inside `parent.execute_stateful_tool`. Each level owns its own child App/session; depth is data (`subagent_depth`), not call-stack state. The parent process still uses synchronous recursion, so depth limit must be enforced *before* spawning to avoid unbounded stack growth.

### Event callback / UI risks

5. **Child events can leak into parent UI.** `run_turn_internal` emits `AgentEvent::Status`, `AssistantDelta`, `Assistant`, `ToolCall`, `ToolResult`, `Stopped`, `Done`, `Compacted`, `Error` (`crates/omo-agent/src/app.rs:21-33`, `2118-2176,2189-2200`). Desktop treats `ToolCall`/`ToolResult` as the active session's live tool (`crates/omo-desktop/src/turn.rs:240-251`) and `Status`/`AssistantDelta`/`Assistant` as the active run's status/stream (`crates/omo-desktop/src/turn.rs:199-233`). Passing parent `on_event` directly to the child would make subagent output look like the root session's output. The current code avoids this by emitting only `AgentEvent::Subagent` (`crates/omo-agent/src/app_tools.rs:403-409,421-427,441-447,474-480`), which desktop records in `live_subagents` (`crates/omo-desktop/src/turn.rs:253-264`) and CLI prints (`crates/omo-cli/src/main.rs:71`).
   - Minimal-risk seam: wrapper closure that maps child `ToolCall`/`ToolResult`/`Status`/`AssistantDelta` to progress updates within `AgentEvent::Subagent { id: run_id, ... }` and does not forward `Assistant`/`Done`/`Stopped`/`Error` as parent events.
   - If richer UI is desired, add a `run_id`/`parent_id` field to `AgentEvent` variants — but that breaks matches in `crates/omo-desktop/src/turn.rs:253-264` and `crates/omo-cli/src/main.rs:71` (both match `AgentEvent::Subagent { id, agent, status, steps, preview }`).

### State, session, and filesystem risks

6. **Session list / resume stealing**. `SessionPick::Latest` loads the newest session in the session store whose `cwd` matches (`crates/omo-agent/src/app.rs:162-168`), and `/sessions` lists all store entries (`crates/omo-agent/src/app.rs:1466-1482`). Once child sessions are persisted via `SessionStore::save` (`crates/omo-core/src/session.rs:290-303`), a child can become `Latest` and be resumed as the main session. Filter `parent_id.is_none()` in `SessionPick::Latest` and label/hide children in `/sessions` (or add a `SessionSummary` parent flag).
7. **Shared workspace files**: `durable_tasks` are loaded from `.omo/tasks.json` in `App::open` (`crates/omo-agent/src/app.rs:118-127,189`) and each `task_create`/`task_update` rewrites the whole file from that App's in-memory snapshot (`crates/omo-agent/src/app_tools.rs:260-273,315-335`; `crates/omo-agent/src/app.rs:228-238`). A child App with its own `durable_tasks` can clobber parent changes; either keep child durable tasks disabled/ephemeral or re-read before write.
8. **Goal / todo / meta leakage**: `system_prompt` injects `session.goal` continuation (`crates/omo-agent/src/app.rs:714-717`), `self.todos` (`741-746`), `session.meta["btw"]` (`747-749`), and plugin/skills (`729-740`); `run_turn_internal` increments `session.goal.iterations` if the goal is active (`crates/omo-agent/src/app.rs:2164-2167`) and `run_with_loop` would continue on an active goal (`crates/omo-agent/src/app.rs:480-496`). Fresh child sessions must start with inactive goal, empty `meta`, and empty `todos` (see (e)), otherwise subagent turns mutate/consume parent goal iterations and loop unexpectedly.
9. **Auto-compaction settings** come from `session.meta` (`crates/omo-agent/src/app.rs:333-345`); a fresh child gets defaults (60%, keep 12, max 120). That is desired parity, but note compaction writes to the child session and calls `self.save()` (`crates/omo-agent/src/app.rs:2207`, `compact_with_provider` calls save around 420-424) — child sessions must exist in the store dir and have unique ids (`Session::new` uses `util::short_id("ses", now_unix & 0xffff)`, `crates/omo-core/src/session.rs:108-109`; risk of id collision under rapid creation, since counter is time-derived, `crates/omo-core/src/util.rs:59`).
10. **`/subagent` unknown role fallback**: currently unknown target runs anyway as a generic agent (`crates/omo-agent/src/app_tools.rs:366-374`), and `direct_subagent_runs` asserts this (`crates/omo-agent/tests/autonomy_tests.rs:176-189`). Do not turn unknown roles into hard errors without updating that test (and consider whether native parity wants an error; if changed, test update is required).
11. **Background semantics**: `run_in_background` currently runs synchronously and records `status: "completed"` (`crates/omo-agent/src/app_tools.rs:449-462`); `background_cancel` only mutates map state (`crates/omo-agent/src/app_tools.rs:502-512`). If native child sessions/jobs are introduced, preserve the synchronous fallback unless the desktop worker loop is changed (out of scope for this audit).
12. **`App::subagents` persistence**: `SubagentRun` is not serialized (`crates/omo-agent/src/app.rs:42-54`) and `App::open` resets `subagents` to empty (`crates/omo-agent/src/app.rs:215`). If child sessions persist, `/subagents` after resume won't show prior runs unless derived from session metadata or persisted separately.
13. **Plugin toggle snapshot**: root `/plugin enable` mutates `self.plugins` and config overrides (`crates/omo-agent/src/app.rs:1337-1354`). If child App rebuilds `PluginRegistry::from_config`, verify overrides are saved before spawn; cloning the registry is safer and matches current runtime state (`crates/omo-core/src/plugins.rs:113-118`).

### Tests that must keep passing

- `crates/omo-agent/tests/autonomy_tests.rs`
  - `autonomy_runtime_sequence` runs the four sections sequentially because they mutate process-wide env (`crates/omo-agent/tests/autonomy_tests.rs:193-199`).
  - `autonomous_effort_selection` (`32-61`): expects `session.reasoning == "auto"` on blank open, `"fix typo"` → `"medium"`, hard concurrency prompt → `"xhigh"` for sisyphus, explore → `"low"`, pinned `/thinking high`, reset `/thinking auto`, and `force_reasoning` meta → `"max"` (`crates/omo-agent/tests/autonomy_tests.rs:32-61`).
  - `auto_compaction_after_turn` (`63-103`): uses `run_with_loop`, expects first message contains `"[Compacted"` + `"SUMMARY-XYZ"`, a `Compacted` event with `removed == 4`, `compaction_count == "1"`, and `autocompact=off` disabling `needs_auto_compact` (`crates/omo-agent/tests/autonomy_tests.rs:63-103`).
  - `goal_loop_continuation` (`105-150`): expects `run_with_loop` result `"done"`, completed goal, audit note, `goal.iterations == 1`, exactly 3 provider requests (first turn + continuation tool call + final answer), and pre-set cancel returns `Err("Stopped by user.")` without calling provider (`crates/omo-agent/tests/autonomy_tests.rs:105-150`).
  - `direct_subagent_runs` (`152-191`):
    - `run_direct_subagent("explore", "find x", ...)` returns text containing `"FOUND"` (`157-162`).
    - Last `SubagentRun` has `agent == "explore"`, `status == "completed"`, `model` contains `"DeepSeek"` (`163-166`).
    - `AgentEvent::Subagent` emitted with `agent == "explore"` and statuses `"running"` and `"completed"` (`167-175`).
    - Unknown role `"not-a-real-role"` still succeeds with `"ALSO-FOUND"`, `run.agent == "not-a-real-role"`, `status == "completed"`, and a completed `Subagent` event (`176-189`).
    - Important: this test uses `ScriptedProvider::new` with one response; `ScriptedProvider` implements `complete` only, and the default `complete_streaming` delegates to `complete` (`crates/omo-agent/src/provider.rs:45-55, 422-461`). Calling `complete_streaming` through the child engine still works.
- `crates/omo-agent/src/app.rs` unit tests (`#[cfg(test)] mod turn_tests`, `crates/omo-agent/src/app.rs:2260-2347`)
  - `cancel_retry_and_transactional_tool_stop` (`2318-2346`):
    - Pre-set cancel → `Err("Stopped by user.")`, 0 provider calls, ≥1 event, exactly 1 user message (`2322-2328`).
    - `retry_turn_cancellable` with pre-set cancel → still 1 user message (`2330-2333`).
    - Cancel set during first provider call with two tool calls: exactly 1 provider call, assistant message has 2 tool calls, 2 tool results, both content `"Stopped by user."` (`2335-2344`).
- `crates/omo-core/src/tools.rs` tests: `every_plugin_tool_has_a_spec` (`238-245`) and `registry_gates_tool_specs` (`247-257`). Adding schema fields (description/session_id/model) to `task` does not break these, but adding a new plugin tool name without a spec will.
- `crates/omo-core/src/plugins.rs` tests: `builtin_registry_has_core_and_plugins` (`320-331`) and `core_cannot_be_disabled_and_plugins_can` (`333-343`). Do not change core plugin count or `plugin-subagents` ownership without updating these assumptions.
- Other compile-time consumers of `AgentEvent::Subagent { id, agent, status, steps, preview }`:
  - `crates/omo-cli/src/main.rs:71`
  - `crates/omo-desktop/src/turn.rs:253-264`
  - `crates/omo-agent/src/app.rs:21-33` event enum definition.
  Keep those variant fields stable unless updating both frontends.

---

## Summary of the 5 most important integration facts

1. The current `task` arm (`crates/omo-agent/src/app_tools.rs:337-486`) does **not** run the main turn engine: it calls `run_subagent` (`app_tools.rs:77-136`), which uses a hardcoded 5/9-tool allow-list, blocking `provider.complete`, 12 steps, no cancellation, no auto-compaction, no persistence, and no stateful tools/nesting.
2. The main engine is `App::run_turn_internal` (`crates/omo-agent/src/app.rs:2094-2225`, currently private) and its reusable pieces are `system_prompt` (`689-758`), `effective_reasoning`/`auto_reasoning` (`271-331`), `maybe_auto_compact` (`426-434`), `tools::tool_definitions_json` (`crates/omo-core/src/tools.rs:216-232`), streaming (`app.rs:2149-2155`), 24-step limit (`2126`), cancel checks (`2130-2132,2180-2186`), `execute_tool` stateful dispatch (`2227-2257`), and `save()` (`224-226`).
3. `Session` has no `parent_id` (`crates/omo-core/src/session.rs:87-105`), `App` has no depth (`crates/omo-agent/src/app.rs:96-116`), and `Config` has no `subagent_depth` (`crates/omo-core/src/config.rs:98-111`); OpenCode's native model uses `parentID`, `sessionID` follow-ups, `description`, optional `model`, and depth limit default 2 (`opencode/packages/core/src/tool/plugin/subagent.ts:36-56,101-109,160-168`; `opencode/packages/core/src/session/subagent-depth.ts:13`).
4. The safest seam is to construct an owned child `App` (`child_app`) with a fresh/persisted child `Session` (`parent_id`, `active_agent = target`, `reasoning = "auto"`, `subagent_depth + 1`), call its `run_turn_cancellable`/`run_with_loop` (making `run_turn_internal` `pub(crate)` if needed), and wrap `on_event` so child events map to `AgentEvent::Subagent` progress instead of leaking into the parent transcript (`crates/omo-agent/src/app.rs:21-33`; `crates/omo-desktop/src/turn.rs:240-264`).
5. Tests pin current behavior tightly: `direct_subagent_runs` requires `SubagentRun` fields (`agent`, `status`, `model` containing `"DeepSeek"`), running/completed `AgentEvent::Subagent` events, and unknown-role fallback (`crates/omo-agent/tests/autonomy_tests.rs:152-191`); `cancel_retry_and_transactional_tool_stop` pins cancel-before-provider and `"Stopped by user."` transactional tool results (`crates/omo-agent/src/app.rs:2318-2346`); `run_with_loop`/compaction/effort tests (`crates/omo-agent/tests/autonomy_tests.rs:32-150`) depend on the root engine and `ScriptedProvider`'s default `complete_streaming` → `complete` path (`crates/omo-agent/src/provider.rs:45-55, 422-461`).
