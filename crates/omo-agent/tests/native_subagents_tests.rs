use omo_agent::app::{AgentEvent, App, SessionPick};
use omo_agent::provider::{ChatProvider, ChatRequest, ChatResponse};
use omo_core::config::{SUBAGENT_DEPTH_ENV, SUBAGENT_DEPTH_ENV_ALIAS};
use omo_core::session::{ChatMessage, Session, ToolCall};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvRestore {
    vars: Vec<(&'static str, Option<OsString>)>,
}

impl EnvRestore {
    fn capture() -> Self {
        let keys = [
            "OMO_HOME",
            "OMO_CODE_HOME",
            "OMO_PLUGINS_DIR",
            SUBAGENT_DEPTH_ENV,
            SUBAGENT_DEPTH_ENV_ALIAS,
        ];
        Self {
            vars: keys
                .iter()
                .map(|key| (*key, std::env::var_os(key)))
                .collect(),
        }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (key, value) in &self.vars {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn clear_depth_env() {
    std::env::remove_var(SUBAGENT_DEPTH_ENV);
    std::env::remove_var(SUBAGENT_DEPTH_ENV_ALIAS);
}

fn fresh_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "omo-native-subagents-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("OMO_HOME", dir.join("omo-home"));
    std::env::set_var("OMO_CODE_HOME", dir.join("code-home"));
    std::env::set_var("OMO_PLUGINS_DIR", dir.join("plugins"));
    dir
}

fn stop(content: &str) -> ChatResponse {
    ChatResponse {
        content: content.to_string(),
        finish_reason: "stop".to_string(),
        ..Default::default()
    }
}

fn tool_call(id: &str, name: &str, arguments: Value) -> ChatResponse {
    ChatResponse {
        content: String::new(),
        tool_calls: vec![ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments: arguments.to_string(),
        }],
        finish_reason: "tool_calls".to_string(),
        ..Default::default()
    }
}

struct RecordingProvider {
    responses: Mutex<VecDeque<Result<ChatResponse, String>>>,
    stream_calls: AtomicUsize,
    complete_calls: AtomicUsize,
    stream_requests: Mutex<Vec<ChatRequest>>,
    complete_requests: Mutex<Vec<ChatRequest>>,
    cancel_on_stream: Option<Arc<AtomicBool>>,
}

impl RecordingProvider {
    fn new(responses: Vec<Result<ChatResponse, String>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            stream_calls: AtomicUsize::new(0),
            complete_calls: AtomicUsize::new(0),
            stream_requests: Mutex::new(Vec::new()),
            complete_requests: Mutex::new(Vec::new()),
            cancel_on_stream: None,
        }
    }

    fn next_response(&self) -> Result<ChatResponse, String> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("recording provider has no scripted response".to_string()))
    }

    fn stream_call_count(&self) -> usize {
        self.stream_calls.load(Ordering::SeqCst)
    }

    fn complete_call_count(&self) -> usize {
        self.complete_calls.load(Ordering::SeqCst)
    }

    fn total_call_count(&self) -> usize {
        self.stream_call_count() + self.complete_call_count()
    }
}

impl ChatProvider for RecordingProvider {
    fn complete(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        self.complete_calls.fetch_add(1, Ordering::SeqCst);
        self.complete_requests.lock().unwrap().push(req.clone());
        self.next_response()
    }

    fn complete_streaming(
        &self,
        req: &ChatRequest,
        _on_delta: &mut dyn FnMut(&str),
        _cancel: Option<&AtomicBool>,
    ) -> Result<ChatResponse, String> {
        self.stream_calls.fetch_add(1, Ordering::SeqCst);
        self.stream_requests.lock().unwrap().push(req.clone());
        if let Some(flag) = &self.cancel_on_stream {
            flag.store(true, Ordering::SeqCst);
            return Err("Stopped by user.".to_string());
        }
        self.next_response()
    }

    fn name(&self) -> &str {
        "recording"
    }
}

fn persisted_children(app: &App) -> Vec<Session> {
    app.store
        .list()
        .into_iter()
        .filter_map(|summary| app.store.load(&summary.id).ok())
        .filter(|session| session.parent_id.is_some())
        .collect()
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .filter_map(|tool| {
            tool.get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .map(str::to_string)
        })
        .collect()
}

