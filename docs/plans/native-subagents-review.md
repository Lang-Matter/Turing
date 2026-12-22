# Adversarial Review — OpenCode-Native Subagents

Date: 2026-12-21
Baseline: commit `4c00e21` (diff inspected with `git diff 4c00e21 -- crates/omo-core crates/omo-agent README.md docs/installation-and-model-policy.md`, plus untracked `crates/omo-agent/tests/native_subagents_tests.rs` and `docs/plans/*`).
Documents reviewed in full: `docs/plans/opencode-native-subagents.md`, `docs/plans/opencode-subagent-spec.md`, `docs/plans/native-subagent-audit.md`.
Review scope: read-only except this file.

## VERDICT: REVISE

The core R1/R2/R3 implementation is sound: the depth parser/guard/error match the plan exactly, every `task`/`call_omo_agent` child runs the real main engine (`child_app` + `run_with_loop`), child events cannot leak into the root stream, and all required test/check commands pass. Two **major** issues should be fixed before this is treated as complete:

1. A follow-up call that omits `agent` (the schema only requires `prompt`) silently switches the child's `active_agent` to the tool default (`unspecified-low`, or `explore` for `call_omo_agent`) instead of continuing the child's existing agent.
2. Child sessions are still openable as root sessions through `SessionPick::Id` (`omo-code --resume <child-id>` and the desktop session list/switch), which bypasses the `/resume` child rejection added in A.4 and resets `App.depth` to `0`, desynchronising the depth guard from `Session.depth`.

No blockers were found. The remaining findings are minor/nit (deviation-list omissions, a follow-up title/description inconsistency, an empty-title edge, doc precision, and two reporting nits).

## Verification commands (run from repo root)

| Command | Result |
| --- | --- |
| `cargo test -p omo-core` | `37 passed; 0 failed` (doc-tests 0) |
| `cargo test -p omo-agent --lib` | `13 passed; 0 failed` |
| `cargo test -p omo-agent --test autonomy_tests` | `1 passed; 0 failed` |
| `cargo test -p omo-agent --test native_subagents_tests` | `7 passed; 0 failed` |
| `cargo test -p omo-agent` (full target set, extra check) | lib 13 ok, `autonomy_tests` 1 ok, `native_subagents_tests` 7 ok |
| `cargo check -p omo-cli -p omo-desktop` | `Finished dev profile ... in 12.89s` (no errors, no warnings printed) |

## Checklist against the requested checks

### (1) R1 depth env semantics — PASS

- Parser (`crates/omo-core/src/config.rs:107-123`) implements the plan table exactly: `None`/empty/whitespace → `Unlimited`; `unlimited|infinity|inf|none` (ASCII case-insensitive, trimmed) → `Unlimited`; `0` → `Unlimited`; positive `usize` → `Max(N)`; negative/non-numeric/overflow → `Unlimited`.
- Env precedence (`config.rs:125-146`): trimmed non-empty `OMO_SUBAGENT_DEPTH` wins, empty/unset falls back to `OPENCODE_SUBAGENT_DEPTH`, both unset → `Unlimited`; invalid non-named values emit `logging::warn("config", "invalid subagent depth ...; using unlimited")` (`config.rs:138-143`). Loaded once into `Config.subagent_depth` at `config.rs:389`.
- Guard (`crates/omo-agent/src/app_tools.rs:111-117`) runs in `plan_task_child` after the prompt check and before agent resolution, model validation, follow-up loading, session creation, or any `SubagentRun`/event; it applies to new spawns and follow-ups, and to `task`, `call_omo_agent`, and `run_direct_subagent` (which all route through `plan_task_child` at `app_tools.rs:359` / `app_tools.rs:808`).
- Semantics match OpenCode's limit meaning: root `App.depth = 0` (`crates/omo-agent/src/app.rs:240`), child `App.depth = parent + 1` (`app.rs:274`), guard `self.depth >= limit` (`app_tools.rs:112`), so `Max(1)` allows root→child only and `Max(2)` allows grandchildren. Error text `Subagent depth limit reached ({limit}). Increase "OMO_SUBAGENT_DEPTH" to allow nested subagents.` (`app_tools.rs:113-115`) is surfaced as `Error: ...` by `execute_stateful_tool` (`app_tools.rs:789`), and the tests assert it verbatim.
- Unit + integration coverage present: `config::tests::parse_subagent_depth_handles_unlimited_and_numeric_values`, `native_subagents_tests::depth_env_zero_and_unlimited_allow_three_levels`, `native_subagents_tests::numeric_depth_cap_refuses_with_opencode_shaped_error`, `nesting_three_levels_with_env_unset_runs_full_workflow`.

