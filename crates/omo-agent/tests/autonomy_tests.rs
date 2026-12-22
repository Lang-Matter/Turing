use omo_agent::app::{AgentEvent, App, SessionPick, SubagentBudget};
use omo_agent::provider::{ChatResponse, ScriptedProvider};
use omo_core::config::{SUBAGENT_DEPTH_ENV, SUBAGENT_DEPTH_ENV_ALIAS};
use omo_core::session::{ChatMessage, ToolCall};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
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
            "OMO_STRICT_READ_ONLY",
            "OMO_TRUST_WORKSPACE",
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

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fresh_root(name: &str) -> PathBuf {
    std::env::remove_var(SUBAGENT_DEPTH_ENV);
    std::env::remove_var(SUBAGENT_DEPTH_ENV_ALIAS);
    std::env::remove_var("OMO_STRICT_READ_ONLY");
    std::env::remove_var("OMO_TRUST_WORKSPACE");
    let dir = std::env::temp_dir().join(format!("omo-autonomy-{name}-{}", std::process::id()));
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

fn tool_calls_response(calls: Vec<(&str, &str, Value)>) -> ChatResponse {
    ChatResponse {
        content: String::new(),
        tool_calls: calls
            .into_iter()
            .map(|(id, name, args)| ToolCall {
                id: id.to_string(),
                name: name.to_string(),
                arguments: args.to_string(),
            })
            .collect(),
        finish_reason: "tool_calls".to_string(),
        ..Default::default()
    }
}

fn effort_index(level: &str) -> usize {
    omo_core::model::REASONING_LEVELS
        .iter()
        .position(|l| *l == level)
        .unwrap_or_else(|| panic!("unknown effort level {level}"))
}

#[test]
fn autonomous_effort_selection() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("effort");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    assert_eq!(app.session.reasoning, "auto");

    app.handle_slash("/agent sisyphus");
    let tiny = app.effective_reasoning("fix typo");
    let hard = app.effective_reasoning("debug the concurrency deadlock root cause");
    assert_eq!(tiny, "medium", "{tiny}");
    assert!(
        effort_index(&hard) > effort_index(&tiny),
        "hard prompt must escalate: tiny={tiny} hard={hard}"
    );
    assert_eq!(hard, "xhigh", "{hard}");

    app.handle_slash("/agent explore");
    assert_eq!(app.effective_reasoning("summarize the files"), "low");

    app.handle_slash("/agent sisyphus");
    app.handle_slash("/thinking high");
    assert_eq!(app.session.reasoning, "high");
    assert_eq!(app.effective_reasoning("fix typo"), "high");
    app.handle_slash("/thinking auto");
    assert_eq!(app.session.reasoning, "auto");
    assert_eq!(app.effective_reasoning("fix typo"), "medium");

    app.session.meta.insert("force_reasoning".into(), "max".into());
    assert_eq!(app.effective_reasoning("fix typo"), "max");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn auto_compaction_after_turn() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("autocompact");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    app.session.meta.insert("autocompact_max_messages".into(), "4".into());
    app.session.meta.insert("autocompact_keep".into(), "2".into());
    for i in 0..2 {
        app.session.push(ChatMessage::user(format!("earlier user {i}")));
        app.session.push(ChatMessage::assistant(format!("earlier assistant {i}"), vec![]));
    }

    let prov = ScriptedProvider::new("compact", vec![Ok(stop("ok")), Ok(stop("SUMMARY-XYZ"))]);
    let mut events = Vec::new();
    let res = app.run_with_loop("hi", &prov, &mut |e| events.push(e), None);
    assert_eq!(res, Ok("ok".to_string()));

    let first = &app.session.messages[0];
    assert_eq!(first.role, "user");
    assert!(
        first.content.contains("[Compacted") && first.content.contains("SUMMARY-XYZ"),
        "{}",
        first.content
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::Compacted { removed, tokens_before, summary }
                if *removed == 4 && *tokens_before > 0 && summary.contains("SUMMARY-XYZ")
        )),
        "missing Compacted event: {events:?}"
    );
    assert_eq!(app.session.meta.get("compaction_count").map(String::as_str), Some("1"));

    app.session.meta.insert("autocompact".into(), "off".into());
    for i in 0..6 {
        app.session.push(ChatMessage::user(format!("bulk {i}")));
    }
    assert!(app.needs_auto_compact().is_none(), "autocompact=off must disable the threshold");
    app.session.meta.insert("autocompact".into(), "on".into());
    assert!(app.needs_auto_compact().is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn goal_loop_continuation() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("goalloop");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    app.handle_slash("/goal ship the autonomy tests");
    assert!(app.session.goal.is_active());

    let prov = ScriptedProvider::new(
        "goal",
        vec![
            Ok(stop("working")),
            Ok(ChatResponse {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_goal".into(),
                    name: "update_goal".into(),
                    arguments: r#"{"status":"complete","note":"done in test"}"#.into(),
                }],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            }),
            Ok(stop("done")),
        ],
    );
    let mut events = Vec::new();
    let res = app.run_with_loop("start the goal", &prov, &mut |e| events.push(e), None);
    assert_eq!(res, Ok("done".to_string()));
    assert!(!app.session.goal.is_active());
    assert_eq!(app.session.goal.status.as_str(), "complete");
    assert!(app.session.goal.audit_notes.iter().any(|n| n.contains("done in test")));
    assert_eq!(app.session.goal.iterations, 1, "one goal turn iteration recorded");
    assert_eq!(
        prov.requests.lock().unwrap().len(),
        3,
        "first turn + one continuation turn (tool call then final answer)"
    );

    let cancel = AtomicBool::new(true);
    let prov_cancel = ScriptedProvider::text("cancel", "never");
    let res_cancel = app.run_with_loop("more", &prov_cancel, &mut |_| {}, Some(&cancel));
    assert_eq!(res_cancel, Err("Stopped by user.".to_string()));
    assert!(
        prov_cancel.requests.lock().unwrap().is_empty(),
        "cancel before start must not call the provider"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn direct_subagent_runs() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("subagent");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    let prov = ScriptedProvider::new("sub", vec![Ok(stop("FOUND"))]);
    let mut events = Vec::new();
    let res = app.run_direct_subagent("explore", "find x", &prov, &mut |e| events.push(e), None);
    assert!(
        res.as_deref().map(|t| t.contains("FOUND")).unwrap_or(false),
        "{res:?}"
    );
    let run = app.subagents.last().expect("subagent run recorded");
    assert_eq!(run.agent, "explore");
    assert_eq!(run.status, "completed");
    assert!(run.model.contains("DeepSeek"), "{}", run.model);
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::Subagent { agent, status, .. } if agent == "explore" && status == "running"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::Subagent { agent, status, .. } if agent == "explore" && status == "completed"
    )));

    let prov2 = ScriptedProvider::text("sub2", "ALSO-FOUND");
    let mut events2 = Vec::new();
    let res2 = app.run_direct_subagent("not-a-real-role", "find y", &prov2, &mut |e| events2.push(e), None);
    assert!(
        res2.as_deref().map(|t| t.contains("ALSO-FOUND")).unwrap_or(false),
        "{res2:?}"
    );
    let run2 = app.subagents.last().expect("fallback run recorded");
    assert_eq!(run2.agent, "not-a-real-role");
    assert_eq!(run2.status, "completed");
    assert!(events2.iter().any(|e| matches!(
        e,
        AgentEvent::Subagent { status, .. } if status == "completed"
    )));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plugin_disable_persists_across_app_restart() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("plugin-persist");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    assert!(app.plugins.is_enabled("plugin-web"));
    let out = app.handle_slash("/plugin disable plugin-web");
    assert!(out.lines.join(" ").contains("disabled"), "{:?}", out.lines);
    assert!(!app.plugins.is_enabled("plugin-web"));

    let settings_path = PathBuf::from(std::env::var("OMO_CODE_HOME").unwrap()).join("settings.json");
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    assert_eq!(settings["plugin_overrides"]["plugin-web"], json!(false));
    drop(app);

    let reopened = App::open(&root, SessionPick::Blank).expect("reopen");
    assert!(
        !reopened.plugins.is_enabled("plugin-web"),
        "plugin-web disable must persist across App::open"
    );
    assert!(!reopened.plugins.is_tool_enabled("web_fetch"));
    drop(reopened);

    let mut again = App::open(&root, SessionPick::Blank).expect("reopen for enable");
    again.handle_slash("/plugin enable plugin-web");
    let final_app = App::open(&root, SessionPick::Blank).expect("reopen after enable");
    assert!(final_app.plugins.is_enabled("plugin-web"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn subagent_budget_spawns_enforced_across_nested_tree() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("budget-spawns");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    app.subagent_budget = Arc::new(SubagentBudget::new(1, 100));
    let prov = ScriptedProvider::new(
        "budget-spawns",
        vec![
            Ok(tool_calls_response(vec![(
                "call_grand",
                "task",
                json!({"agent": "explore", "prompt": "grandchild"}),
            )])),
            Ok(stop("CHILD-DONE")),
        ],
    );
    let mut events = Vec::new();
    let res = app.run_direct_subagent("explore", "start", &prov, &mut |e| events.push(e), None);
    let text = res.expect("child completes after grandchild spawn refusal");
    assert!(text.contains("CHILD-DONE"), "{text}");
    let reqs = prov.requests.lock().unwrap();
    assert_eq!(
        reqs.len(),
        2,
        "grandchild spawn must be refused before any extra provider call"
    );
    assert!(
        reqs[1]
            .messages
            .iter()
            .any(|m| m.role == "tool" && m.content.contains("spawn budget exhausted")),
        "missing spawn budget refusal in transcript: {:?}",
        reqs[1].messages
    );
    assert_eq!(app.subagent_budget.spawns_used(), 1);
    assert_eq!(app.subagent_budget.model_steps_used(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn subagent_budget_model_steps_enforced_across_depth() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();
    let root = fresh_root("budget-steps");
    let mut app = App::open(&root, SessionPick::Blank).expect("app");
    app.subagent_budget = Arc::new(SubagentBudget::new(10, 1));
    let prov = ScriptedProvider::new(
        "budget-steps",
        vec![
            Ok(tool_calls_response(vec![("call_goal", "get_goal", json!({}))])),
            Ok(stop("SHOULD-NOT-RUN")),
        ],
    );
    let err = app
        .run_direct_subagent("explore", "start", &prov, &mut |_| {}, None)
        .unwrap_err();
    assert!(err.contains("model step budget exhausted"), "{err}");
    assert_eq!(prov.requests.lock().unwrap().len(), 1);
    assert_eq!(app.subagent_budget.model_steps_used(), 1);
    assert_eq!(app.subagent_budget.spawns_used(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn strict_read_only_tool_gating_is_opt_in() {
    let _lock = env_lock();
    let _env = EnvRestore::capture();

    let off_root = fresh_root("read-only-off");
    let mut off_app = App::open(&off_root, SessionPick::Blank).expect("app");
    off_app.handle_slash("/agent explore");
    assert!(!off_app.config.strict_read_only);
    let off_prov = ScriptedProvider::new(
        "read-only-off",
        vec![
            Ok(tool_calls_response(vec![(
                "call_write",
                "write",
                json!({"path": "default.txt", "content": "written"}),
            )])),
            Ok(stop("DEFAULT-DONE")),
        ],
    );
    let off_res = off_app.run_turn("write a file", &off_prov, &mut |_| {});
    assert_eq!(off_res, Ok("DEFAULT-DONE".to_string()));
    assert!(off_root.join("default.txt").is_file(), "default prompt-only mode must allow write");
    let _ = std::fs::remove_dir_all(&off_root);

    let on_root = fresh_root("read-only-on");
    std::fs::write(on_root.join("seed.txt"), "seed-content\n").unwrap();
    let mut app = App::open(&on_root, SessionPick::Blank).expect("app");
    app.handle_slash("/agent explore");
    app.config.strict_read_only = true;
    let prov = ScriptedProvider::new(
        "read-only-on",
        vec![
            Ok(tool_calls_response(vec![
                ("call_write", "write", json!({"path": "blocked.txt", "content": "nope"})),
                ("call_bash", "bash", json!({"command": "echo blocked"})),
                ("call_read", "read", json!({"path": "seed.txt"})),
            ])),
            Ok(stop("STRICT-DONE")),
        ],
    );
    let res = app.run_turn("try to write", &prov, &mut |_| {});
    assert_eq!(res, Ok("STRICT-DONE".to_string()));
    assert!(!on_root.join("blocked.txt").exists(), "strict read-only must block write");
    let reqs = prov.requests.lock().unwrap();
    let tool_msgs: Vec<&ChatMessage> = reqs[1].messages.iter().filter(|m| m.role == "tool").collect();
    let write_result = tool_msgs
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("call_write"))
        .expect("write tool result");
    assert!(
        write_result.content.contains("blocked") && write_result.content.contains("read-only"),
        "{}",
        write_result.content
    );
    let bash_result = tool_msgs
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("call_bash"))
        .expect("bash tool result");
    assert!(
        bash_result.content.contains("blocked") && bash_result.content.contains("read-only"),
        "{}",
        bash_result.content
    );
    let read_result = tool_msgs
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("call_read"))
        .expect("read tool result");
    assert!(read_result.content.contains("seed-content"), "{}", read_result.content);
    let _ = std::fs::remove_dir_all(&on_root);
}
