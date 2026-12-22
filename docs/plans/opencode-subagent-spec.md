# OpenCode Subagent Feature Contract

Read-only extraction from the vendored `opencode/` mirror, written 2026-12-21 as a
porting reference for `crates/omo-core` and `crates/omo-agent`. Every behavioral
claim cites `path:line` or `path:start-end` relative to this repository; the
`opencode/` paths are the mirror, the `crates/` paths are the Rust app. Within a
paragraph or table row, subsequent `:line` citations and bare filenames refer to
the full path named immediately before them.

## Contract at a glance

| Item | Value | Source |
| --- | --- | --- |
| Tool name | `subagent` | `opencode/packages/core/src/tool/plugin/subagent.ts:19` |
| Inputs | `agent`, `description`, `prompt` (required); `model`, `sessionID` (optional) | `opencode/packages/core/src/tool/plugin/subagent.ts:36-50` |
| Outputs | `{ sessionID, status: "running", output }`; tool `content` is the output text and `metadata` is `{ sessionID, status }` | `opencode/packages/core/src/tool/plugin/subagent.ts:52-56`, `:213-219` |
| Execution model | Always background: returns immediately after admitting the child prompt; completion is delivered later as a `<background-result kind="subagent" ...>` synthetic message on the parent | `opencode/packages/core/src/tool/plugin/subagent.ts:21-34`, `:57-68`, `:182-212`; `opencode/packages/core/src/session/subagent-completion.ts:76-108` |
| Nesting limit | `experimental.subagent_depth`, default `2`; wait-free walk of the parent chain | `opencode/packages/core/src/session/subagent-depth.ts:7-22`; `opencode/packages/schema/src/config/experimental.ts:68-70` |
| Depth error text | `Subagent depth limit reached (${limit}). Increase "experimental.subagent_depth" to allow nested subagents.` | `opencode/packages/core/src/tool/plugin/subagent.ts:106-109` |
| Codemode depth error text | `agent() cannot start agents this deep (limit ${depth}). Increase "experimental.subagent_depth" to allow nested agents.` | `opencode/packages/core/src/tool/plugin/codemode-agents.ts:388-392` |
| Agent modes | `subagent \| primary \| all`; default `primary`; only `primary` is refused as a child; only `subagent` (plus hidden agents) is excluded from top-level selection | `opencode/packages/schema/src/agent.ts:39`, `:53`; `opencode/packages/core/src/tool/plugin/subagent.ts:112-113`; `opencode/packages/core/src/agent.ts:53-54` |
| Child identity | Child session gets `parentID: context.sessionID`, `agent: agent.id`, `model`, `title: description` | `opencode/packages/core/src/tool/plugin/subagent.ts:160-168` |
| Model inheritance | `explicit model ?? agent.model ?? parent.model`, except a parent `persistent` variant is stripped before inheritance | `opencode/packages/core/src/tool/plugin/subagent.ts:138`, `:154-159` |
| Env override | No dedicated env var for `subagent_depth`; use inline JSON via `OPENCODE_CONFIG_CONTENT` (`{"experimental":{"subagent_depth":N}}`) or `OPENCODE_FLAGS` for registry flags only | `opencode/packages/cli/src/server-process.ts:123-135`; `opencode/packages/core/src/config.ts:349-362`; `opencode/packages/core/src/flag/resolve.ts:17-19`, `:33-65`; `opencode/packages/schema/src/config/flag.ts:10-63` |

---

## (a) The `subagent` tool: schema, inputs, outputs, behavior

Source: `opencode/packages/core/src/tool/plugin/subagent.ts`.

### Registration and tool description

- Plugin id is `opencode.tool.subagent`; the tool is registered as `name = "subagent"`
  with `options: { codemode: false }` so it is not offered inside Code Mode scripts
  (`opencode/packages/core/src/tool/plugin/subagent.ts:19`, `:70-89`). Code Mode has
  separate `agent()`/`agent.start()` globals (section c).
- The tool description is generated per call from `waitOffered(flags)` and the
  `subagent_join` flag (`opencode/packages/core/src/tool/plugin/subagent.ts:57-68`, `:89`).
  The base text says the tool “Spawns an agent in a child session to work on the
  specified task”, that subagents always run in the background and return a
  `sessionID` immediately, that new child sessions start with fresh context, and
  that passing the returned `sessionID` continues that child conversation, with a
  follow-up to a running child joining its current run
  (`opencode/packages/core/src/tool/plugin/subagent.ts:57-68`).
- `waitOffered` is true only when `full_codemode`, `codemode_wait`, and not
  `subagent_join` are enabled (`opencode/packages/core/src/tool/wait-guidance.ts:3-6`).

### Input schema

Defined at `opencode/packages/core/src/tool/plugin/subagent.ts:36-50`:

| Field | Type | Required | Contract / prompt text |
| --- | --- | --- | --- |
| `agent` | `string` | yes | “The type of specialized agent to use for this task. If the user asks for a subagent by a name that is not one of the available subagents, they most likely mean a model: pick a suitable agent and pass the name through the model parameter instead.” (`:37-40`) |
| `description` | `string` | yes | “A short 3-5 word label for the task, displayed to the user” (`:41`) |
| `prompt` | `string` | yes | “The task for the subagent to perform” (`:42`) |
| `model` | optional `string` | no | Must be a chat model (`image` and `decision` models cannot run subagents); format `"providerID/modelID"` or `"providerID/modelID#variant"`; prompt says never set it unless the user explicitly asks for a model/variant and to look the ID up with the models tool (`:43-46`) |
| `sessionID` | optional `SessionSchema.ID` | no | “Send a follow-up to an existing subagent, running or finished. Omit to start a new one.” (`:47-49`). IDs are branded strings starting with `ses` (`opencode/packages/schema/src/session-id.ts:5-10`) |

The `execute.before` hook deletes empty-string `model`/`sessionID` fields so
models/clients that send `""` for an unset optional field behave as omitted
(`opencode/packages/core/src/tool/plugin/subagent.ts:224-233`).

### Output schema and return shape

- Declared output: `{ sessionID: SessionSchema.ID, status: "running", output: string }`
  (`opencode/packages/core/src/tool/plugin/subagent.ts:52-56`).
- `backgroundResult(sessionID, wait, join)` builds the output object with
  `status: "running"` and a multi-line `output` string
  (`opencode/packages/core/src/tool/plugin/subagent.ts:21-34`):
  - `join=true` line: `The subagent is working in the background (sessionID: ${sessionID}). You will receive a <background-result kind="subagent"> message when it goes idle.` (`:26`)
  - `join=false` line: `The subagent is working in the background (sessionID: ${sessionID}). You will receive a <background-result kind="subagent"> message when it goes idle, and again after each later round of work.` (`:27`)
  - Always: `DO NOT sleep, poll, proactively check on its progress, or duplicate this subagent's work.` (`:28`)
  - `wait=true`: `Keep working on other tasks, or call \`wait\` when you have nothing else to do.` (`:30`)
  - `wait=false`: `Work on non-overlapping tasks, or briefly tell the user what you launched and end your response.` (`:31`)
  - Always: `To send it follow-ups or change its instructions while it runs, call subagent again with this sessionID.` (`:32`)
- The execute pipeline wraps the output as `{ output, content: output.output, metadata: { sessionID: output.sessionID, status: output.status } }`
  (`opencode/packages/core/src/tool/plugin/subagent.ts:213-219`).