### (2) R2 child runs the exact main workflow — PASS

- `App::child_app` (`app.rs:249-276`) clones config/plugins/agents (incl. runtime `/plugin` toggles via `#[derive(Clone)] PluginRegistry`, `crates/omo-core/src/plugins.rs:113`), builds an isolated `Session`/`SessionStore`/memory/todos, empty team/monitors/background/subagents/logs, and `depth: self.depth + 1`. It never calls `App::open`.
- Child session (`crates/omo-core/src/session.rs:135-143`) sets `parent_id`, `depth = parent.depth + 1`, `active_agent`, `reasoning = "auto"`, title; leaves `goal` inactive and `meta`/`todos` empty. `Session::new` now uses process-unique `util::unique_id` (`util.rs:66-76`, `session.rs:113`), fixing same-second id collisions.
- Execution (`app_tools.rs:405-468`) is `child.run_with_loop(&plan.prompt, provider, &mut child_sink, cancel)` (`app_tools.rs:466`), i.e. the same path as CLI/desktop main prompts → `run_turn_cancellable` → private `run_turn_internal` (`app.rs:2194-2292`). Consequences are all present and test-covered: full plugin-filtered tool list with `task`, `App::system_prompt` (+ `Available subagents (task agent field):` block, `app.rs:760-777`), `complete_streaming` (`app.rs:2240-2247`), `effective_reasoning` with `reasoning="auto"` (`:2230`), `maybe_auto_compact` (`:2272`), 24-step limit (`:2236-2238`), cancel checks (`:2239-2241`, `:2262-2268`), `execute_tool` stateful+FS dispatch with `cancel` threaded (`:2271`, `:2303-2331`), and `save()` on every exit (`:2287-2301`).
- Event isolation: `child_sink` (`app_tools.rs:411-465`) only ever calls parent `on_event(AgentEvent::Subagent { id: run_id, agent: agent_id, ... })`; `AssistantDelta`/`Assistant`/`Stopped`/`Error`/`Done` are swallowed (`_ => {}` at `:464`, `Done.steps` captured at `:461-463`), and nested `Subagent` events are re-emitted under the direct run id with `[{nagent}/{nid}]` preview (`:452-460`). `child.subagents` is isolated from root `self.subagents` (root records only the direct child, `:375-390`).
- Recursion safety: depth is data on `App`/`Session`, enforced before `child_app`; `child_app` is built before `&mut self.subagents` is borrowed (`app_tools.rs:406-408`); no re-entrant `&mut self` call on the parent.
- Cancellation maps to `SubagentRun.status == "cancelled"` and a `cancelled` `Subagent` event (`app_tools.rs:508-524`); verified by `child_post_turn_auto_compaction_and_cancel`.
- Parent reloads shared durable tasks after child execution (`app_tools.rs:469`).

### (3) R3 options — PASS except findings 1, 4, 5, 8

- Schema (`crates/omo-core/src/tools.rs:65-84`): `task` has `agent`/`description`/`prompt`/`model`/`sessionID`/`category`/`subagent_type`/`load_skills`/`run_in_background`, `required == ["prompt"]`; `call_omo_agent` adds `agent`/`description`/`model`/`sessionID` and keeps default target `explore`. `task_schema_accepts_opencode_aliases` passes.
- Target precedence `agent` → `subagent_type` → `category` → default (`app_tools.rs:118-121`), with `non_empty_arg` treating missing/empty/whitespace as absent (`app_tools.rs:79-84`).
- Primary refusal (`app_tools.rs:124-128`) happens before any run/event/provider call; `AgentMode` table matches the plan (`crates/omo-core/src/agents.rs`, unit test `agent_modes_match_policy`). Unknown agents keep the generic fallback (tests pin it).
- Follow-up (`app_tools.rs:132-155`): `sessionID` (or `session_id`) loads via store, maps lookup failure to `Subagent session not found: {id}`, rejects non-children with `Session {id} is not a child of the current session`, switches `active_agent`/`reasoning="auto"` if the resolved agent differs, keeps history/title/todos/meta and model lock. Unknown-id, foreign-id (root), empty `sessionID` new-child, and history reuse are covered by `follow_up_session_id_reuses_child_history_and_checks_ownership`.
- Model lock: `model` is validated through `model::resolve_model` (`app_tools.rs:129-131`), aliases of the locked model accepted, anything else returns the lock error; `primary_refusal_model_lock_and_normalization` verifies both.
- New-child prompt prefix and `load_skills` (new child only, ≤6000 chars each) at `app_tools.rs:163-169`; follow-up prompt is raw (`app_tools.rs:150`).
- Result text (`app_tools.rs:503-505`) and sync background fallback (`:488-501`) match the plan.