fn expected_tool_names(app: &App) -> Vec<String> {
    tool_names(&omo_core::tools::tool_definitions_json(&app.plugins))
}

fn task_call(id: &str, agent: &str, prompt: &str) -> ChatResponse {
    tool_call(id, "task", json!({"agent": agent, "prompt": prompt}))
}

fn three_level_responses() -> Vec<Result<ChatResponse, String>> {
    vec![
        Ok(task_call("call_d2", "explore", "debug the root cause at depth 2")),
        Ok(task_call("call_d3", "explore", "debug the root cause at depth 3")),
        Ok(stop("DEPTH3-OK")),
        Ok(stop("DEPTH2-DONE")),
        Ok(stop("DEPTH1-OK")),
    ]
}

#[test]
fn nesting_three_levels_with_env_unset_runs_full_workflow() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("parity");
    std::fs::write(root.join("AGENTS.md"), "PARITY-AGENTS-MD\n").unwrap();
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let expected_names = expected_tool_names(&app);
    for name in ["task", "bash", "write", "todo_write"] {
        assert!(
            expected_names.iter().any(|n| n == name),
            "missing expected tool {name} in {expected_names:?}"
        );
    }

    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "debug the root cause at depth 2")),
        Ok(task_call("call_d3", "explore", "debug the root cause at depth 3")),
        Ok(tool_call(
            "call_todo",
            "todo_write",
            json!({"todos": [{"content": "deep todo", "status": "completed"}]}),
        )),
        Ok(stop("DEPTH3-OK")),
        Ok(stop("DEPTH2-DONE")),
        Ok(stop("DEPTH1-DONE")),
    ]);
    let mut events = Vec::new();
    let result = app
        .run_direct_subagent(
            "explore",
            "debug the root cause and deadlock",
            &prov,
            &mut |e| events.push(e),
            None,
        )
        .expect("nested workflow succeeds");
    assert!(result.contains("DEPTH1-DONE"), "{result}");
    assert!(result.contains("sessionID"), "{result}");

    assert_eq!(app.subagents.len(), 3, "root bubbles direct child and grandchildren");
    let direct = &app.subagents[0];
    assert_eq!(direct.agent, "explore");
    assert_eq!(direct.depth, 1);
    assert_eq!(direct.parent_id, app.session.id);
    assert_eq!(direct.status, "completed");
    let d2_run = &app.subagents[1];
    assert_eq!(d2_run.depth, 2);
    assert_eq!(d2_run.parent_id, direct.session_id);
    assert_eq!(d2_run.status, "completed");
    let d3_run = &app.subagents[2];
    assert_eq!(d3_run.depth, 3);
    assert_eq!(d3_run.parent_id, d2_run.session_id);
    assert_eq!(d3_run.status, "completed");

    let children = persisted_children(&app);
    assert_eq!(children.len(), 3, "three persisted child sessions");
    let d1 = children.iter().find(|s| s.depth == 1).expect("depth 1 child");
    let d2 = children.iter().find(|s| s.depth == 2).expect("depth 2 child");
    let d3 = children.iter().find(|s| s.depth == 3).expect("depth 3 child");
    assert_ne!(d1.id, d2.id);
    assert_ne!(d2.id, d3.id);
    assert_ne!(d1.id, d3.id);
    assert_eq!(d1.parent_id.as_deref(), Some(app.session.id.as_str()));
    assert_eq!(d2.parent_id.as_deref(), Some(d1.id.as_str()));
    assert_eq!(d3.parent_id.as_deref(), Some(d2.id.as_str()));
    assert_eq!(direct.session_id, d1.id);
    assert_eq!(d3.todo.len(), 1);
    assert_eq!(d3.todo[0].content, "deep todo");

    let requests = prov.stream_requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 6, "six depth-first stream calls");
    for req in &requests {
        assert_eq!(tool_names(&req.tools), expected_names);
        let system = &req.messages[0];
        assert_eq!(system.role, "system");
        for marker in [
            "Active agent: explore",
            "Operating rules:",
            "Enabled OmO plugins:",
            "Moore automaton:",
            "PARITY-AGENTS-MD",
        ] {
            assert!(
                system.content.contains(marker),
                "system prompt missing {marker}: {}",
                system.content
            );
        }
        let first_user = req
            .messages
            .iter()
            .find(|m| m.role == "user")
            .expect("first user message");
        assert!(
            first_user
                .content
                .starts_with("You are a subagent spawned by another session.\n"),
            "{}",
            first_user.content
        );
        assert_eq!(req.reasoning, "medium");
    }
    assert!(prov.stream_call_count() > 0);
    assert_eq!(prov.stream_call_count(), 6);
    assert_eq!(prov.complete_call_count(), 0);

    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::Subagent { agent, status, .. } if agent == "explore" && status == "running"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::Subagent { agent, status, .. } if agent == "explore" && status == "completed"
    )));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolCall { .. } | AgentEvent::ToolResult { .. } | AgentEvent::AssistantDelta(_))),
        "child events leaked to root: {events:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn depth_env_zero_and_unlimited_allow_three_levels() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    for (label, value) in [("zero", "0"), ("unlimited", "unlimited")] {
        clear_depth_env();
        std::env::set_var(SUBAGENT_DEPTH_ENV, value);
        let root = fresh_root(&format!("depth-{label}"));
        let mut app = App::open(&root, SessionPick::Blank).expect("app");
        let prov = RecordingProvider::new(three_level_responses());
        let result = app
            .run_direct_subagent(
                "explore",
                "debug the root cause at depth 1",
                &prov,
                &mut |_| {},
                None,
            )
            .unwrap_or_else(|e| panic!("{label} must allow three levels: {e}"));
        assert!(result.contains("DEPTH1-OK"), "{label}: {result}");
        assert_eq!(prov.stream_call_count(), 5, "{label}");
        assert_eq!(persisted_children(&app).len(), 3, "{label}");
        let _ = std::fs::remove_dir_all(&root);
    }

    clear_depth_env();
    std::env::set_var(SUBAGENT_DEPTH_ENV, "");
    std::env::set_var(SUBAGENT_DEPTH_ENV_ALIAS, "2");
    let root = fresh_root("depth-alias");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "debug the root cause at depth 2")),
        Ok(task_call("call_d3", "explore", "debug the root cause at depth 3")),
        Ok(stop("DEPTH2-OK")),
        Ok(stop("DEPTH1-OK")),
    ]);
    let result = app
        .run_direct_subagent(
            "explore",
            "debug the root cause at depth 1",
            &prov,
            &mut |_| {},
            None,
        )
        .expect("alias workflow completes");
    assert!(result.contains("DEPTH1-OK"), "{result}");
    assert_eq!(prov.stream_call_count(), 4);
    assert_eq!(persisted_children(&app).len(), 2);
    let expected = "Error: Subagent depth limit reached (2). Increase \"OMO_SUBAGENT_DEPTH\" to allow nested subagents.";
    assert!(
        prov.stream_requests.lock().unwrap().iter().any(|req| req
            .messages
            .iter()
            .any(|m| m.role == "tool" && m.content == expected)),
        "alias cap must be enforced at depth 2"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn numeric_depth_cap_refuses_with_opencode_shaped_error() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    std::env::set_var(SUBAGENT_DEPTH_ENV, "2");
    let root = fresh_root("depth-cap-2");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "debug the root cause at depth 2")),
        Ok(task_call("call_d3", "explore", "debug the root cause at depth 3")),
        Ok(stop("DEPTH2-DONE")),
        Ok(stop("DEPTH1-DONE")),
    ]);
    let result = app
        .run_direct_subagent(
            "explore",
            "debug the root cause at depth 1",
            &prov,
            &mut |_| {},
            None,
        )
        .expect("workflow completes after refusal");
    assert!(result.contains("DEPTH1-DONE"), "{result}");
    assert_eq!(prov.stream_call_count(), 4);
    let expected = "Error: Subagent depth limit reached (2). Increase \"OMO_SUBAGENT_DEPTH\" to allow nested subagents.";
    assert!(
        prov.stream_requests.lock().unwrap().iter().any(|req| req
            .messages
            .iter()
            .any(|m| m.role == "tool" && m.content == expected)),
        "d2 next request must contain the exact depth error"
    );
    assert_eq!(persisted_children(&app).len(), 2);
    let _ = std::fs::remove_dir_all(&root);

    clear_depth_env();
    std::env::set_var(SUBAGENT_DEPTH_ENV_ALIAS, "1");
    let root = fresh_root("depth-cap-1");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "debug the root cause at depth 2")),
        Ok(stop("DEPTH1-ALIAS-OK")),
    ]);
    let result = app
        .run_direct_subagent(
            "explore",
            "debug the root cause at depth 1",
            &prov,
            &mut |_| {},
            None,
        )
        .expect("root to d1 allowed under alias cap of 1");
    assert!(result.contains("DEPTH1-ALIAS-OK"), "{result}");
    assert_eq!(prov.stream_call_count(), 2);
    let expected_one = "Error: Subagent depth limit reached (1). Increase \"OMO_SUBAGENT_DEPTH\" to allow nested subagents.";
    assert!(
        prov.stream_requests.lock().unwrap().iter().any(|req| req
            .messages
            .iter()
            .any(|m| m.role == "tool" && m.content == expected_one)),
        "d1 next request must contain the exact depth error"
    );
    assert_eq!(persisted_children(&app).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn follow_up_session_id_reuses_child_history_and_checks_ownership() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("followup");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let prov = RecordingProvider::new(vec![
        Ok(stop("FIRST-DONE")),
        Ok(stop("FOLLOW-DONE")),
        Ok(stop("NO-AGENT-DONE")),
        Ok(stop("NEW-DONE")),
        Ok(stop("BLANK-DONE")),
    ]);
    let first = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "description": "first child", "prompt": "FIRST-PROMPT"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(first.contains("FIRST-DONE"), "{first}");
    assert!(first.contains("sessionID"), "{first}");
    let child_id = app.subagents.last().unwrap().session_id.clone();
    assert!(first.contains(&child_id), "{first}");

    let child = app.store.load(&child_id).expect("child persisted");
    assert_eq!(child.title, "first child");
    assert_eq!(child.parent_id.as_deref(), Some(app.session.id.as_str()));
    assert_eq!(child.depth, 1);
    assert_eq!(child.messages[0].role, "user");
    assert_eq!(
        child.messages[0].content,
        "You are a subagent spawned by another session.\nFIRST-PROMPT"
    );

    let follow = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "oracle", "prompt": "FOLLOW-UP-PROMPT", "sessionID": child_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("follow-up handled");
    assert!(follow.contains("FOLLOW-DONE"), "{follow}");
    {
        let requests = prov.stream_requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let req = &requests[1];
        assert_eq!(req.messages[0].role, "system");
        assert!(
            req.messages[0].content.contains("Active agent: oracle"),
            "{}",
            req.messages[0].content
        );
        let history = &req.messages[1..];
        assert_eq!(history.len(), 3, "{history:?}");
        assert_eq!(history[0].role, "user");
        assert!(history[0].content.contains("FIRST-PROMPT"), "{}", history[0].content);
        assert_eq!(history[1].role, "assistant");
        assert_eq!(history[1].content, "FIRST-DONE");
        assert_eq!(history[2].role, "user");
        assert_eq!(history[2].content, "FOLLOW-UP-PROMPT");
    }
    let loaded = app.store.load(&child_id).expect("child reloaded");
    assert_eq!(loaded.active_agent, "oracle");
    assert_eq!(loaded.reasoning, "auto");
    assert_eq!(app.subagents.len(), 2);
    assert_eq!(app.subagents[0].session_id, child_id);
    assert_eq!(app.subagents[1].session_id, child_id);
    assert_eq!(app.subagents[1].parent_id, app.session.id);
    assert_eq!(app.subagents[1].agent, "oracle");

    let no_agent = app
        .execute_stateful_tool(
            "task",
            &json!({"prompt": "NO-AGENT-FOLLOWUP", "sessionID": child_id, "description": "renamed child"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("follow-up handled");
    assert!(no_agent.contains("NO-AGENT-DONE"), "{no_agent}");
    let reloaded = app.store.load(&child_id).expect("child reloaded");
    assert_eq!(
        reloaded.active_agent, "oracle",
        "follow-up without agent must keep the child's existing agent"
    );
    assert_eq!(reloaded.title, "renamed child");
    assert_eq!(app.subagents.last().unwrap().agent, "oracle");
    assert_eq!(app.subagents.last().unwrap().description, "renamed child");
    {
        let requests = prov.stream_requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(
            requests[2].messages[0].content.contains("Active agent: oracle"),
            "{}",
            requests[2].messages[0].content
        );
    }

    let missing = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": "ses_missing"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(missing, "Error: Subagent session not found: ses_missing");
    assert_eq!(prov.stream_call_count(), 3);

    app.save().expect("root saved");
    let root_id = app.session.id.clone();
    let foreign = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": root_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(
        foreign,
        format!("Error: Session {root_id} is not a child of the current session")
    );
    assert_eq!(prov.stream_call_count(), 3);

    let fresh_child = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "NEW-CHILD", "sessionID": ""}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(fresh_child.contains("NEW-DONE"), "{fresh_child}");
    assert_eq!(app.subagents.len(), 4);
    assert_eq!(prov.stream_call_count(), 4);
    let new_id = app.subagents.last().unwrap().session_id.clone();
    assert_ne!(new_id, child_id);
    assert_eq!(persisted_children(&app).len(), 2);
    let new_child = app.store.load(&new_id).expect("new child persisted");
    assert_eq!(
        new_child.messages[0].content,
        "You are a subagent spawned by another session.\nNEW-CHILD"
    );

    match App::open(&root, SessionPick::Id(&child_id)) {
        Err(e) => assert_eq!(
            e,
            format!("Cannot resume subagent session {child_id} as a main session.")
        ),
        Ok(_) => panic!("a child session must not open as a root session"),
    }

    let blank_first = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "\nLead line after blank"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(blank_first.contains("BLANK-DONE"), "{blank_first}");
    let blank_child = app
        .store
        .load(&app.subagents.last().unwrap().session_id)
        .expect("blank-title child persisted");
    assert_eq!(blank_child.title, "Lead line after blank");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn primary_refusal_model_lock_and_normalization() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("primary-model");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    for id in ["sisyphus", "prometheus", "atlas"] {
        let prov = RecordingProvider::new(vec![Ok(stop("SHOULD-NOT-RUN"))]);
        let mut events = Vec::new();
        let err = app
            .run_direct_subagent(id, "hello", &prov, &mut |e| events.push(e), None)
            .expect_err("primary agent must be refused");
        assert!(
            err.contains(&format!("Agent {id} cannot run as a subagent")),
            "{err}"
        );
        assert_eq!(prov.total_call_count(), 0);
        assert!(app.subagents.is_empty());
        assert!(events.is_empty());
    }
    let alias_prov = RecordingProvider::new(vec![Ok(stop("SHOULD-NOT-RUN"))]);
    let alias_err = app
        .run_direct_subagent("plan", "hello", &alias_prov, &mut |_| {}, None)
        .expect_err("an alias of a primary agent must be refused");
    assert!(
        alias_err.contains("Agent plan cannot run as a subagent"),
        "{alias_err}"
    );
    assert_eq!(alias_prov.total_call_count(), 0);

    let prov = RecordingProvider::new(vec![Ok(stop("HEPH-DONE"))]);
    let result = app
        .run_direct_subagent("hephaestus", "do the work", &prov, &mut |_| {}, None)
        .expect("hephaestus allowed");
    assert!(result.contains("HEPH-DONE"), "{result}");
    assert_eq!(prov.stream_call_count(), 1);

    let prov = RecordingProvider::new(vec![]);
    let bad_model = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "model": "openai/gpt-6.3-astra"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(
        bad_model.starts_with("Error: ") && bad_model.contains("Only one model is available post-install"),
        "{bad_model}"
    );
    assert_eq!(prov.total_call_count(), 0);

    let model_id = omo_core::model::only_model().id;
    let prov = RecordingProvider::new(vec![Ok(stop("MODEL-OK"))]);
    let result = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "use model", "model": model_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(result.contains("MODEL-OK"), "{result}");
    assert_eq!(prov.stream_requests.lock().unwrap()[0].model.id, model_id);

    let prov = RecordingProvider::new(vec![Ok(stop("EMPTY-MODEL-OK"))]);
    let result = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "empty model", "model": ""}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(result.contains("EMPTY-MODEL-OK"), "{result}");
    assert_eq!(prov.stream_requests.lock().unwrap()[0].model.id, model_id);

    let long_line = "d".repeat(80);
    let prompt = format!("{long_line}\nsecond line");
    let prov = RecordingProvider::new(vec![Ok(stop("DESC-OK"))]);
    let result = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "description": "", "prompt": prompt}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(result.contains("DESC-OK"), "{result}");
    let expected_title = omo_core::util::truncate_chars(&long_line, 60);
    let run = app.subagents.last().expect("run recorded");
    assert_eq!(run.description, expected_title);
    let child = app.store.load(&run.session_id).expect("child persisted");
    assert_eq!(child.title, expected_title);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn child_uses_main_turn_step_limit() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("step-limit");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let responses: Vec<Result<ChatResponse, String>> = (0..24)
        .map(|i| Ok(tool_call(&format!("call_{i}"), "ls", json!({"path": "."}))))
        .collect();
    let prov = RecordingProvider::new(responses);
    let result = app
        .run_direct_subagent("explore", "loop", &prov, &mut |_| {}, None)
        .expect("step-limit turn returns text");
    assert!(
        result.contains("Reached the 24-step tool limit for one turn. Send another prompt to continue."),
        "{result}"
    );
    assert_eq!(prov.stream_call_count(), 24);
    let run = app.subagents.last().expect("run recorded");
    assert_eq!(run.steps, 24);
    assert_eq!(run.status, "completed");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn child_post_turn_auto_compaction_and_cancel() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("compact");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let mut child = Session::new_child(&app.session, &root, "explore", "preloaded");
    child
        .meta
        .insert("autocompact_max_messages".into(), "4".into());
    child.meta.insert("autocompact_keep".into(), "2".into());
    for i in 0..2 {
        child.push(ChatMessage::user(format!("earlier user {i}")));
        child.push(ChatMessage::assistant(
            format!("earlier assistant {i}"),
            vec![],
        ));
    }
    let child_id = child.id.clone();
    app.store.save(&child).expect("preloaded child saved");

    let prov = RecordingProvider::new(vec![Ok(stop("FINAL")), Ok(stop("SUMMARY-PARITY"))]);
    let result = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "continue", "sessionID": child_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(result.contains("FINAL"), "{result}");
    assert_eq!(prov.stream_call_count(), 1);
    assert_eq!(prov.complete_call_count(), 1);
    let loaded = app.store.load(&child_id).expect("compacted child reloaded");
    assert!(
        loaded.messages[0].content.contains("[Compacted"),
        "{}",
        loaded.messages[0].content
    );
    assert!(
        loaded.messages[0].content.contains("SUMMARY-PARITY"),
        "{}",
        loaded.messages[0].content
    );
    assert_eq!(
        loaded.meta.get("compaction_count").map(String::as_str),
        Some("1")
    );
    let _ = std::fs::remove_dir_all(&root);

    let root = fresh_root("cancel");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut prov = RecordingProvider::new(vec![]);
    prov.cancel_on_stream = Some(cancel.clone());
    let mut events = Vec::new();
    let err = app
        .run_direct_subagent(
            "explore",
            "cancel me",
            &prov,
            &mut |e| events.push(e),
            Some(cancel.as_ref()),
        )
        .expect_err("cancelled child fails");
    assert!(err.contains("Stopped by user."), "{err}");
    assert_eq!(prov.stream_call_count(), 1);
    assert_eq!(app.subagents.last().expect("run recorded").status, "cancelled");
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::Subagent { agent, status, .. } if agent == "explore" && status == "cancelled"
        )),
        "{events:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn grandchildren_bubble_into_parent_subagents_even_on_child_error() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("bubble-on-error");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    // Depth-1 spawns depth-2 (which succeeds), then depth-1 fails on its next model call.
    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "grandchild task")),
        Ok(stop("GRANDCHILD-OK")),
        Err("upstream boom in depth-1".to_string()),
    ]);
    let err = app
        .run_direct_subagent("explore", "child task", &prov, &mut |_| {}, None)
        .expect_err("depth-1 failure must propagate");
    assert!(err.contains("upstream boom in depth-1"), "{err}");
    assert_eq!(app.subagents.len(), 2, "grandchild run must still bubble on child error");
    assert_eq!(app.subagents[0].depth, 1);
    assert_eq!(app.subagents[0].status, "error");
    assert!(app.subagents[0].result.contains("upstream boom in depth-1"));
    assert_eq!(app.subagents[1].depth, 2);
    assert_eq!(app.subagents[1].status, "completed");
    assert_eq!(app.subagents[1].parent_id, app.subagents[0].session_id);
    assert!(app.subagents[1].result.contains("GRANDCHILD-OK"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn descendant_follow_ups_allow_grandchildren_and_reject_cycles_broken_or_unrelated() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("descendant-walk");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");

    // Build a 3-level nested run so d1 -> d2 -> d3 are persisted under root.
    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "spawn depth 2")),
        Ok(task_call("call_d3", "explore", "spawn depth 3")),
        Ok(stop("D3-INITIAL")),
        Ok(stop("D2-INITIAL")),
        Ok(stop("D1-INITIAL")),
        Ok(stop("D2-FOLLOWUP-OK")),
        Ok(stop("D3-FOLLOWUP-OK")),
    ]);
    app.run_direct_subagent("explore", "spawn depth 1", &prov, &mut |_| {}, None)
        .expect("nested spawn succeeds");
    assert_eq!(app.subagents.len(), 3);
    let d2_id = app.subagents[1].session_id.clone();
    let d3_id = app.subagents[2].session_id.clone();

    // Root can follow up on grandchild (depth 2) and great-grandchild (depth 3).
    let d2_res = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "follow up d2", "sessionID": d2_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(d2_res.contains("D2-FOLLOWUP-OK"), "{d2_res}");

    let d3_res = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "follow up d3", "sessionID": d3_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(d3_res.contains("D3-FOLLOWUP-OK"), "{d3_res}");

    // Unrelated session is rejected.
    let mut unrelated = Session::new(&root);
    unrelated.id = "ses_unrelated_root".into();
    app.store.save(&unrelated).unwrap();
    let mut unrelated_child = Session::new_child(&unrelated, &root, "explore", "other");
    unrelated_child.id = "ses_unrelated_child".into();
    app.store.save(&unrelated_child).unwrap();
    let err = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": "ses_unrelated_child"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(
        err,
        "Error: Session ses_unrelated_child is not a child of the current session"
    );

    // Self-loop and 2-node parent cycle are rejected without looping forever.
    let mut self_loop = Session::new(&root);
    self_loop.id = "ses_self_loop".into();
    self_loop.parent_id = Some("ses_self_loop".into());
    app.store.save(&self_loop).unwrap();
    let err = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": "ses_self_loop"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(
        err,
        "Error: Session ses_self_loop is not a child of the current session"
    );

    let mut cyc_a = Session::new(&root);
    cyc_a.id = "ses_cyc_a".into();
    cyc_a.parent_id = Some("ses_cyc_b".into());
    let mut cyc_b = Session::new(&root);
    cyc_b.id = "ses_cyc_b".into();
    cyc_b.parent_id = Some("ses_cyc_a".into());
    app.store.save(&cyc_a).unwrap();
    app.store.save(&cyc_b).unwrap();
    let err = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": "ses_cyc_a"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(
        err,
        "Error: Session ses_cyc_a is not a child of the current session"
    );

    // Broken chain (missing intermediate parent) is rejected cleanly.
    let mut broken = Session::new(&root);
    broken.id = "ses_broken_chain".into();
    broken.parent_id = Some("ses_nonexistent_parent".into());
    app.store.save(&broken).unwrap();
    let err = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": "ses_broken_chain"}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(
        err,
        "Error: Session ses_broken_chain is not a child of the current session"
    );

    // Self session is rejected even if saved on disk.
    app.save().unwrap();
    let self_id = app.session.id.clone();
    let err = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "x", "sessionID": self_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert_eq!(
        err,
        format!("Error: Session {self_id} is not a child of the current session")
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn descendant_follow_up_preserves_depth_and_enforces_depth_cap() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    std::env::set_var(SUBAGENT_DEPTH_ENV, "2");
    let root = fresh_root("descendant-depth-cap");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");

    // Create depth-1 -> depth-2 hierarchy under root (depth cap = 2).
    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "spawn depth 2")),
        Ok(stop("D2-INITIAL")),
        Ok(stop("D1-INITIAL")),
        // On root follow-up targeting d2 directly, d2 tries to spawn d3; must be refused!
        Ok(task_call("call_d3_forbidden", "explore", "try spawn depth 3")),
        Ok(stop("D2-AFTER-REFUSAL")),
    ]);
    app.run_direct_subagent("explore", "spawn depth 1", &prov, &mut |_| {}, None)
        .expect("initial 2-level spawn succeeds");
    assert_eq!(app.subagents.len(), 2);
    let d1_id = app.subagents[0].session_id.clone();
    let d2_id = app.subagents[1].session_id.clone();
    assert_eq!(app.subagents[1].depth, 2);
    assert_eq!(app.subagents[1].parent_id, d1_id);

    // Root follows up directly on grandchild d2.
    let d2_followup = app
        .execute_stateful_tool(
            "task",
            &json!({"agent": "explore", "prompt": "try spawning depth 3", "sessionID": d2_id}),
            &prov,
            None,
            &mut |_| {},
        )
        .expect("task handled");
    assert!(d2_followup.contains("D2-AFTER-REFUSAL"), "{d2_followup}");

    // Verify depth-2 refusal error was delivered to d2 and no depth-3 session was created.
    let expected_err =
        "Error: Subagent depth limit reached (2). Increase \"OMO_SUBAGENT_DEPTH\" to allow nested subagents.";
    assert!(
        prov.stream_requests.lock().unwrap().iter().any(|req| req
            .messages
            .iter()
            .any(|m| m.role == "tool" && m.content == expected_err)),
        "follow-up on depth-2 descendant must still enforce depth cap 2"
    );
    assert_eq!(
        persisted_children(&app).len(),
        2,
        "no depth-3 session may be created via root follow-up on depth-2 descendant"
    );

    // Verify d2's persisted parent_id and depth were NOT clobbered to (root, 1).
    let persisted_d2 = app.store.load(&d2_id).expect("d2 still persisted");
    assert_eq!(persisted_d2.parent_id.as_deref(), Some(d1_id.as_str()));
    assert_eq!(persisted_d2.depth, 2);

    // Verify latest subagent run record for d2 also preserved depth=2 and parent_id=d1_id.
    let last_run = app.subagents.last().expect("recorded follow-up run");
    assert_eq!(last_run.session_id, d2_id);
    assert_eq!(last_run.depth, 2);
    assert_eq!(last_run.parent_id, d1_id);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reopen_root_session_rehydrates_persisted_nested_subagents() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture();
    clear_depth_env();
    let root = fresh_root("rehydrate-nested");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let root_id = app.session.id.clone();

    let prov = RecordingProvider::new(vec![
        Ok(task_call("call_d2", "explore", "depth 2 work")),
        Ok(stop("D2-PERSISTED-OK")),
        Ok(stop("D1-PERSISTED-OK")),
    ]);
    app.run_direct_subagent("athena", "depth 1 work", &prov, &mut |_| {}, None)
        .expect("nested run succeeds");
    app.save().unwrap();
    let d1_id = app.subagents[0].session_id.clone();
    let d2_id = app.subagents[1].session_id.clone();
    drop(app);

    // Reopen persisted root session in a fresh App instance and verify nested subagents rehydrate.
    let reopened = App::open(&root, SessionPick::Id(&root_id)).expect("reopen root");
    assert_eq!(reopened.subagents.len(), 2, "both d1 and d2 must rehydrate");
    let d1 = reopened
        .subagents
        .iter()
        .find(|r| r.session_id == d1_id)
        .expect("rehydrated d1");
    let d2 = reopened
        .subagents
        .iter()
        .find(|r| r.session_id == d2_id)
        .expect("rehydrated d2");
    assert_eq!(d1.parent_id, root_id);
    assert_eq!(d1.depth, 1);
    assert_eq!(d1.agent, "athena");
    assert!(d1.result.contains("D1-PERSISTED-OK"), "{}", d1.result);
    assert_eq!(d2.parent_id, d1_id);
    assert_eq!(d2.depth, 2);
    assert_eq!(d2.agent, "explore");
    assert!(d2.result.contains("D2-PERSISTED-OK"), "{}", d2.result);

    let _ = std::fs::remove_dir_all(&root);
}