### Execute pipeline, refusal rules, permissions, and exact errors

All of the following are in the `execute` callback at
`opencode/packages/core/src/tool/plugin/subagent.ts:92-212`:

1. **Parent lookup**. `sessions.get(context.sessionID)`; failure becomes
   `Parent session not found: ${context.sessionID}` (`:94-100`).
2. **Depth check**. Calls `SubagentDepth.reached(parent, sessions, config)`
   (`:101-105`). If the result is defined, fails with
   `Subagent depth limit reached (${limit}). Increase "experimental.subagent_depth" to allow nested subagents.`
   (`:106-109`). The error mapping for a failed parent-chain lookup is
   `Parent session not found: ${error.sessionID}` (`:101-104`).
3. **Agent resolution/refusal**. `agents.resolve(input.agent)`; unknown id fails with
   `Unknown agent: ${input.agent}` (`:110-111`); a primary-mode agent fails with
   `Agent ${input.agent} cannot run as a subagent` (`:112-113`).
4. **Permission assert**. Runs `permission.assert` with action `"subagent"`,
   `resources: [agent.id]`, `save: [agent.id]`, and `...Permission.invocation(context)`
   (`:114-120`). `invocation` carries `sessionID`, `agent`, and
   `source: { type: "tool", messageID, id }` (`opencode/packages/core/src/permission.ts:48-53`).
   The assert evaluates rules, denies, allows, or creates a permission request and
   waits for a reply (`opencode/packages/core/src/permission.ts:357-382`). Any error
   becomes `Subagent denied: ${agent.id}` (`opencode/packages/core/src/tool/plugin/subagent.ts:121`).
5. **Existing-session follow-up validation**. When `input.sessionID` is set,
   `sessions.get(input.sessionID)` failure becomes
   `Subagent session not found: ${input.sessionID}` (`:123-133`). If found and
   `existing.parentID !== context.sessionID`, fails with
   `Session ${existing.id} is not a child of the current session` (`:134-137`).
6. **Explicit model override**. `input.model` is resolved with `resolveModelRef`
   (`:138`), which calls `Model.resolveRef` and surfaces its `reason` as a
   `ToolFailure` (`:266-274`; see `opencode/packages/core/src/model.ts:108-136` for
   parse/unavailable/non-chat-model errors: `Invalid model "...". Use "providerID/modelID" or "providerID/modelID#variant".`,
   `Model "..." is not available. Use the models tool to see what is available.`,
   `Model "..." is <an image | a video | a decision> model; subagents need a chat model. Use the models tool to find one.`,
   plus variant errors at `:128-134`).
7. **Follow-up agent/model switching**. For an existing child: if
   `existing.agent !== agent.id`, it calls `sessions.switchAgent`; if a model was
   determined (`override ?? (switched ? agent.model : undefined)`), it calls
   `sessions.switchModel` (`:141-147`). Any failure becomes
   `Failed to switch subagent session: ${existing.id}` (`:148-151`).
   `switchAgent`/`switchModel` publish selection events only when the value actually
   changes (`opencode/packages/core/src/session/session.ts:109-133`).
8. **Model inheritance**. If the parent model's variant is `"persistent"`, the
   inherited ref is rebuilt without the variant; otherwise the full parent model ref
   is inherited (`:154-158`). Final model for a new child:
   `override ?? agent.model ?? inherited` (`:159`).
9. **Child creation**. New child is created with `parentID: context.sessionID`,
   `title: input.description`, `agent: agent.id`, `model` (`:160-168`). A
   `Session.FolderNotFoundError` surfaces its message; other creation failures become
   `Parent session not found: ${context.sessionID}` (`:169-180`).
10. **Running detection and progress**. `running` is true when the existing child is
    in `sessions.active` or its job in `Job.Service` is running (`:184-186`). Emits
    `context.progress({ sessionID: child.id, status: "running" })` (`:187`).
11. **Prompt admission**. A brand-new child gets
    `"You are a subagent spawned by another session.\n" + input.prompt`; a follow-up
    gets the raw `input.prompt` (`:189-195`). A running child is prompted without
    `resume: false` (joining its current run); a non-running child is prompted with
    `resume: false` so the job start owns waking it (`:196`; `Session.prompt` wakes
    unless `resume === false` at `opencode/packages/core/src/session/session.ts:194-208`). Prompt failure becomes
    `Failed to prompt subagent: ${child.id}` (`:198-202`).
12. **Background job + recovery metadata**. Calls `subagents.start` with
    `{ kind: "subagent", parentSessionID: context.sessionID, childSessionID: child.id, agent: agent.name, description: input.description }`
    (`:204-211`). `SubagentJob.start` starts a background job keyed by the child
    session ID, title = description, resumes the child, awaits held state, and cancels
    by stopping only the caller/cancelled tree (`opencode/packages/core/src/session/subagent-job.ts:56-90`).
13. **Immediate return**. Returns `backgroundResult(...)` (`:212`).

### Completion delivery on the parent

The parent receives a synthetic message rendered as
`<background-result kind="subagent" sessionID="..." state="..." description="...">...</background-result>`
(`opencode/packages/core/src/session/subagent-completion.ts:76-108`, especially
`:95-106`; tag wrapper at `opencode/packages/core/src/session/background-result.ts:3-5`). `state` is the job status (`completed`/`error`/`cancelled`), or
`running` when a completed report still has outstanding background items (`:92-96`).
Body text joins assistant text parts with a blank line, falling back to
`Subagent completed without a text response.` (`:10`, `:30-44`). The synthetic
message metadata is `{ source: "subagent", childID, agent, state }` (`:105`).
`subagent_join` disables the still-running list and `state="running"` in reports
(`:92-93`).

### Available-subagents appendix and hooks

On session `context`, `compaction`, and `generate` hooks
(`opencode/packages/core/src/tool/plugin/subagent.ts:260-262`), the tool appends
an `Available subagents:` list to its description (`:235-258`). Filter:

- `agent.mode !== "primary"` (`:243-244`)
- `!agent.hidden` (`:245`)
- `Permission.evaluate("subagent", agent.id, selected.permissions).effect !== "deny"` (`:246`)

Sorted by `agent.id`, then rendered one per line as
`- ${agent.id}: ${agent.description ?? "This subagent should only be called when explicitly requested."}`
(`:248-257`). If none are available the description is unchanged (`:249`).

---

## (b) Nesting depth, config, and environment overrides

### Algorithm

`opencode/packages/core/src/session/subagent-depth.ts` (23 lines):

- `reached(parent, sessions, config)` returns the configured limit when another
  generation of children would exceed it, otherwise `undefined`
  (`:7-22`).
- Limit: `Config.latest(yield* config.entries(), "experimental")?.subagent_depth ?? 2`
  (`:13`). `Config.latest` returns the value from the last config document that sets
  the key (`opencode/packages/core/src/config.ts:35-38`).
- Walk (`:14-20`): starting at `parent`, loop `depth = 0 .. limit-1`; if the current
  session has no `parentID`, return `undefined` (allowed); load the parent with
  `sessions.get(current.parentID)`; if absent return `undefined`; otherwise advance
  to the parent. If the loop completes, return `limit` (blocked) (`:15-21`).