### (4) Existing tests still pass — PASS

`autonomy_tests::autonomy_runtime_sequence` (effort/`/agent explore`, compaction, goal loop, `direct_subagent_runs` incl. unknown-role fallback, `Subagent` events, model containing `DeepSeek`), `app::turn_tests::cancel_retry_and_transactional_tool_stop`, and all `omo-core` unit tests pass (see table). `omo-cli`/`omo-desktop` compile unchanged.

### (5) Docs accuracy vs code — mostly accurate (see findings 6-7)

- `README.md:118-125`: workflow, depth semantics (`unlimited` default, `0` = unlimited, `depth < N`, synonyms `infinity`/`inf`/`none`), error text, primary refusals, unknown/foreign child id messages, and the deviations paragraph all match the code and parser.
- `docs/installation-and-model-policy.md:61-63`: accurate on cap semantics/error/warning/test command, except it omits the `infinity`/`inf`/`none` synonyms (finding 7).

### (6) Deviations list completeness/honesty — mostly honest (findings 2, 3, 9, 10)

A.1-A.8 and B in `docs/plans/opencode-native-subagents.md` were checked one by one and are true in code (signatures with `cancel`, `App.depth`/`Config.subagent_depth`, `Session` fields + `unique_id`, `latest_root_for_cwd` + `/resume` child rejection, full child engine consequences incl. 24 steps and read-only prompt-only, system-prompt appendix + `subagent_roles_line` primary filter, `SubagentRun` fields, result text). Gaps: the plan's list does not mention the `SessionPick::Id` child-reopen path that changes desktop/CLI main-session behaviour (finding 2), four unrelated app.rs main-workflow changes in this diff (finding 3), the sync background text change (finding 10), or the follow-up agent-omission behaviour (finding 1).

## Findings

### 1. [major] Follow-up by `sessionID` without an explicit `agent` silently switches the child's agent
- **Where**: `crates/omo-agent/src/app_tools.rs:118-123` (default target applied regardless of follow-up), `app_tools.rs:141-144` (switch when `loaded.active_agent != agent_id`); schema allows it: `crates/omo-core/src/tools.rs:65-75` (`required: ["prompt"]`, `agent` optional).
- **Evidence**: `plan_task_child` resolves `target` from `agent`/`subagent_type`/`category` and otherwise falls back to `"unspecified-low"` (task) or `"explore"` (call_omo_agent) before the `sessionID` branch. The follow-up branch then compares that default-derived `agent_id` with `loaded.active_agent`, and when they differ sets `loaded.active_agent = agent_id` and `reasoning = "auto"`. Because the tool result tells the model `Subagent explore finished (sessionID: ses_...).` (`app_tools.rs:504`) without requiring `agent` again, a natural follow-up `{"sessionID": "...", "prompt": "..."}` will rewrite an `explore` child to `unspecified-low` (or rewrite any child to `explore` through `call_omo_agent`). OpenCode requires `agent` on every call (`docs/plans/opencode-subagent-spec.md` section (a), `subagent.ts:36-50`) so it never has this ambiguity; our optional-`agent` deviation (plan section B) created it and it is not documented.
- **Fix**: On follow-up, if none of `agent`/`subagent_type`/`category` was provided (or was empty), keep `loaded.active_agent` instead of applying the tool default; only switch when the caller explicitly named a different agent. Add a test for `{"sessionID", "prompt"}` without `agent`.