- Effective meaning: default `limit = 2` allows a root session (depth 0) to spawn a
  child (depth 1) and that child to spawn a grandchild (depth 2); a depth-2 session
  would create depth 3 and is refused. Setting `subagent_depth: 0` makes the loop
  empty and returns `0` immediately, so every session is refused, because `0` is not
  `undefined` (`:15-21`, checked by `limit !== undefined` in
  `opencode/packages/core/src/tool/plugin/subagent.ts:106`).

### Config schema and normalization

- Schema: `subagent_depth: NonNegativeInt.pipe(optional)` with description
  `Maximum subagent nesting depth. Defaults to 2.`
  (`opencode/packages/schema/src/config/experimental.ts:68-70`).
- Must live under `experimental`: top-level `"subagent_depth"` is in
  `unsupportedTopLevel` (`opencode/packages/core/src/config/normalize.ts:46`), and
  `normalizeExperimental` decodes every `ConfigExperimental.Info` field present under
  `experimental` (`opencode/packages/core/src/config/normalize.ts:496-527`,
  especially `:518-522`).
- Example document that works: `{ "experimental": { "subagent_depth": 1 } }`
  (used by the test at `opencode/packages/core/test/tool-subagent.test.ts:374`).

### Environment variables

- **No dedicated env var exists for `subagent_depth`** in the mirrored scopes
  (`opencode/packages/core/src`, `opencode/packages/schema/src`,
  `opencode/packages/cli/src`); scoped greps for `SUBAGENT_DEPTH` /
  `OPENCODE_EXPERIMENTAL_SUBAGENT_DEPTH` return no matches. There is no generic
  `OPENCODE_EXPERIMENTAL_*` mapping in core config loading either.
- The only env path to set the config value is inline config content:
  - `OPENCODE_CONFIG_CONTENT` is passed as `config.content`
    (`opencode/packages/cli/src/server-process.ts:123-135`), parsed as an inline
    document with source `OPENCODE_CONFIG_CONTENT`
    (`opencode/packages/core/src/config.ts:349-362`), and placed in the `above`
    layer (high priority alongside managed settings) (`opencode/packages/core/src/config.ts:434-448`).
  - `OPENCODE_CONFIG` selects an explicit config file
    (`opencode/packages/cli/src/server-process.ts:133`; discovery records it as
    `explicit` at `opencode/packages/core/src/config/discovery.ts:167`).
  - `OPENCODE_CONFIG_DIR` changes the global config directory
    (`opencode/packages/cli/src/index.ts:162`;
    `opencode/packages/cli/src/server-process.ts:123-124`; discovery reads
    `global.config` at `opencode/packages/core/src/config/discovery.ts:90-93`).
- `OPENCODE_FLAGS` is only for the `ConfigFlag.registry` flags
  (`opencode/packages/core/src/flag/resolve.ts:13-19`, `:33-65`); the registry
  (`opencode/packages/schema/src/config/flag.ts:10-63`) contains **no**
  `subagent_depth` key. It does contain subagent-related flags:
  `full_codemode` (`:22`), `codemode_wait` (`:23-24`), `subagent_join` (`:25-26`),
  `codemode_agents` (`:31-32`), `compaction_jobs` (`:42-43`).
  Resolution order is `OPENCODE_FLAGS` env override > `experimental.<key>` config >
  `all_flags: true` wildcard > build default (`opencode/packages/core/src/flag/resolve.ts:53-64`).
- Desktop sidecar code only sets unrelated `OPENCODE_EXPERIMENTAL_ICON_DISCOVERY`
  and `OPENCODE_EXPERIMENTAL_FILEWATCHER` (`opencode/packages/desktop/apps/desktop/src/workspace/servers/sidecar/shell_env.rs:95-96`).

---

## (c) Code Mode `agent()`, `agent.start()`, and `llm()` behavior

Source files: `opencode/packages/core/src/tool/plugin/codemode-agents.ts` and
`opencode/packages/core/src/codemode/agents.ts`.

### Availability and globals

- The whole plugin is gated on the `codemode_agents` flag
  (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:64-69`; flag text at
  `opencode/packages/schema/src/config/flag.ts:31-32`). `full_codemode` additionally
  decides whether a script can resume as a background job
  (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:68-69`).
- The `agents` Code Mode extension exposes `agent` (a durable function with
  `.start`, plus `.properties.start` for `agent.start`) and `llm`
  (`opencode/packages/core/src/codemode/agents.ts:302-403`). Only the `agent` and
  `agent.start` and `llm` globals are added; the tool-level `subagent` tool is
  disabled in codemode (`opencode/packages/core/src/tool/plugin/subagent.ts:88`).
- Default `agent` role is `"general"` (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:45`,
  `:393`). The in-script guide documents `await agent(prompt, { schema?, agent?, model?, label?, retries? })`,
  `agent.start({ agent?, model?, label? })`, worker methods
  `w.ask(message, { schema?, retries? })`, `w.jobs()`, `w.stop()`, `w.close()`,
  and `llm(prompt, { schema?, system?, model?, label?, retries? })`
  (`opencode/packages/core/src/codemode/agents.ts:244-275`, especially `:248-252`).
- Option schemas: `Retries = Int 0..3` (`opencode/packages/core/src/codemode/agents.ts:578`);
  `StartOptions { agent?, model?, label? }` (`:580-584`);
  `AskOptions { schema?, retries? }` (`:586-589`);
  `AgentOptions` merges both (`:591`);
  `LlmOptions { model?, system?, label?, schema?, retries? }` (`:593-599`).
  Unknown option keys are errors (`onExcessProperty: "error"` at `:601-615`), and the
  prompt must be a non-empty string (`:617-626`). Error text:
  `${name}() options are invalid (valid options: ${keys}): ...` (`:611-614`) or
  `${name}(prompt, options?) needs a non-empty prompt string.` (`:623-624`).
  `schema` must be a JSON Schema object; non-object roots are wrapped as
  `{ value }` and unwrapped on return (`:430-463`, `:465-474`).

### `agent()`: prepare, start, wait, cancel

- **prepareChild** (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:379-405`):
  1. Loads parent `sessions.get(execution.sessionID)` (`:387`).
  2. Checks the same depth guard `SubagentDepth.reached(parent, sessions, config)`;
     if defined fails with
     `agent() cannot start agents this deep (limit ${depth}). Increase "experimental.subagent_depth" to allow nested agents.`
     (`:388-392`). (Note: this wording differs from the `subagent` tool's wording.)
  3. Resolves `input.agent ?? "general"`; unknown fails with
     `Unknown agent: ${input.agent ?? "general"}` (`:393-394`).
  4. Refuses `mode === "primary"` with `Agent ${info.id} cannot run as a subagent`
     (`:395`).
  5. Asserts permission action `"subagent"`, `resources: [info.id]`,
     `save: [info.id]`, `...Permission.invocation(execution)` (`:396-401`).
  6. Model: `input.model === undefined ? (info.model ?? parent.model) : resolveModelRef(models, input.model)`
     (`:402-403`). Unlike the `subagent` tool, this path does not strip a
     `persistent` variant from `parent.model`.
- **startAgent** (`:408-448`): creates a child session with a new `SessionSchema.ID`,
  and stores a `codemodeAgent` metadata marker `{ childID, structured, kind: "agent", runID?, schema?, wrapped? }`
  (`:414-429`; marker key `codemodeAgent` and `structured_output` tool name at
  `opencode/packages/core/src/codemode/agents.ts:22-26`). Child fields:
  `parentID: parent.id`, `title: input.label ?? title(input.prompt)` (first prompt
  line truncated to 60 chars; `:922-925`), `agent: info.id`, `model`, inherited
  parent metadata plus the marker, and permissions = parent permissions plus
  `{ action: "structured_output", resource: "*", effect: "allow" }` when a schema
  is used (`codemode-agents.ts:430-443`). It prompts the child with `frame(...)`
  and returns `{ childSessionID }` (`:445-447`). `frame` injects
  “You are a subagent started by a Code Mode script. The script reads your response
  as data as soon as you stop; no person reads it.”, task-only instructions, optional
  background-wait warning, and either structured-output instructions or
  “End with the result itself as your final message” (`:930-945`).
- **`structured_output` tool** (`:42-43`, `:102-134`; name at
  `opencode/packages/core/src/codemode/agents.ts:26`): only schema children see it through a session
  `context`/`compaction`/`generate` hook that deletes the tool when the child has no
  structured marker and sets its input schema otherwise (`codemode-agents.ts:136-149`).
  Errors: `structured_output must be called directly, not inside execute.` (`:113-116`),
  `structured_output only works in an agent started by a Code Mode script with a schema.`
  (`:118-121`), invalid stored schema (`:123-124`), and
  `The result does not match the required schema:\n...\n\nCall structured_output again with a corrected result.`
  (`:126-129`). On success returns `"Result recorded and returned to the script."`
  (`:130`).
- **waitAgent** (`:450-615`): reconnects to the child, reads durable history after a
  suspend, and handles both legacy join-off and `subagent_join`-on paths
  (`:452-463`, `:545-607`). Key behaviors:
  - Only one result read per attempt is anchored to the latest task prompt, so a
    retry never reads an earlier attempt (`:495-543`, `:360-375`).
  - Retries (`:507-514`): failed attempts resend the task while recorded task prompts
    are `<= retries` and the error is not a usage/rate limit; an `"aborted"` turn is
    rejected and never retried (`:516-521`).
  - Structured-result miss: sends one reminder
    `You ended without calling structured_output. Call it now with your result, and do nothing else.`
    (`:50`, `:559-573`, `:589-606`), then fails with
    `The agent finished without returning a result that matches the schema (session ${sessionID}).`
    (`:52-56`).
  - Join-off requires waiting for child background work: `awaitScripts` for a
    backgrounded full-Code-Mode script (`:47-48`, `:471-493`). Join-on uses
    `awaitQuiescence` to wait for all non-persistent jobs, pending notices, and active
    descendants (`:224-342`, `:575-607`).
  - On success or terminal failure, `closeAgent` marks the marker closed and stops
    its tree; external interrupts are not closed because a suspend detaches the wait
    (`:344-358`, `:608-614`). `cancelAgent` closes the child on a real abort
    (`:617-623`).
- **Rate/usage limit circuit breaker**: `CallError` carries `limit: boolean`
  (`opencode/packages/core/src/codemode/agents.ts:194-198`); the first limit error
  marks the whole script run stopped and later `agent`/`llm` calls fail with
  `${kind}() was not started: an earlier call hit a limit (${stopped}).`
  (`opencode/packages/core/src/codemode/agents.ts:510-515`, `:517-526`, `:531-542`). Limit detection is the
  regex `/rate-limit|quota|-limit$/` on the session error type
  (`codemode-agents.ts:914`).

### `agent.start()` worker path

- `start` (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:625-817`) calls
  the same `prepareChild`, then creates a `kind: "worker"` child marker (`:631-653`),
  always allowing `structured_output` in its permissions (`:650-652`), registers a
  worker handle, and exposes `runAsk` for turns (`:688-753`). Workers keep their
  history across `w.ask` calls; `agent()` instead is one durable call whose result
  is awaited and whose child is closed when done (`codemode-agents.ts:245-275`).
- Handle methods (`opencode/packages/core/src/codemode/agents.ts:554-576`):
  `id`, `ask(message, options?)`, `jobs()`, `stop()`, `close()`. A worker belongs to
  the script that started it and is closed when that script ends; closed workers stay
  readable but cannot be prompted (`opencode/packages/core/src/codemode/agents.ts:268-269`, `:734-735`).
- `w.jobs()` returns running `shell`/`codemode` jobs of the worker
  (`codemode-agents.ts:755-787`, shape at `opencode/packages/core/src/codemode/agents.ts:170-177`).
- Worker `onStop`: with `subagent_join` stops the tree; otherwise cancels inbox,
  interrupts, and waits (`codemode-agents.ts:795-805`). `onClose` marks closed and
  stops the tree (`:806-810`).

### `llm()`

- `llm` makes one stateless model call with no tools or history
  (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:819-874`;
  `opencode/packages/core/src/codemode/agents.ts:250`). It resolves `input.model` via `resolveModelRef` or uses
  `parent.model` with `lowVariant` picking `low`/`minimal`/`none` unless the ref
  already names a variant (`codemode-agents.ts:823-832`, `:900-910`), runs with
  `context.resolveModel(..., { kind: "generate", agent })` where agent is
  `parent.agent ?? Agent.defaultID` (`:828-832`), and retries schema mismatches up to
  `LLM_ATTEMPTS = 3` (`:46`, `:856-873`). Failure text:
  `llm() did not return a value that matches the schema after 3 attempts:\n...`
  (`:869-871`). It records usage on the parent session (`:847-851`).

---

## (d) Agent modes: `primary`, `subagent`, `all`

### Schema and defaults

- `mode` is `Schema.Literals(["subagent", "primary", "all"])`
  (`opencode/packages/schema/src/agent.ts:39`; config counterpart
  `opencode/packages/schema/src/config/agent.ts:10`).
- Agent info fields: `id`, `name`, `model?`, `request`, `system?`, `instructions?`,
  `description?`, `mode`, `hidden`, `color?`, `steps?`, `permissions`
  (`opencode/packages/schema/src/agent.ts:23-44`). `Agent.Info.default(id)` defaults to
  `mode: "primary"`, `hidden: false`, with a permissive default ruleset plus
  `.env`/`.env.*` ask and `.env.example` allow (`:47-62`, mode at `:53`).
- Config overrides accept `mode`, `hidden`, `disabled`, `steps`, `permissions`,
  `model`, `request`, `system`, `description`, `color` (`opencode/packages/schema/src/config/agent.ts:12-27`);
  `disabled: true` removes an agent (`opencode/packages/core/src/config/plugin/agent.ts:74-80`).
  Configured `mode`/`hidden` are applied to the runtime agent
  (`opencode/packages/core/src/config/plugin/agent.ts:95-100`).
- Legacy markdown files: `{agent,agents}/**/*.md` load with `primary: false` and
  `{mode,modes}/*.md` force `mode: "primary"`
  (`opencode/packages/core/src/config/plugin/agent.ts:22-25`, `:190-193`). Legacy V1
  top-level `mode` agents migrate to `mode: "primary"`
  (`opencode/packages/core/src/config/normalize.ts:153-155`).

### Built-in agents

Registered in `opencode/packages/core/src/plugin/agent.ts:62-125`:

| Agent id | Mode | Hidden | Notes | Source |
| --- | --- | --- | --- | --- |
| `build` (`Agent.defaultID`) | `primary` | no | Default agent, name “Build”; adds `question` allow | `opencode/packages/core/src/agent.ts:13`; `opencode/packages/core/src/plugin/agent.ts:63-68` |
| `general` | `subagent` | no | General-purpose parallel worker; `question` denied | `opencode/packages/core/src/plugin/agent.ts:70-76` |
| `explore` | `subagent` | no | Read-only search specialist; deny-all plus read/shell/grep/glob/webfetch/websearch allow, `.env` ask, `subagent: * deny`; `execute` allow only when `full_codemode` | `opencode/packages/core/src/plugin/agent.ts:8-18`, `:78-102` |
| `compaction` | `primary` | yes | Internal compaction agent | `opencode/packages/core/src/plugin/agent.ts:104-108` |
| `title` | `primary` | yes | Internal title agent, deny-all | `opencode/packages/core/src/plugin/agent.ts:110-116` |
| `summary` | `primary` | yes | Internal summary agent, deny-all | `opencode/packages/core/src/plugin/agent.ts:118-124` |
| `plan` | `primary` | no | Plan mode agent | `opencode/packages/core/src/plugin/plan.ts:28-37` |

### Runtime mode rules

- **Top-level selection / default**: `selectable = agent && agent.mode !== "subagent" && !agent.hidden`
  (`opencode/packages/core/src/agent.ts:53-54`). Default selection prefers the
  configured default if selectable, else `build`, else the first selectable agent
  (`:55-64`). `list()` puts the selected agent first (`:65-70`). `resolve(id)` looks up
  a specific id or falls back to the selected default (`:99-102`); `select(id)`
  returns `{ id, info }` or the selected default (`:103-107`).
- **As a subagent (`subagent` tool)**: only `mode === "primary"` is refused
  (`opencode/packages/core/src/tool/plugin/subagent.ts:112-113`); so `subagent` and
  `all` are runnable, `primary` is not. Advertised available subagents additionally
  require `mode !== "primary"` and `!hidden` and not permission-denied
  (`:241-247`).
- **As a Code Mode `agent()` child**: only `mode === "primary"` is refused
  (`opencode/packages/core/src/tool/plugin/codemode-agents.ts:395`).
- **Hidden**: hidden agents are excluded from top-level selection
  (`opencode/packages/core/src/agent.ts:54`) and from the available-subagents list
  (`opencode/packages/core/src/tool/plugin/subagent.ts:245`), but the `subagent`
  execute path itself checks only `agent.mode === "primary"` (`:110-121`), so a
  hidden non-primary agent resolved by explicit id is not rejected at that check.
- **Other mode-sensitive surfaces**: cross-session agent spawning requires
  `!agent.hidden && agent.mode !== "subagent"` (`opencode/packages/core/src/tool/plugin/cross-session.ts:106`);
  slash/command agents can be selected when the command or agent is a subagent
  (`opencode/packages/core/src/config/plugin/command.ts:75`).

### Mode capability matrix

| Mode | Top-level selectable/default? | Runnable via `subagent` tool? | Runnable via codemode `agent()`? | In “Available subagents” list? |
| --- | --- | --- | --- | --- |
| `primary` | yes (unless `hidden`) | no (`subagent.ts:112-113`) | no (`codemode-agents.ts:395`) | no (`subagent.ts:243-244`) |
| `subagent` | no (`agent.ts:53-54`) | yes | yes | yes (unless `hidden`/denied, `subagent.ts:244-246`) |
| `all` | yes (unless `hidden`) | yes | yes | yes (unless `hidden`/denied) |

---

## (e) Child-session inheritance: `parentID`, agent, model, reasoning

### Session schema

`opencode/packages/schema/src/session.ts:31-63` (re-exported by
`opencode/packages/core/src/session/schema.ts:1-10`):

- `parentID: ID | undefined` (`session.ts:34`)
- `agent: Agent.ID | undefined` (`:40`)
- `model: Model.Ref | undefined` (`:41`)
- `metadata?: SessionMetadata` (`:59`)
- `permissions?: Permission.Ruleset`, evaluated after the agent's rules, last match
  wins (`:60-61`)

`Model.Ref` is `{ id: Model.ID, providerID: Provider.ID, variant?: Model.VariantID }`
(`opencode/packages/schema/src/model.ts:20-25`). Parse format is
`providerID/modelID` or `providerID/modelID#variant`
(`opencode/packages/schema/src/model.ts:27-44`). Reasoning effort is carried in the
optional `variant`: effort values are `low`, `medium`, `high` (and provider-specific
lists) mapped to settings such as `reasoningEffort` (`opencode/packages/core/src/variant.ts:44`,
`:51-54`, `:65`, `:107-110`, `:128-131`). The special `persistent` variant sets
response reasoning effort to `disabled` (`variant.ts:119-123`) and maps to
`{ effort: "disabled" }` on the way to the model
(`opencode/packages/core/src/session/runner/to-llm-message.ts:337`).

### What the `subagent` tool writes to the child

- New child creation (`opencode/packages/core/src/tool/plugin/subagent.ts:160-168`):
  - `parentID: context.sessionID` (calling session)
  - `title: input.description`
  - `agent: agent.id` (resolved id of `input.agent`)
  - `model` computed as above
- **Model/reasoning precedence** (`subagent.ts:138`, `:154-159`):
  1. explicit `input.model` (validated chat model via `Model.resolveRef`)
  2. else `agent.model` (the agent's configured model)
  3. else `parent.model`, with variant stripped only when
     `parent.model?.variant === "persistent"` (`:154-158`). All other variants
     (reasoning effort) are inherited unchanged.
- **Follow-up** (`subagent.ts:141-152`): if the resolved agent differs from
  `existing.agent`, the child is switched to the new agent; the model passed to
  `switchModel` is `override ?? (switched ? agent.model : undefined)`. Thus an
  explicit model always wins, a switched agent applies the agent's configured model,
  and an unchanged agent with no override keeps the child's current model.
- **Prompt context**: a new child starts with fresh conversation history (only its
  own system prompt/instructions and the single user prompt); the prompt is prefixed
  with `"You are a subagent spawned by another session.\n"` only for a new child
  (`subagent.ts:189-195`; description `:66`). Follow-ups do not re-add the prefix
  (`:195`).
- **Session.create inheritance** (`opencode/packages/core/src/session.ts:323-378`):
  - Requires either `location` or an existing `parentID` (`:96-107`, `:332-333`).
  - Parent must exist (`NotFoundError`) and its folder must exist
    (`FolderNotFoundError`) (`:327-330`).
  - Location is inherited from the parent (`:331`).
  - `SessionEvent.Created` carries `parentID`, `location`, `subpath`, `title`,
    `agent`, `metadata: input.metadata ?? parent?.metadata`,
    `permissions: input.permissions ?? parent?.permissions`, and `model: input.model`
    (`:335-355`, especially `:343-352`).
  - Working directory (`SessionCwd`) is inherited from the parent when `input.cwd`
    is omitted (`:373-376`).
  - Child therefore inherits parent metadata, permissions, location, and cwd unless
    the caller supplies its own; it does **not** inherit parent messages (fresh
    context), and agent/model are explicit inputs (`subagent.ts:160-168`).

---

## (f) Desktop timeline subagent display semantics (brief)

The desktop host adapter is
`opencode/packages/desktop/apps/desktop/src/session/timeline/subagents.rs`, backed
by the `opencode-feature-subagents` crate
(`opencode/packages/desktop/features/subagents/src/`).

- **What counts as running**: a subagent runs while its child session or any session
  below it is running, or while its tree still has a background job
  (`opencode/packages/desktop/features/subagents/src/lib.rs:5-7`). Descendant checks
  walk loaded `parent` links up to 32 steps (`lib.rs:247-260`); the adapter mirrors
  this over `SessionInfo.parent` (`subagents.rs:534-539`).
- **Slots/state**: `SHELLS`, `WORKING_JOBS`, `ACTIVITY_CLOCK`, and
  `SUBAGENT_FAILURES` are registered eagerly in the desktop host; the activity
  popover/split sits behind `#[rune::split("subagents")]`
  (`opencode/packages/desktop/apps/desktop/src/session/timeline/subagents.rs:1-9`,
  `:42-50`; feature registration `:579-640`).
- **Running list derivation**: `running_subagents_rc` starts from currently running
  sessions plus owners of running jobs' ancestors, keeps descendants of the queried
  session (excluding the session itself), and builds `Running` entries
  (`opencode/packages/desktop/features/subagents/src/cache.rs:393-398`, `:442-475`).
  Name/label come from the latest `task` or `subagent` tool call in the parent's
  transcript (child session id, `agent_or_subagent_type`, title), falling back to
  the child `SessionInfo` (`cache.rs:349-370`, `:455-470`); entries are sorted by
  `(started, session)` oldest first (`:476`). `Running` holds
  `{ session, agent, label, started }`
  (`opencode/packages/desktop/features/subagents/src/lib.rs:45-52`).
- **Display**: the composer capsule shows counts of subagents, scripts/media, and
  shells and is hidden when background activity is disabled
  (`lib.rs:365-410`; adapter delegation
  `subagents.rs:145-176`, `:397`). Rows show a provider glyph when known, a
  waiting/failed status dot (`lib.rs:692-695`; host callbacks `:158-165`, adapter
  `subagents.rs:403-415`), the model tooltip (model name plus capitalized variant,
  provider) (`lib.rs:714-724`), and the agent name badge except for the default
  `general` agent, whose row shows only the task label (`lib.rs:687-713`).
  `SubagentModel` carries `provider`, `provider_icon`, `name`, `variant`
  (`lib.rs:54-62`).
- **Target resolution**: a timeline target is `Confirmed(id)`, `Unconfirmed(id)`
  (accepted only if verified as a child via `SessionInfo.parent` or a parent
  transcript `task`/`subagent` call's `meta_session_id` / finished notice),
  `ByTitle(description)` (newest child whose title starts with the description), or
  none (`lib.rs:293-352`; adapter fallback at `subagents.rs:179-214`).
- **Navigation**: opening a child session records/loads its `SessionInfo` with
  `parent` and `agent` then opens it (`subagents.rs:353-368`, `:421-424`); a child
  session page shows a reply status bar and Escape returns to the parent
  (`subagents.rs:340-350`, `:555-565`; escape layer `:595-600`;
  feature `lib.rs:274-291`).

---

## (g) Port recommendations for the Rust app (`crates/omo-core`, `crates/omo-agent`)

### Current Rust baseline (for comparison)

- The main loop is a single synchronous `Session` in `App`
  (`crates/omo-agent/src/app.rs:96-116`), with `run_turn_internal` looping up to 24
  steps, building one request from `session.messages`, then executing each tool call
  synchronously and pushing the tool result as a message
  (`crates/omo-agent/src/app.rs:2094-2225`, especially `:2125-2150`, `:2178-2201`).
  `execute_tool` gates on plugins and dispatches to stateful tools or filesystem
  tools (`crates/omo-agent/src/app.rs:2227-2257`).
- Delegation is synchronous: `run_subagent` runs up to a hard 12-step loop calling
  `provider.complete`, filtering allowed tools (`crates/omo-agent/src/app_tools.rs:77-137`).
  `task`/`call_omo_agent` resolve `subagent_type` or `category`, build a system
  prompt, record a `SubagentRun`, and run to completion inline; even
  `run_in_background` completes synchronously and returns the result text plus a
  note that this build is single-process (`app_tools.rs:337-485`, especially
  `:388-402`, `:429-463`; `SubagentRun` at `app.rs:42-54`; event
  `AgentEvent::Subagent` at `app.rs:20-32`).
- The tool catalog exposes `task`, `call_omo_agent`, `background_output`,
  `background_cancel` with `prompt`, `category`, `subagent_type`, `load_skills`,
  `run_in_background` (`crates/omo-core/src/tools.rs:65-82`).
- Agent specs have `id`, `name`, `kind` (`agent`/`category`), `description`,
  `reasoning`, locked `model_id`/`model_display`, `read_only`, `can_delegate`,
  `prompt` (`crates/omo-core/src/agents.rs:5-17`); built-ins are listed at
  `:82-109` and built at `:111-149`; lookup/aliases at `:151-183`.
- Only one model exists by product decision (`crates/omo-core/src/model.rs:1-43`);
  `resolve_model` rejects anything else (`:53-87`); reasoning is a separate string
  level normalized by `normalize_reasoning` (`:90-111`).
- `Config` has `raw`, profile/model, `reasoning`, category/agent overrides, plugin
  overrides, telemetry, sources/notes — no wave/depth flag
  (`crates/omo-core/src/config.rs:90-111`, loaded from `omo.jsonc`/`omo.json` and
  `.omo/omo.jsonc`/`.omo/omo.json` at `:245-341`). `AgentOverride` has `model`,
  `reasoning`, `prompt_append`, `disable` (`:90-96`).
- `Session` has `id`, `title`, `cwd`, messages, automaton, goal, `model_id`,
  `reasoning`, `active_agent`, todo, `meta`, redo stack — no `parentID` and no
  per-session agent/model ref (`crates/omo-core/src/session.rs:86-105`, `:107-127`).
  Sessions persist one JSON file per session plus `_index.json`
  (`:226-312`). There is no permission system in `crates/omo-core` or
  `crates/omo-agent` (scoped grep for `permission` finds only UI text).
- Desktop-specific subagent UI (`crates/omo-desktop/src/main.rs`,
  `crates/omo-desktop/src/turn.rs`) is owned by another session and is out of scope
  here; it currently tracks `live_subagents` and a `Subagents` right tab
  (`crates/omo-desktop/src/main.rs:253`, `:179-215`).

### Feature-by-feature table

Legend for **Main-workflow change**: “Yes” means implementing it faithfully requires
changing `App.run_turn_internal` / `execute_tool` / `execute_stateful_tool` or the
session data model; “No” means it can be added behind existing boundaries; “Defer”
means no current main-session change if hidden behind an internal API.

| # | OpenCode option/feature | OpenCode contract (citations) | Current Rust app (citations) | Port recommendation | Main-workflow change |
| --- | --- | --- | --- | --- | --- |
| 1 | Tool name and input schema (`agent`, `description`, `prompt`, optional `model`, optional `sessionID`) | `opencode/packages/core/src/tool/plugin/subagent.ts:19`, `:36-50` | `task`/`call_omo_agent` have `prompt`, `category`, `subagent_type`, `load_skills`, `run_in_background` (`crates/omo-core/src/tools.rs:65-76`) | Add a `subagent` tool spec with `agent`/`description`/`prompt`/optional `model`/optional `sessionID`; keep `task`/`call_omo_agent` as compatibility aliases that map `subagent_type`→`agent` and build a short description from the prompt. Populate `description` in `SubagentRun` for panel labels (`app.rs:42-54`) | Yes (tool schema + dispatcher branch in `execute_stateful_tool`) |
| 2 | Always-background result `{sessionID, status:"running", output}`; immediate return | `subagent.ts:21-34`, `:52-56`, `:57-68`, `:212-219` | Synchronous `run_subagent` returns final text; `run_in_background` still blocks and returns text (`crates/omo-agent/src/app_tools.rs:77-137`, `:449-462`) | Either (a) implement a real child job table + immediate `{sessionID,status:"running",output}` return, or (b) intermediate: keep synchronous execution but return an OpenCode-shaped object with a generated child id and explicit “synchronous build” note. Choose (a) only if async children are wanted | Yes for (a): tool loop must not block and must later inject a result |
| 3 | Follow-up by `sessionID`, parent-ownership check, agent/model switching | `subagent.ts:123-152`, `:189-196`; `opencode/packages/core/src/session/session.ts:109-133` | No child sessions; `subagents` is an in-memory `Vec<SubagentRun>` only (`crates/omo-agent/src/app.rs:42-54`, `:115`); single session (`app.rs:96-116`) | Store child sessions as normal `Session` records with `parent_id`, `agent`, `model`/`reasoning`, `title`; on `sessionID`, verify `parent_id == current id`, continue the child message history, and switch stored agent/model/reasoning. Reject unknown or foreign ids with the exact messages | Yes: adds child-session lifecycle and persistence fields to `omo-core::session::Session` / `SessionStore` (`session.rs:86-105`, `:226-312`) |
| 4 | Depth limit `experimental.subagent_depth` (default 2) and exact error text | `opencode/packages/core/src/session/subagent-depth.ts:7-22`; `opencode/packages/schema/src/config/experimental.ts:68-70`; `opencode/packages/core/src/tool/plugin/subagent.ts:101-109` | No depth setting or parent chain (`crates/omo-core/src/config.rs:90-111`; `session.rs:86-105`) | Add `subagent_depth: usize` (default 2) to parsed native config (accept `experimental.subagent_depth` and `[native]` equivalent), store `parent_id` on sessions, walk ancestors with the same loop, and return `Subagent depth limit reached (N). Increase "experimental.subagent_depth" to allow nested subagents.` Also refuse depth 0 | Yes: config field + pre-spawn check in tool dispatch |
| 5 | Primary-agent refusal (`mode: primary`) and modes `subagent`/`primary`/`all` | `opencode/packages/schema/src/agent.ts:39`, `:53`; `opencode/packages/core/src/tool/plugin/subagent.ts:112-113`; `opencode/packages/core/src/agent.ts:53-54`; `opencode/packages/core/src/plugin/agent.ts:63-124` | `AgentSpec` uses `kind: agent/category` + `read_only`/`can_delegate` (`crates/omo-core/src/agents.rs:5-17`, `:82-109`); no mode/hidden | Add `mode` (default `primary` or map `sisyphus`→primary, `sisyphus-junior`/`explore`/read-only named agents→`subagent` and categories→`all`) and `hidden`; refuse primary in `subagent`/`agent()`; filter top-level `/agent` selection (`app.rs:176-178`, `agents.rs:151-183`). Keep `can_delegate` as a separate policy | Yes: active-agent selection and tool checks must consult `mode` |
| 6 | Permission assert on subagent use (`action: "subagent"`, resource = agent id, save = agent id) | `subagent.ts:114-121`; `permission.ts:48-53`, `:357-382` | No permission model (`crates/omo-core/src` has no permission module; only plugin on/off gate in `app.rs:2227-2257`) | If parity matters, add a small permission ruleset on `AgentSpec`/`Session` and evaluate `subagent` action per target agent; initially allow-by-default and deny when agent rules say so. Otherwise document the deviation | Yes (new check in tool execution) |
| 7 | Available-subagents appendix (filter not primary, not hidden, not denied; sorted; fallback description) | `subagent.ts:235-262` | System prompt mentions agent list and `subagents` panel; task schema hard-codes examples (`crates/omo-core/src/tools.rs:65-71`; `app.rs:2048-2063`; `agents.rs:82-109`) | Generate the available-subagents block from `agents` (exclude primary/hidden/denied), sorted by id, with `description` fallback `"This subagent should only be called when explicitly requested."`; append to system prompt and/or `subagent` tool description | No (prompt/tool-description assembly only) |
| 8 | Fresh child context and first-prompt prefix `"You are a subagent spawned by another session.\n"` | `subagent.ts:57-68`, `:189-195` | `run_subagent` starts fresh messages `[system, user(prompt)]` (`crates/omo-agent/src/app_tools.rs:101-104`) and writes its own system prompt (`:353-375`) | Keep fresh history. For new children prepend the OpenCode prefix to the user task (or keep the existing role-specific system prompt and treat it as the OpenCode `system` equivalent); do not inject parent messages | No |
| 9 | Model inheritance precedence and persistent-variant stripping; model is chat model ref | `opencode/packages/core/src/tool/plugin/subagent.ts:138`, `:154-159`; `opencode/packages/core/src/model.ts:108-136`; `opencode/packages/schema/src/model.ts:20-25`; `opencode/packages/core/src/variant.ts:119-123` | One locked model (`crates/omo-core/src/model.rs:1-43`, `:53-87`); reasoning is a string on session/agent (`session.rs:96-98`; `agents.rs:11-12`, `:125-129`; `app_tools.rs:382-386`) | Keep the single-model lock: accept `model` only if it resolves via existing `resolve_model` (which rejects all other models with its strict message), and document that `agent.model` is always the locked model. For reasoning, inherit parent `session.reasoning` when the child agent has no explicit override instead of defaulting to `"high"`; keep the persistent-variant strip as a no-op until a persistent concept exists | Partial: changes model/reasoning selection for children and may touch `AgentSpec`/`Session` |
| 10 | Child agent/model/parentID inheritance and title from description | `opencode/packages/core/src/tool/plugin/subagent.ts:160-168`; `opencode/packages/core/src/session.ts:323-355`; `opencode/packages/schema/src/session.ts:32-63` | `Session` lacks `parent_id`/`agent`/`model` refs (`session.rs:86-105`); `SubagentRun` has agent/prompt/status/steps/result/model (`app.rs:42-54`) | Record `parent_id`, `agent`, `model`/`reasoning` (and optional permissions/metadata) on child sessions; title = `description` (3–5 word label) with fallback to first prompt line (OpenCode codemode uses 60-char first line: `codemode-agents.ts:922-925`). Inherit cwd (already workspace-scoped) | Yes (session schema extension) |
| 11 | Background completion delivery `<background-result kind="subagent" sessionID="..." state="..." description="...">` | `opencode/packages/core/src/session/subagent-completion.ts:76-108` | No synthetic message injection; tool results are pushed as `role: "tool"` messages (`app.rs:2180-2201`) | If async children are ported, inject a synthetic parent message (system/notice or synthetic user item as OpenCode does) when a child completes; include `state` (`completed`/`error`/`cancelled`/`running`) and child id. If staying synchronous, skip or return the result normally | Yes for async; No if kept synchronous |
| 12 | Empty-string normalization for optional `model`/`sessionID` | `subagent.ts:224-233` | Rust `str_arg` returns `""` when absent (`crates/omo-agent/src/app_tools.rs:143-145`) | Treat empty/whitespace `model`/`sessionID` as `None` in the new tool parser | No |
| 13 | Codemode `agent()`, `agent.start()`/worker (`ask`, `jobs`, `stop`, `close`), `llm()`, and `structured_output` schema return | `opencode/packages/core/src/tool/plugin/codemode-agents.ts:42-149`, `:379-448`, `:450-623`, `:625-874`, `:900-964`; `opencode/packages/core/src/codemode/agents.ts:135-215`, `:245-275`, `:578-648` | No Code Mode script runtime in `crates/omo-core`/`omo-agent`; tool execution is direct Rust dispatch (`app.rs:2227-2257`) | Defer the JS/Code Mode surface. If desired later, expose an internal Rust `spawn_agent(AgentInput { prompt, agent, model, label, output schema, retries }) -> Result` mirroring `startAgent`/`waitAgent`, with `structured_output` validation and depth/mode/permission checks reused from rows 4–6; keep `agent` default `"general"` | Defer (no main-session change now) |
| 14 | Flags `codemode_agents`, `subagent_join`, `codemode_wait`, `full_codemode`, `compaction_jobs`; `OPENCODE_FLAGS` precedence | `opencode/packages/schema/src/config/flag.ts:22-43`; `opencode/packages/core/src/flag/resolve.ts:13-19`, `:33-65` | Config has raw JSON + plugin overrides only (`config.rs:90-111`, `:307-320`); plugin-subagents is an ordinary default-on plugin (`crates/omo-core/src/plugins.rs:86`) | Do not copy the whole flag registry now. Add a small `features`/`experimental` config section if subagent behavior needs toggles (e.g. `subagent_depth`, `subagent_join`); keep plugin-subagents enable/disable as the coarse gate. Note `OPENCODE_FLAGS` has no `subagent_depth` entry | No (config parsing only) |
| 15 | Env overrides: `OPENCODE_CONFIG_CONTENT` (inline JSON), `OPENCODE_CONFIG`, `OPENCODE_CONFIG_DIR`; no dedicated depth env var | `opencode/packages/cli/src/server-process.ts:123-135`; `opencode/packages/core/src/config.ts:349-362`, `:434-448`; `opencode/packages/core/src/config/discovery.ts:72-98`, `:167` | Rust uses `OMO_HOME`, `OMO_CODE_HOME`, `OMO_PLUGINS_DIR` and `~/.omo/omo.json[c]` / `.omo/omo.json[c]` (`config.rs:34-73`, `:245-271`) | If parity with OpenCode config injection matters, add an `OPENCODE_CONFIG_CONTENT`/`OMO_CONFIG_CONTENT` inline JSON layer above files; otherwise document that depth is configured in `omo.jsonc` (`experimental.subagent_depth`). No env var should be assumed for depth | No |
| 16 | Session metadata/permissions/cwd inheritance on child creation | `session.ts:348-352`, `:373-376` | `Session` has `cwd` string and `meta` map (`session.rs:87-105`); no permissions field; `App.cwd` is single workspace (`app.rs:114`, `:161-168`) | On child creation copy `cwd` (already single-workspace), inherit `meta` if adding parent metadata markers (e.g. codemode marker/runID), and reserve a permissions field for future parity | Yes only with child sessions (row 3/10) |
| 17 | Desktop timeline display: running subagents from running descendants + latest `task`/`subagent` calls, capsule counts, child page, Esc-to-parent, waiting/failed dots, model/variant tooltip | `opencode/packages/desktop/apps/desktop/src/session/timeline/subagents.rs:1-9`, `:42-50`, `:340-368`, `:534-575`; `opencode/packages/desktop/features/subagents/src/lib.rs:45-62`, `:247-352`, `:366-410`, `:687-724`; `opencode/packages/desktop/features/subagents/src/cache.rs:349-370`, `:393-476` | `crates/omo-desktop` has a simple `live_subagents` map and `Subagents` right tab (`crates/omo-desktop/src/main.rs:179-215`, `:253`; `crates/omo-desktop/src/turn.rs:51-59`, `:116-117`, `:252-256`) — owned by another session | Do not touch desktop files in this task. When child sessions/jobs exist, mirror the semantics: list running descendants plus latest call metadata, label from description/title, show agent badge except default `general`, model+variant tooltip, waiting/failed indicator, and Esc-to-parent on child pages | Out of scope for desktop files; UI change only if child sessions are added |
| 18 | Cancellation/stop tree and `subagent_join` reporting semantics | `opencode/packages/core/src/session/subagent-job.ts:22-54`, `:67-89`; `opencode/packages/core/src/session/subagent-completion.ts:92-96`; `opencode/packages/schema/src/config/flag.ts:25-26` | Single turn cancellation boolean (`app.rs:2079`, `:2130-2132`); no per-child job table | If async jobs are added, give each child a stop-tree/cancel handle; without `subagent_join`, report still-running items in the completion message, with `subagent_join` suppress them and instead stop the tree on stop | Yes for async; No if synchronous |

### Main-session workflow changes flagged

1. **Async delegation vs synchronous loop** — The Rust main loop currently performs
   tool calls inline and pushes their string result (`app.rs:2180-2201`,
   `:2227-2257`), and `run_subagent` itself is a blocking 12-step provider loop
   (`app_tools.rs:77-137`). OpenCode's tool returns `status: "running"` immediately
   and delivers a later `<background-result>` synthetic message
   (`subagent.ts:182-219`; `subagent-completion.ts:76-108`). A faithful port needs a
   job/child registry, non-blocking admission, and a way to inject synthetic
   completion messages into the parent session history (and parent request assembly
   at `app.rs:2141-2148`).
2. **Child sessions as first-class sessions** — The Rust app has one `Session` per
   `App` (`app.rs:96-116`) and no `parent_id`/agent/model refs (`session.rs:86-105`).
   Follow-up by `sessionID`, parent ownership checks, child persistence, and desktop
   navigation (`subagent.ts:123-137`; `session.ts:323-355`) require extending
   `omo-core::session::Session` and `SessionStore` (`session.rs:226-312`) and making
   `App` able to load/save child sessions.
3. **Agent mode semantics in top-level selection** — Current agent selection uses
   `active_agent` and `find_agent` with no mode (`app.rs:176-178`, `agents.rs:151-183`).
   OpenCode excludes `subagent`-mode and `hidden` agents from top-level selection
   (`agent.ts:53-64`) and refuses `primary` for children (`subagent.ts:112-113`).
   Adding `mode` changes `/agent` and startup selection behavior.
4. **Reasoning inheritance** — Today child reasoning is chosen from the agent spec
   with a `"high"` fallback (`app_tools.rs:382-386`) and the session stores a
   reasoning string (`session.rs:96-98`). OpenCode inherits the parent model's
   variant unless overridden by the agent or explicit input, only stripping the
   special `persistent` variant (`subagent.ts:154-159`); a faithful port changes
   how child reasoning is computed.
5. **Permissions** — There is no permission system in `omo-core`/`omo-agent` today;
   OpenCode asserts `action: "subagent"` with the target agent id before spawning
   (`subagent.ts:114-121`). Porting it adds a pre-spawn authorization check (or an
   explicit documented deviation: allow all agents).
6. **Codemode is additive** — No Code Mode runtime exists in the Rust crates, so
   `agent()`/`agent.start()`/`llm()` and `structured_output` can be deferred behind
   an internal spawn API without changing the current main-session workflow.