### 2. [major] Child sessions can still be opened/resumed as root sessions via `SessionPick::Id`; depth guard resets and `/resume` rejection is bypassed
- **Where**: `crates/omo-agent/src/app.rs:191` (`SessionPick::Id(id) => store.load(id)...`), `app.rs:240` (`depth: 0` unconditionally), `app.rs:1575-1580` (child rejection only in slash `/resume`), `crates/omo-core/src/session.rs:138` (`Session::new_child` uses `parent.depth + 1`), `app_tools.rs:369` (`SubagentRun.depth = self.depth + 1`).
- **Evidence**: `SessionPick::Id` is used by CLI `--resume <session-id>` (`crates/omo-cli/src/main.rs:680-682, 737-738`) and by the desktop session switch / worker-disconnect reload (`crates/omo-desktop/src/main.rs:635`, `crates/omo-desktop/src/turn.rs:404`). The desktop sidebar is fed by `store.list()` (`crates/omo-desktop/src/main.rs:109-110`), which now includes persisted child sessions because `SessionSummary` was intentionally left without a parent flag (plan A.4). Opening a child that way: (a) bypasses the new `/resume` guard text; (b) sets `App.depth = 0` even when `session.depth` is 1 or 2; (c) any further `task` call from that session records `SubagentRun.depth = 1` while `Session::new_child` assigns `depth = parent.depth + 1` (e.g., 3), desynchronising `Session.depth` from `App.depth` for the guard (`app_tools.rs:112`). Plan A.4/B only mention `/resume` rejection and "no desktop child-session timeline changes"; this user-visible sidebar/reopen path and guard reset are not surfaced.
- **Fix (inside omo-agent, no desktop edit needed)**: either reject `session.parent_id.is_some()` in `App::open` for `SessionPick::Id` (error surfaced by desktop's existing `Err(e)` toast / CLI message) or at minimum initialise `App.depth` from `session.depth` and refuse child sessions on the interactive open path; document the desktop-sidebar consequence in the deviations list either way.

### 3. [minor] Undocumented main-session changes in `app.rs` (outside the plan's deviations list)
- **Where**: `crates/omo-agent/src/app.rs:134-157` (`find_computer_engine` now `OnceLock`-cached, including negative `None`), `app.rs:159-171` + `app.rs:691-696` (`rustc_version_cached` caches `/doctor` probe and no longer checks `out.status.success()`), `app.rs:199-201` (`App::open` now rewrites any resolved `active_agent` to its canonical `id`, not only unknown values), `app.rs:1570-1573` (`/resume` with no args dropped the baseline `.or_else(|| list.first())` fallback, so a session in another cwd/none matching now yields `No session to resume.`).
- **Evidence**: `git diff 4c00e21 -- crates/omo-agent/src/app.rs`; none of these are listed in plan sections A or B. Impact is small but real: a long-lived desktop process that first checks computer-use before the engine appears will report "not found" forever; a failing `rustc --version` with stdout would now report PASS; `/resume` no-arg behaviour changes for cross-cwd stores.
- **Fix**: either revert these unrelated edits or add them to the deviations list; keep the `out.status.success()` check in the rustc probe and avoid caching negative engine results (or re-probe on explicit `/doctor` / `/computer status`).

### 4. [minor] Follow-up `description` updates `SubagentRun.description` but not the child `Session.title`
- **Where**: `crates/omo-agent/src/app_tools.rs:145-153` (follow-up keeps `loaded.title`, uses argument `description` for the plan), `app_tools.rs:370,388` (`SubagentRun.description = plan.description`).
- **Evidence**: Plan R3 maps `description` to "child `Session.title` + `SubagentRun.description`" and R2 mapping says `description` is "same as child title". On follow-up with `description: "new label"`, the persisted child keeps its old title while the new `SubagentRun` reports the new label. Follow-up without `description` is consistent (run uses `loaded.title`).
- **Fix**: either set `loaded.title = description` on follow-up when a non-empty `description` is supplied, or document that follow-up descriptions only relabel the run.

### 5. [minor] Child title can be empty when the prompt's first line is empty and `description` is omitted
- **Where**: `crates/omo-agent/src/app_tools.rs:156-161`; `crates/omo-core/src/util.rs:38-41` (`truncate_chars` returns `""` for empty input); `crates/omo-core/src/session.rs:145-152` (`Session::push` only backfills title when it equals `"New session"`).
- **Evidence**: `plan_task_child` validates `prompt.trim().is_empty()` (so `"\nhello"` passes), then falls back to `prompt.lines().next().unwrap_or(prompt).trim()`, which is `""` for a leading newline, and `truncate_chars("", 60)` returns `""`. `Session::new_child` then stores `title = ""`, and `Session::push` never replaces it because `title != "New session"`. This contradicts the plan's R3 note "(caller guarantees non-empty title before `Session::new_child`)".
- **Fix**: fall back to `prompt.trim().lines().next()` / the first non-empty line, or use `prompt.trim().chars().take(60)` if no non-empty first line.

### 6. [nit] README overstates `call_omo_agent` schema options and omits the `session_id` alias
- **Where**: `README.md:124`; `crates/omo-core/src/tools.rs:76-84` (`call_omo_agent` declares no `category` or `load_skills`); `crates/omo-agent/src/app_tools.rs:118-121,132,164` (handler reads `category`/`load_skills` and `session_id` for both tools).
- **Evidence**: README says "`task` and `call_omo_agent` accept ... `category` ... `load_skills`". Both are accepted at runtime by the shared arm, but only `task` advertises them in its schema; `session_id` (snake_case alias) is accepted in code for both and declared in neither schema. Either add the properties to `call_omo_agent`/both schemas or qualify the README sentence.

### 7. [nit] Policy doc omits accepted `infinity`/`inf`/`none` depth synonyms
- **Where**: `docs/installation-and-model-policy.md:63` vs `crates/omo-core/src/config.rs:116` and `README.md:122`.
- **Evidence**: Parser treats `unlimited|infinity|inf|none` (case-insensitive) as unlimited; policy doc mentions only `unlimited` and `0`. Align the doc with `config.rs:116` (README already lists the synonyms).

### 8. [nit] Primary refusal reports the resolved id, not the raw input on alias/name inputs
- **Where**: `crates/omo-agent/src/app_tools.rs:124-128`; contract text in `docs/plans/opencode-subagent-spec.md` section (a) step 3 (`Agent ${input.agent} cannot run as a subagent`, `subagent.ts:112-113`).
- **Evidence**: `task {"agent": "plan", ...}` (alias of `prometheus` in `crates/omo-core/src/agents.rs:181`) returns `Agent prometheus cannot run as a subagent`, while OpenCode names the raw input. Canonical ids (`sisyphus`, `prometheus`, `atlas`) match exactly as the tests assert. Low impact; keep or adjust for exact parity.

### 9. [nit] `SubagentRun.steps` fallback counts tool calls, so a step-limit exit with parallel calls can exceed 24
- **Where**: `crates/omo-agent/src/app_tools.rs:409-410, 421-425, 461-463, 471`; `crates/omo-agent/src/app.rs:2236-2238` (step-limit exits `Ok(...)` without emitting `Done`).
- **Evidence**: `tool_steps` increments per `ToolCall`, while `Done.steps` counts model requests. When a child reaches the 24-step limit, no `Done` event is emitted, so `steps = done_steps.unwrap_or(tool_steps)` reports the number of tool calls. With one call per response (as in `child_uses_main_turn_step_limit`) both are 24; with multiple calls in a response the run reports >24 and diverges from main-turn semantics.

### 10. [nit] Sync background result text adds `sessionID:` without a deviations entry
- **Where**: `crates/omo-agent/src/app_tools.rs:499-501`; plan A.8 only documents the non-background result text, and B says `run_in_background` "records a completed `BackgroundTask` as today".
- **Evidence**: Previous text was `Background task {id} completed synchronously in this build (single-process runner).\n\n{text}`; new text inserts ` sessionID: {session_id}` before the blank line. Harmless and useful, but list it in the deviations/doc if kept.

## Positive controls checked (no action needed)

- `Ops`/depth guard error ordering matches the plan; no `SubagentRun`, event, or child session is created on refusal (pinned by `primary_refusal_model_lock_and_normalization` assertions `app.subagents.is_empty()` / `events.is_empty()`).
- Child event mapping in `app_tools.rs:411-465` has no branch emitting a non-`Subagent` event to the parent; nested runs never enter root `App.subagents`.
- Child persistence uses unique ids (`util::unique_id`), `latest_root_for_cwd` skips children, and `/resume <id>` rejects children (`app.rs:1575-1580`).
- `SubagentRun` new fields compile through CLI/desktop event matches; `SessionSummary` was left intact as the plan required.
- `native_subagents_tests.rs` serializes env mutations with `ENV_LOCK` and restores `OMO_HOME`/`OMO_CODE_HOME`/`OMO_PLUGINS_DIR`/both depth vars, so no cross-test env bleed was observed across repeated runs.
