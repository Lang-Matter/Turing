use omo_agent::app::{AgentEvent, App, SessionPick};
use omo_agent::provider::{
    repair_tool_arguments, ChatProvider, ChatRequest, ChatResponse, OpenRouterProvider,
    ScriptedProvider, Usage,
};
use omo_core::agents::AgentMode;
use omo_core::config::{SUBAGENT_DEPTH_ENV, SUBAGENT_DEPTH_ENV_ALIAS};
use omo_core::model::{only_model, REASONING_LEVELS};
use omo_core::session::{ChatMessage, Session, SessionStore, ToolCall};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    vars: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn isolate(dir: &std::path::Path) -> Self {
        let keys = [
            "OMO_HOME",
            "OMO_CODE_HOME",
            "OMO_PLUGINS_DIR",
            SUBAGENT_DEPTH_ENV,
            SUBAGENT_DEPTH_ENV_ALIAS,
            "OPENROUTER_API_KEY",
            "OMO_OPENROUTER_API_KEY",
        ];
        let vars = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        std::env::set_var("OMO_HOME", dir.join("omo-home"));
        std::env::set_var("OMO_CODE_HOME", dir.join("code-home"));
        std::env::set_var("OMO_PLUGINS_DIR", dir.join("plugins"));
        std::env::remove_var(SUBAGENT_DEPTH_ENV);
        std::env::remove_var(SUBAGENT_DEPTH_ENV_ALIAS);
        std::env::remove_var("OPENROUTER_API_KEY");
        std::env::remove_var("OMO_OPENROUTER_API_KEY");
        Self { vars }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.vars {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

fn fresh_root(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("omo-agent-comb-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn stop_resp(content: &str) -> ChatResponse {
    ChatResponse {
        content: content.to_string(),
        finish_reason: "stop".to_string(),
        ..Default::default()
    }
}

fn tool_resp(id: &str, name: &str, args: Value) -> ChatResponse {
    ChatResponse {
        content: String::new(),
        tool_calls: vec![ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments: args.to_string(),
        }],
        finish_reason: "tool_calls".to_string(),
        ..Default::default()
    }
}

fn expected_auto(base_lvl: &str, prompt: &str, goal_active: bool, iterations: u32) -> &'static str {
    let mut idx = REASONING_LEVELS
        .iter()
        .position(|l| *l == base_lvl)
        .unwrap_or(3);
    let p = prompt.to_ascii_lowercase();
    let chars = prompt.chars().count();
    let hard = [
        "architect", "debug", "root cause", "concurren", "race", "deadlock", "migrat",
        "security", "audit", "refactor", "design", "optimi", "profile", "prove", "proof",
        "algorithm", "invariant", "multi-crate", "protocol", "compiler", "unsafe", "fuzz",
        "diagnose", "troubleshoot", "benchmark",
    ];
    let trivial = chars < 120
        && [
            "typo", "rename", "format", "comment", "bump", "where is", "what is", "list ",
            "show ",
        ]
        .iter()
        .any(|w| p.contains(w));
    let hard_hit = hard.iter().any(|w| p.contains(w)) || chars > 1200;
    if hard_hit && idx < 4 {
        idx += 1;
    }
    if goal_active {
        if idx < 3 {
            idx = 3;
        }
        if iterations >= 3 && idx < 4 {
            idx += 1;
        }
    }
    if p.contains("ultracode") || base_lvl == "max" {
        idx = 5;
    }
    if trivial && !hard_hit && !goal_active && idx > 2 {
        idx -= 1;
    }
    if base_lvl == "low" && !hard_hit && !goal_active {
        idx = 1;
    }
    if base_lvl == "off" {
        idx = 0;
    }
    REASONING_LEVELS[idx.min(REASONING_LEVELS.len() - 1)]
}

// ============================================================================
// 1. 26 roles x 4 scenario families = 104 parametric tests
// ============================================================================

macro_rules! role_combinatorial_tests {
    ($(($mod_name:ident, $id:expr, $base_lvl:expr, $mode:expr)),* $(,)?) => {
        $(
            mod $mod_name {
                use super::*;

                #[test]
                fn reasoning_levels() {
                    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let root = fresh_root(concat!("rl-", $id));
                    let _env = EnvGuard::isolate(&root);
                    let mut app = App::open(&root, SessionPick::Blank).unwrap();
                    app.handle_slash(&format!("/agent {}", $id));
                    assert_eq!(app.session.active_agent, $id);
                    assert_eq!(app.session.reasoning, "auto");
                    assert_eq!(app.effort_policy(), "auto");

                    for lvl in REASONING_LEVELS {
                        app.handle_slash(&format!("/thinking {lvl}"));
                        assert_eq!(app.session.reasoning, *lvl);
                        assert_eq!(app.effort_policy(), *lvl);
                        assert_eq!(app.effective_reasoning("fix typo"), *lvl);
                        assert_eq!(app.effective_reasoning("debug concurrency deadlock"), *lvl);
                    }

                    app.session.meta.insert("force_reasoning".into(), "xhigh".into());
                    assert_eq!(app.effective_reasoning("fix typo"), "xhigh");
                    app.session.meta.remove("force_reasoning");

                    app.handle_slash("/thinking auto");
                    assert_eq!(app.session.reasoning, "auto");
                    assert_eq!(app.effort_policy(), "auto");
                    let _ = std::fs::remove_dir_all(&root);
                }

                #[test]
                fn complexity_signals() {
                    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let root = fresh_root(concat!("cs-", $id));
                    let _env = EnvGuard::isolate(&root);
                    let mut app = App::open(&root, SessionPick::Blank).unwrap();
                    app.handle_slash(&format!("/agent {}", $id));

                    let long_prompt = "x ".repeat(650);
                    let prompts = [
                        "implement the requested feature cleanly",
                        "debug the concurrency deadlock root cause",
                        "security audit of protocol invariant",
                        "fix typo in readme",
                        "ultracode finish this",
                        "ultracode debug this",
                        long_prompt.as_str(),
                    ];
                    for prompt in prompts {
                        let got = app.effective_reasoning(prompt);
                        let want = expected_auto($base_lvl, prompt, false, 0);
                        assert_eq!(got, want, "role={} prompt={prompt}", $id);
                    }
                    let _ = std::fs::remove_dir_all(&root);
                }

                #[test]
                fn goal_interactions() {
                    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let root = fresh_root(concat!("gi-", $id));
                    let _env = EnvGuard::isolate(&root);
                    let mut app = App::open(&root, SessionPick::Blank).unwrap();
                    app.handle_slash(&format!("/agent {}", $id));
                    app.handle_slash("/goal ship the combinatorial suite");
                    assert!(app.session.goal.is_active());

                    for iters in [0u32, 2, 3, 5] {
                        app.session.goal.iterations = iters;
                        for prompt in [
                            "implement the requested feature cleanly",
                            "fix typo",
                            "debug the concurrency deadlock",
                        ] {
                            let got = app.effective_reasoning(prompt);
                            let want = expected_auto($base_lvl, prompt, true, iters);
                            assert_eq!(got, want, "role={} iters={iters} prompt={prompt}", $id);
                        }
                    }
                    let _ = std::fs::remove_dir_all(&root);
                }

                #[test]
                fn system_prompt_and_policy() {
                    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let root = fresh_root(concat!("sp-", $id));
                    let _env = EnvGuard::isolate(&root);
                    let mut app = App::open(&root, SessionPick::Blank).unwrap();
                    app.handle_slash(&format!("/agent {}", $id));
                    let spec = app.active_agent().expect("active agent").clone();
                    assert_eq!(spec.id, $id);
                    assert_eq!(spec.mode, $mode);

                    let sys = app.system_prompt("hello");
                    assert!(sys.contains(&format!("Active agent: {}", $id)));
                    assert!(sys.contains(only_model().display_name));
                    assert!(sys.contains("Operating rules:"));
                    assert!(sys.contains("Moore automaton:"));

                    let prov = ScriptedProvider::text("role", "ROLE-OK");
                    let res = app.run_direct_subagent($id, "check role", &prov, &mut |_| {}, None);
                    if $mode == AgentMode::Primary {
                        let err = res.unwrap_err();
                        assert!(err.contains("cannot run as a subagent"), "{err}");
                        assert!(prov.requests.lock().unwrap().is_empty());
                    } else {
                        let txt = res.expect("non-primary runs as subagent");
                        assert!(txt.contains("ROLE-OK"), "{txt}");
                        assert_eq!(prov.requests.lock().unwrap().len(), 1);
                    }
                    let _ = std::fs::remove_dir_all(&root);
                }
            }
        )*
    };
}

role_combinatorial_tests!(
    (role_sisyphus, "sisyphus", "high", AgentMode::Primary),
    (role_hephaestus, "hephaestus", "high", AgentMode::All),
    (role_prometheus, "prometheus", "high", AgentMode::Primary),
    (role_atlas, "atlas", "high", AgentMode::Primary),
    (role_sisyphus_junior, "sisyphus-junior", "high", AgentMode::Subagent),
    (role_metis, "metis", "high", AgentMode::Subagent),
    (role_momus, "momus", "high", AgentMode::Subagent),
    (role_athena, "athena", "high", AgentMode::All),
    (role_oracle, "oracle", "high", AgentMode::Subagent),
    (role_explore, "explore", "low", AgentMode::Subagent),
    (role_librarian, "librarian", "low", AgentMode::Subagent),
    (role_multimodal_looker, "multimodal-looker", "low", AgentMode::Subagent),
    (role_plan_consultant, "plan-consultant", "high", AgentMode::Subagent),
    (role_plan_reviewer, "plan-reviewer", "high", AgentMode::Subagent),
    (role_omo_native_code_reviewer, "omo-native-code-reviewer", "high", AgentMode::Subagent),
    (role_omo_native_gate_reviewer, "omo-native-gate-reviewer", "high", AgentMode::Subagent),
    (role_omo_native_qa_executor, "omo-native-qa-executor", "high", AgentMode::Subagent),
    (role_ultrabrain, "ultrabrain", "max", AgentMode::All),
    (role_artistry, "artistry", "high", AgentMode::All),
    (role_architect, "architect", "high", AgentMode::All),
    (role_deep, "deep", "high", AgentMode::All),
    (role_quick, "quick", "low", AgentMode::All),
    (role_unspecified_low, "unspecified-low", "low", AgentMode::All),
    (role_unspecified_high, "unspecified-high", "high", AgentMode::All),
    (role_visual_engineering, "visual-engineering", "high", AgentMode::All),
    (role_writing, "writing", "medium", AgentMode::All),
);

// ============================================================================
// 2. SSE framing permutations & HTTP error taxonomy & OpenRouterProvider = 37 tests
// ============================================================================

fn read_http_request_raw(sock: &mut TcpStream) -> String {
    let mut data: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = match sock.read(&mut tmp) {
            Ok(n) if n > 0 => n,
            _ => break,
        };
        data.extend_from_slice(&tmp[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
            let cl = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if data.len() >= pos + 4 + cl {
                break;
            }
        }
    }
    String::from_utf8_lossy(&data).to_string()
}

fn spawn_raw_http_server(raw_response: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut sock, _)) = listener.accept() {
            let _ = read_http_request_raw(&mut sock);
            let _ = sock.write_all(&raw_response);
            let _ = sock.flush();
            let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(50)));
            let mut drain = [0u8; 8];
            let _ = sock.read(&mut drain);
        }
    });
    format!("http://{addr}/v1/chat/completions")
}

fn spawn_sse(body: &str) -> String {
    let raw = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    spawn_raw_http_server(raw.into_bytes())
}

fn spawn_json(status: u16, reason: &str, body: &str) -> String {
    let raw = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    spawn_raw_http_server(raw.into_bytes())
}

#[test]
fn sse_single_chunk_content_and_usage() {
    let body = "data: {\"model\":\"deepseek/deepseek-v4.1-flash-1214:tee\",\"choices\":[{\"delta\":{\"content\":\"Alpha\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":6,\"total_tokens\":10}}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let mut deltas = Vec::new();
    let resp = prov
        .complete_streaming(&req, &mut |d| deltas.push(d.to_string()), None)
        .unwrap();
    assert_eq!(deltas, vec!["Alpha"]);
    assert_eq!(resp.content, "Alpha");
    assert_eq!(resp.finish_reason, "stop");
    assert_eq!(resp.usage, Usage { prompt_tokens: 4, completion_tokens: 6, total_tokens: 10 });
}

#[test]
fn sse_byte_by_byte_split_delivery() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"B\"}}]}\n\ndata: [DONE]\n\n";
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_http_request_raw(&mut sock);
        let _ = sock.write_all(head.as_bytes());
        let _ = sock.flush();
        for chunk in body.as_bytes().chunks(3) {
            let _ = sock.write_all(chunk);
            let _ = sock.flush();
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    });
    let prov = OpenRouterProvider::new("sk-test")
        .with_endpoint(format!("http://{addr}/v1/chat/completions"));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let mut got = String::new();
    let resp = prov
        .complete_streaming(&req, &mut |d| got.push_str(d), None)
        .unwrap();
    assert_eq!(got, "AB");
    assert_eq!(resp.content, "AB");
}

#[test]
fn sse_multi_delta_utf8_emoji_and_cjk() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"🦀\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"日本語\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\" café\"}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "low");
    let mut got = String::new();
    let resp = prov
        .complete_streaming(&req, &mut |d| got.push_str(d), None)
        .unwrap();
    assert_eq!(got, "🦀日本語 café");
    assert_eq!(resp.content, "🦀日本語 café");
}

#[test]
fn sse_crlf_line_endings_and_comment_lines() {
    let body = ": keepalive\r\n\r\nevent: message\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"Ok\"}}]}\r\n\r\n: heartbeat\r\ndata: [DONE]\r\n\r\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.content, "Ok");
    assert_eq!(resp.finish_reason, "stop");
}

#[test]
fn sse_finish_reason_without_done_marker() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.content, "Done");
    assert_eq!(resp.finish_reason, "length");
}

#[test]
fn sse_done_marker_without_finish_reason_infers_stop() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Plain\"}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.finish_reason, "stop");
    assert_eq!(resp.model, only_model().id);
}

#[test]
fn sse_done_marker_without_finish_reason_infers_tool_calls() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}}]}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.finish_reason, "tool_calls");
    assert_eq!(resp.tool_calls.len(), 1);
}

#[test]
fn sse_fragmented_tool_call_arguments_three_deltas() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_42\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\"src/\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"lib.rs\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_42");
    assert_eq!(resp.tool_calls[0].name, "read");
    assert_eq!(resp.tool_calls[0].arguments, r#"{"path":"src/lib.rs"}"#);
}

#[test]
fn sse_multiple_parallel_tool_calls_indexed() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}},{\"index\":1,\"id\":\"b\",\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}}]}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.tool_calls.len(), 2);
    assert_eq!(resp.tool_calls[0].name, "read");
    assert_eq!(resp.tool_calls[1].name, "ls");
}

#[test]
fn sse_tool_call_missing_id_falls_back_to_call_index() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}}]}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.tool_calls[0].id, "call_0");
}

#[test]
fn sse_tool_call_empty_arguments_defaults_to_empty_object() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"x\",\"function\":{\"name\":\"ls\"}}]}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.tool_calls[0].arguments, "{}");
}

#[test]
fn sse_reasoning_deltas_accumulated() {
    let body = "data: {\"choices\":[{\"delta\":{\"reasoning\":\"step1 \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning\":\"step2\",\"content\":\"ans\"}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.reasoning_text, "step1 step2");
    assert_eq!(resp.content, "ans");
}

#[test]
fn sse_rejects_missing_tool_call_index() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"c1\",\"function\":{\"name\":\"ls\"}}]}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("missing index"), "{err}");
}

#[test]
fn sse_rejects_non_integer_tool_call_index() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":\"zero\",\"function\":{\"name\":\"ls\"}}]}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("invalid index"), "{err}");
}

#[test]
fn sse_rejects_oversized_tool_call_index_128() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":128,\"function\":{\"name\":\"ls\"}}]}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("out of range"), "{err}");
}

#[test]
fn sse_rejects_truncated_eof_mid_content() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Partial\"}}]}\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("stream truncated"), "{err}");
    assert!(err.contains("7 content byte(s)"), "{err}");
}

#[test]
fn sse_rejects_truncated_eof_mid_tool_call() {
    let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c\",\"function\":{\"name\":\"bash\",\"arguments\":\"{\"}}]}}]}\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("stream truncated"), "{err}");
    assert!(err.contains("1 partial tool call(s)"), "{err}");
}

#[test]
fn sse_rejects_malformed_json_data_frame() {
    let body = "data: {not_json}\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("stream parse error"), "{err}");
}

#[test]
fn sse_midstream_error_object_returns_error() {
    let body = "data: {\"error\":{\"message\":\"upstream overloaded\"}}\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let err = prov.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("OpenRouter stream error: upstream overloaded"), "{err}");
}

#[test]
fn sse_pre_cancelled_returns_stopped() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: [DONE]\n\n";
    let prov = OpenRouterProvider::new("sk-test").with_endpoint(spawn_sse(body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let cancel = AtomicBool::new(true);
    let err = prov
        .complete_streaming(&req, &mut |_| {}, Some(&cancel))
        .unwrap_err();
    assert_eq!(err, "Stopped by user.");
}

#[test]
fn sse_midstream_cancel_interrupts_and_returns_stopped() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_http_request_raw(&mut sock);
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
        let _ = sock.write_all(head.as_bytes());
        let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"First\"}}]}\n\n";
        let frame = format!("{:x}\r\n{}\r\n", chunk.len(), chunk);
        let _ = sock.write_all(frame.as_bytes());
        let _ = sock.flush();
        std::thread::sleep(std::time::Duration::from_millis(400));
    });
    let prov = OpenRouterProvider::new("sk-test")
        .with_endpoint(format!("http://{addr}/v1/chat/completions"));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    let err = prov
        .complete_streaming(
            &req,
            &mut |_| c2.store(true, Ordering::SeqCst),
            Some(cancel.as_ref()),
        )
        .unwrap_err();
    assert_eq!(err, "Stopped by user.");
}

macro_rules! http_error_tests {
    ($(($fn_name:ident, $code:expr, $reason:expr, $expected_prefix:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let body = r#"{"error":{"message":"mock-detail"}}"#;
                let url_complete = spawn_json($code, $reason, body);
                let prov_c = OpenRouterProvider::new("sk-test").with_endpoint(url_complete);
                let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
                let err_c = prov_c.complete(&req).unwrap_err();
                assert!(err_c.contains($expected_prefix), "{err_c}");
                assert!(err_c.contains(&format!("HTTP {}", $code)), "{err_c}");
                assert!(err_c.contains("mock-detail"), "{err_c}");

                let url_stream = spawn_json($code, $reason, "plain-error");
                let prov_s = OpenRouterProvider::new("sk-test").with_endpoint(url_stream);
                let err_s = prov_s.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
                assert!(err_s.contains($expected_prefix), "{err_s}");
                assert!(err_s.contains(&format!("HTTP {}", $code)), "{err_s}");
                assert!(err_s.contains("plain-error"), "{err_s}");
            }
        )*
    };
}

http_error_tests!(
    (http_err_400_bad_request, 400, "Bad Request", "OpenRouter error"),
    (http_err_401_unauthorized, 401, "Unauthorized", "OpenRouter auth failed"),
    (http_err_402_payment_required, 402, "Payment Required", "OpenRouter credits exhausted"),
    (http_err_403_forbidden, 403, "Forbidden", "OpenRouter error"),
    (http_err_404_not_found, 404, "Not Found", "OpenRouter error"),
    (http_err_429_rate_limit, 429, "Too Many Requests", "OpenRouter rate limited"),
    (http_err_500_internal, 500, "Internal Server Error", "OpenRouter provider unavailable"),
    (http_err_502_bad_gateway, 502, "Bad Gateway", "OpenRouter provider unavailable"),
    (http_err_503_unavailable, 503, "Service Unavailable", "OpenRouter provider unavailable"),
    (http_err_504_gateway_timeout, 504, "Gateway Timeout", "OpenRouter provider unavailable"),
);

#[test]
fn openrouter_complete_verifies_headers_and_request_payload() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let req_raw = read_http_request_raw(&mut sock);
        let _ = tx.send(req_raw);
        let body = r#"{"model":"deepseek/deepseek-v4.1-flash-1214:tee","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"OK"}}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = sock.write_all(resp.as_bytes());
        let _ = sock.flush();
        std::thread::sleep(std::time::Duration::from_millis(50));
    });

    let prov = OpenRouterProvider::new("sk-secret-key")
        .with_endpoint(format!("http://{addr}/v1/chat/completions"));
    let messages = vec![
        ChatMessage::system("sys"),
        ChatMessage::user("hi"),
        ChatMessage::assistant("", vec![ToolCall { id: "c1".into(), name: "ls".into(), arguments: "{}".into() }]),
        ChatMessage::tool("c1", "ls", "file.rs"),
    ];
    let tools = vec![json!({"type":"function","function":{"name":"ls","parameters":{"type":"object"}}})];
    let req = ChatRequest::new(messages, tools, "xhigh");
    let resp = prov.complete(&req).unwrap();
    assert_eq!(resp.content, "OK");

    let raw = rx.recv().unwrap();
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    let headers_lc = headers.to_ascii_lowercase();
    assert!(headers_lc.contains("authorization: bearer sk-secret-key"), "{headers}");
    assert!(headers_lc.contains("content-type: application/json"), "{headers}");
    assert!(headers_lc.contains("http-referer:"), "{headers}");
    assert!(headers_lc.contains("x-title:"), "{headers}");

    let payload: Value = serde_json::from_str(body).unwrap();
    assert_eq!(payload["model"], only_model().api_model);
    assert_eq!(payload["reasoning"]["effort"], "xhigh");
    assert_eq!(payload["tool_choice"], "auto");
    assert_eq!(payload["messages"].as_array().unwrap().len(), 4);
    assert_eq!(payload["messages"][2]["content"], Value::Null);
    assert_eq!(payload["messages"][3]["tool_call_id"], "c1");
}

#[test]
fn openrouter_complete_parses_array_content_and_reasoning_parts() {
    let body = r#"{
        "choices": [{
            "finish_reason": "stop",
            "message": {
                "content": [{"text": "Hello "}, {"text": "world"}],
                "reasoning": ["think-", {"text": "ing"}]
            }
        }],
        "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}
    }"#;
    let prov = OpenRouterProvider::new("sk").with_endpoint(spawn_json(200, "OK", body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "off");
    let resp = prov.complete(&req).unwrap();
    assert_eq!(resp.content, "Hello world");
    assert_eq!(resp.reasoning_text, "think-ing");
    assert_eq!(resp.usage.total_tokens, 10);
}

#[test]
fn openrouter_complete_parses_object_tool_arguments_and_missing_arguments() {
    let body = r#"{
        "choices": [{
            "finish_reason": "tool_calls",
            "message": {
                "content": null,
                "tool_calls": [
                    {"id": "t1", "function": {"name": "read", "arguments": {"path": "a.txt"}}},
                    {"function": {"name": "ls"}}
                ]
            }
        }]
    }"#;
    let prov = OpenRouterProvider::new("sk").with_endpoint(spawn_json(200, "OK", body));
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    let resp = prov.complete(&req).unwrap();
    assert_eq!(resp.tool_calls.len(), 2);
    assert_eq!(resp.tool_calls[0].arguments, r#"{"path":"a.txt"}"#);
    assert_eq!(resp.tool_calls[1].id, "call_1");
    assert_eq!(resp.tool_calls[1].arguments, "{}");
}

#[test]
fn openrouter_for_provider_ids_and_unknown() {
    for id in ["opencode-go", "opencode-zen", "openrouter"] {
        let p = OpenRouterProvider::for_provider(id, "k").unwrap();
        assert_eq!(p.provider_id(), id);
        assert_eq!(p.name(), id);
    }
    assert!(OpenRouterProvider::for_provider("unknown-provider", "k").is_none());
}

#[test]
fn repair_tool_arguments_valid_and_prose_wrapped() {
    assert_eq!(repair_tool_arguments(r#"{"a":1}"#).unwrap()["a"], 1);
    assert_eq!(
        repair_tool_arguments("here is args: {\"b\":\"ok\"} thanks").unwrap()["b"],
        "ok"
    );
    assert_eq!(
        repair_tool_arguments("{\"nested\":{\"x\":true}}").unwrap()["nested"]["x"],
        true
    );
}

#[test]
fn repair_tool_arguments_markdown_fence_and_invalid_parse_errors() {
    assert_eq!(
        repair_tool_arguments("```json\n{\"k\":2}\n```").unwrap()["k"],
        2
    );
    for bad in ["[1,2,3]", "42", "not json at all"] {
        let err = repair_tool_arguments(bad).unwrap_err();
        assert!(err.contains("parse error"), "{bad}: {err}");
    }
}

// ============================================================================
// 3. SessionStore, compaction, ScriptedProvider tool/goal loops, depth bounds = 39 tests
// ============================================================================

#[test]
fn store_multi_session_save_load_and_list_descending() {
    let dir = fresh_root("store-list");
    let store = SessionStore::new(dir.join("sessions"));
    let mut s1 = Session::new(&dir);
    s1.push(ChatMessage::user("first"));
    s1.updated_at = 100;
    let mut s2 = Session::new(&dir);
    s2.push(ChatMessage::user("second"));
    s2.updated_at = 200;
    store.save(&s1).unwrap();
    store.save(&s2).unwrap();

    let list = store.list();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, s2.id);
    assert_eq!(list[1].id, s1.id);
    assert_eq!(store.latest().unwrap().id, s2.id);
    assert_eq!(store.load(&s1.id).unwrap().messages[0].content, "first");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_latest_root_for_cwd_skips_children_and_other_cwds() {
    let dir = fresh_root("store-root");
    let cwd_a = dir.join("a");
    let cwd_b = dir.join("b");
    let store = SessionStore::new(dir.join("sessions"));

    let mut root_a = Session::new(&cwd_a);
    root_a.updated_at = 100;
    let mut child_a = Session::new_child(&root_a, &cwd_a, "explore", "child");
    child_a.updated_at = 300;
    let mut root_b = Session::new(&cwd_b);
    root_b.updated_at = 400;

    store.save(&root_a).unwrap();
    store.save(&child_a).unwrap();
    store.save(&root_b).unwrap();

    let found = store.latest_root_for_cwd(&cwd_a.display().to_string(), None).unwrap();
    assert_eq!(found.id, root_a.id);
    assert!(store.latest_root_for_cwd(&cwd_a.display().to_string(), Some(&root_a.id)).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_rebuilds_index_when_missing_or_corrupt() {
    let dir = fresh_root("store-idx");
    let sess_dir = dir.join("sessions");
    let store = SessionStore::new(&sess_dir);
    let mut s1 = Session::new(&dir);
    s1.push(ChatMessage::user("hi"));
    store.save(&s1).unwrap();

    std::fs::remove_file(sess_dir.join("_index.json")).unwrap();
    assert_eq!(store.list().len(), 1);
    assert!(sess_dir.join("_index.json").is_file());

    std::fs::write(sess_dir.join("_index.json"), "{corrupt").unwrap();
    assert_eq!(store.list().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_rebuilds_index_when_stale_count() {
    let dir = fresh_root("store-stale");
    let sess_dir = dir.join("sessions");
    let store = SessionStore::new(&sess_dir);
    let s1 = Session::new(&dir);
    store.save(&s1).unwrap();
    let s2 = Session::new(&dir);
    std::fs::write(
        sess_dir.join(format!("{}.json", s2.id)),
        serde_json::to_string(&s2).unwrap(),
    )
    .unwrap();
    let list = store.list();
    assert_eq!(list.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_undo_redo_and_empty_stacks() {
    let dir = fresh_root("undo-redo");
    let mut s = Session::new(&dir);
    assert!(s.undo().is_none());
    assert!(s.redo().is_none());
    s.push(ChatMessage::user("hello"));
    s.push(ChatMessage::assistant("world", vec![]));
    assert_eq!(s.messages.len(), 2);
    assert!(s.undo().is_some());
    assert!(s.messages.is_empty());
    assert!(s.redo().is_some());
    assert_eq!(s.messages.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_estimate_tokens_and_char_count() {
    let dir = fresh_root("tokens");
    let mut s = Session::new(&dir);
    s.push(ChatMessage::user("abcd".repeat(10))); // 40 chars
    s.push(ChatMessage::assistant(
        "",
        vec![ToolCall { id: "1".into(), name: "read".into(), arguments: "12345678".into() }],
    ));
    assert_eq!(s.user_prompt_count(), 1);
    assert_eq!(s.char_count(), 40);
    assert!(s.estimate_tokens() >= 29);
    let _ = std::fs::remove_dir_all(&dir);
}

macro_rules! compaction_split_tests {
    ($(($fn_name:ident, $keep:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let dir = fresh_root(concat!("cmp-", stringify!($keep)));
                let mut s = Session::new(&dir);
                // Build a 14-message session with tool call/result groups at multiple offsets
                for i in 0..3 {
                    s.push(ChatMessage::user(format!("u{i}")));
                    s.push(ChatMessage::assistant(
                        "",
                        vec![
                            ToolCall { id: format!("a{i}"), name: "read".into(), arguments: "{}".into() },
                            ToolCall { id: format!("b{i}"), name: "ls".into(), arguments: "{}".into() },
                        ],
                    ));
                    s.push(ChatMessage::tool(format!("a{i}"), "read", "ok"));
                    s.push(ChatMessage::tool(format!("b{i}"), "ls", "ok"));
                }
                s.push(ChatMessage::user("final q"));
                s.push(ChatMessage::assistant("final a", vec![]));
                assert_eq!(s.messages.len(), 14);

                let split = s.compaction_split($keep);
                assert!(split <= 14 - $keep);
                if split > 0 {
                    assert_ne!(
                        s.messages[split].role, "tool",
                        "keep_last={} split={} landed on tool message",
                        $keep, split
                    );
                }
                let msg = s.compact_with_summary($keep, Some("sum"));
                if split == 0 {
                    assert_eq!(msg, "Nothing to compact.");
                } else {
                    assert!(msg.contains("Compacted"));
                    assert_eq!(s.messages[0].role, "user");
                    assert_ne!(s.messages[1].role, "tool");
                }
                let _ = std::fs::remove_dir_all(&dir);
            }
        )*
    };
}

compaction_split_tests!(
    (compaction_split_keep_1, 1),
    (compaction_split_keep_2, 2),
    (compaction_split_keep_3, 3),
    (compaction_split_keep_4, 4),
    (compaction_split_keep_5, 5),
    (compaction_split_keep_6, 6),
    (compaction_split_keep_7, 7),
    (compaction_split_keep_8, 8),
    (compaction_split_keep_9, 9),
    (compaction_split_keep_10, 10),
    (compaction_split_keep_11, 11),
    (compaction_split_keep_12, 12),
);

#[test]
fn tool_loop_write_edit_read_round_trip() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-fs");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "fs",
        vec![
            Ok(tool_resp("c1", "write", json!({"path":"a.txt","content":"hello world\n"}))),
            Ok(tool_resp("c2", "edit", json!({"path":"a.txt","old_string":"world","new_string":"rust"}))),
            Ok(tool_resp("c3", "read", json!({"path":"a.txt"}))),
            Ok(stop_resp("FS-DONE")),
        ],
    );
    let out = app.run_turn("write edit read", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "FS-DONE");
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "hello rust\n");
    assert!(app.session.messages.iter().any(|m| m.role == "tool" && m.content.contains("hello rust")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_grep_glob_ls_dispatch() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-search");
    let _env = EnvGuard::isolate(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src").join("lib.rs"), "pub fn needle_fn() {}\n").unwrap();
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "search",
        vec![
            Ok(tool_resp("c1", "grep", json!({"pattern":"needle_fn"}))),
            Ok(tool_resp("c2", "glob", json!({"pattern":"**/*.rs"}))),
            Ok(tool_resp("c3", "ls", json!({"path":"src"}))),
            Ok(stop_resp("SEARCH-DONE")),
        ],
    );
    let out = app.run_turn("search", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "SEARCH-DONE");
    let tools: Vec<_> = app.session.messages.iter().filter(|m| m.role == "tool").collect();
    assert_eq!(tools.len(), 3);
    assert!(tools[0].content.contains("needle_fn"));
    assert!(tools[1].content.contains("lib.rs"));
    assert!(tools[2].content.contains("lib.rs"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_moore_status_and_drive_dispatch() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-moore");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "moore",
        vec![
            Ok(tool_resp("c1", "moore_drive", json!({"verb":"snapshot","arg":"cp"}))),
            Ok(tool_resp("c2", "moore_status", json!({}))),
            Ok(stop_resp("MOORE-DONE")),
        ],
    );
    let out = app.run_turn("moore tools", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "MOORE-DONE");
    assert_eq!(app.session.automaton.snapshots.len(), 1);
    assert_eq!(app.session.automaton.snapshots[0].label, "cp");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_todo_write_updates_session_todos() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-todo");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "todo",
        vec![
            Ok(tool_resp(
                "c1",
                "todo_write",
                json!({"todos":[{"content":"step 1","status":"completed"},{"content":"step 2","status":"in_progress"}]}),
            )),
            Ok(stop_resp("TODO-DONE")),
        ],
    );
    let out = app.run_turn("todos", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "TODO-DONE");
    assert_eq!(app.todos.len(), 2);
    assert_eq!(app.session.todo.len(), 2);
    assert_eq!(app.todos[0].status, "completed");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_memory_add_search_list_dispatch() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-mem");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "mem",
        vec![
            Ok(tool_resp("c1", "memory_add", json!({"text":"combinatorial memory fact","tags":["fact"]}))),
            Ok(tool_resp("c2", "memory_search", json!({"query":"combinatorial"}))),
            Ok(tool_resp("c3", "memory_list", json!({}))),
            Ok(stop_resp("MEM-DONE")),
        ],
    );
    let out = app.run_turn("memory", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "MEM-DONE");
    assert_eq!(app.memory.notes.len(), 1);
    let tools: Vec<_> = app.session.messages.iter().filter(|m| m.role == "tool").collect();
    assert!(tools[1].content.contains("combinatorial memory fact"));
    assert!(tools[2].content.contains("Memory notes: 1"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_durable_tasks_create_get_list_update() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-dtask");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "dt",
        vec![
            Ok(tool_resp("c1", "task_create", json!({"subject":"Build","description":"Build crate"}))),
            Ok(stop_resp("DT-CREATED")),
        ],
    );
    let created = app.run_turn("create durable task", &prov, &mut |_| {}).unwrap();
    assert_eq!(created, "DT-CREATED");
    assert_eq!(app.durable_tasks.len(), 1);
    let task_id = app.durable_tasks[0].id.clone();
    assert!(task_id.starts_with('T'), "unexpected task id: {task_id}");

    let prov = ScriptedProvider::new(
        "dt",
        vec![
            Ok(tool_resp("c2", "task_get", json!({"id": task_id.as_str()}))),
            Ok(tool_resp("c3", "task_update", json!({"id": task_id.as_str(),"status":"completed"}))),
            Ok(tool_resp("c4", "task_list", json!({}))),
            Ok(stop_resp("DT-DONE")),
        ],
    );
    let out = app.run_turn("update durable task", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "DT-DONE");
    assert_eq!(app.durable_tasks.len(), 1);
    assert_eq!(app.durable_tasks[0].status, "completed");
    let tool_msgs: Vec<String> = app
        .session
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.content.clone())
        .collect();
    assert!(
        tool_msgs.iter().any(|m| m.contains(&task_id) && m.contains("completed")),
        "task get/update/list should reference the generated id: {tool_msgs:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_goal_create_update_get_and_autoloop_stop() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-goal");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "goal",
        vec![
            Ok(tool_resp("c1", "create_goal", json!({"objective":"finish loop"}))),
            Ok(tool_resp("c2", "get_goal", json!({}))),
            Ok(stop_resp("MID")),
            Ok(tool_resp("c3", "update_goal", json!({"status":"complete","note":"verified"}))),
            Ok(stop_resp("FINAL")),
        ],
    );
    let out = app.run_with_loop("start", &prov, &mut |_| {}, None).unwrap();
    assert_eq!(out, "FINAL");
    assert!(!app.session.goal.is_active());
    assert_eq!(app.session.goal.audit_notes, vec!["verified"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_unknown_tool_and_disabled_plugin_refusal() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-refuse");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new("unused", vec![]);
    let unknown = app.execute_tool(
        &ToolCall { id: "1".into(), name: "no_such_tool".into(), arguments: "{}".into() },
        &prov,
        None,
        &mut |_| {},
    );
    assert!(unknown.contains("unknown tool"), "{unknown}");
    let disabled = app.execute_tool(
        &ToolCall { id: "2".into(), name: "computer".into(), arguments: r#"{"action":"status"}"#.into() },
        &prov,
        None,
        &mut |_| {},
    );
    assert!(disabled.contains("is disabled"), "{disabled}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_repair_dangling_tool_calls() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-repair");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    app.session.push(ChatMessage::user("hi"));
    app.session.push(ChatMessage::assistant(
        "",
        vec![
            ToolCall { id: "tc1".into(), name: "read".into(), arguments: "{}".into() },
            ToolCall { id: "tc2".into(), name: "ls".into(), arguments: "{}".into() },
        ],
    ));
    app.session.push(ChatMessage::tool("tc1", "read", "ok"));
    app.repair_dangling_tool_calls();
    let tool_msgs: Vec<_> = app.session.messages.iter().filter(|m| m.role == "tool").collect();
    assert_eq!(tool_msgs.len(), 2);
    assert_eq!(tool_msgs[1].tool_call_id.as_deref(), Some("tc2"));
    assert_eq!(tool_msgs[1].content, "Tool execution interrupted.");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_loop_auto_compaction_triggers_on_message_limit() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("tl-cmp");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    app.session.meta.insert("autocompact_max_messages".into(), "4".into());
    app.session.meta.insert("autocompact_keep".into(), "2".into());
    for i in 0..2 {
        app.session.push(ChatMessage::user(format!("u{i}")));
        app.session.push(ChatMessage::assistant(format!("a{i}"), vec![]));
    }
    let prov = ScriptedProvider::new("cmp", vec![Ok(stop_resp("TURN-OK")), Ok(stop_resp("COMPACT-SUM"))]);
    let mut compacted = false;
    let out = app
        .run_turn("go", &prov, &mut |ev| {
            if matches!(ev, AgentEvent::Compacted { .. }) {
                compacted = true;
            }
        })
        .unwrap();
    assert_eq!(out, "TURN-OK");
    assert!(compacted);
    assert!(app.session.messages[0].content.contains("COMPACT-SUM"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn slash_app_help_commands_version_beta_remote() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("sl-1");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    assert!(app.handle_slash("/help").lines.len() > 20);
    assert!(app.handle_slash("/help goal").lines[0].contains("/goal"));
    assert!(app.handle_slash("/commands").lines.len() >= 73);
    assert!(app.handle_slash("/version").lines.join(" ").contains("Oh My OpenCode"));
    assert!(app.handle_slash("/beta").lines.join(" ").contains("stable"));
    assert!(app.handle_slash("/remote").lines.join(" ").contains("not configured"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn slash_app_status_doctor_model_models() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("sl-2");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    assert!(app.handle_slash("/status").lines.iter().any(|l| l.contains("DeepSeek: V4.1 Flash 1214 {TEE}")));
    assert!(app.handle_slash("/doctor").lines.iter().any(|l| l.contains("model lock")));
    assert!(app.handle_slash("/models").lines.iter().any(|l| l.contains("exactly 1 model")));
    assert!(app.handle_slash("/model").lines.iter().any(|l| l.contains("Current model")));
    assert!(app.handle_slash("/model gpt-5").lines.join(" ").contains("Only one model"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn slash_app_agent_agents_thinking_efforts() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("sl-3");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    assert!(app.handle_slash("/agents").lines.iter().any(|l| l.contains("@explore")));
    assert!(app.handle_slash("/agent explore").lines.join(" ").contains("explore"));
    assert_eq!(app.session.active_agent, "explore");
    assert!(app.handle_slash("/thinking high").lines.join(" ").contains("high"));
    assert_eq!(app.session.reasoning, "high");
    assert!(app.handle_slash("/efforts max").lines.join(" ").contains("max"));
    assert_eq!(app.session.reasoning, "max");
    assert!(app.handle_slash("/thinking auto").lines.join(" ").contains("auto"));
    assert_eq!(app.session.reasoning, "auto");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn slash_app_goal_stop_continuation_autoloop() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("sl-4");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    app.handle_slash("/goal build tests");
    assert!(app.session.goal.is_active());
    app.handle_slash("/goal pause");
    assert!(app.session.goal.is_paused());
    app.handle_slash("/goal resume");
    assert!(app.session.goal.is_active());
    app.handle_slash("/stop-continuation");
    assert!(app.session.goal.is_paused());
    app.handle_slash("/goal clear");
    assert!(!app.session.goal.is_active());
    app.handle_slash("/autoloop max 9");
    assert_eq!(app.goal_max_iterations(), 9);
    app.handle_slash("/autoloop off");
    assert!(!app.goal_loop_enabled());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn slash_app_plugins_plugin_tools_computer() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("sl-5");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    assert!(app.handle_slash("/plugins").lines.iter().any(|l| l.contains("core-slash")));
    assert!(app.handle_slash("/tools").lines.iter().any(|l| l.contains("Enabled tools:")));
    assert!(app.handle_slash("/plugin disable core-tools").lines.join(" ").contains("cannot be disabled"));
    assert!(app.handle_slash("/computer on").lines.join(" ").contains("/plugin enable plugin-computer-use"));
    assert!(app.handle_slash("/plugin enable plugin-computer-use").lines.join(" ").contains("enabled"));
    assert!(app.plugins.is_enabled("plugin-computer-use"));
    assert!(app.handle_slash("/computer off").lines.join(" ").contains("disabled"));
    assert!(!app.plugins.is_enabled("plugin-computer-use"));
    app.handle_slash("/plugin disable plugin-web");
    assert!(!app.plugins.is_enabled("plugin-web"));
    app.handle_slash("/plugin enable plugin-web");
    assert!(app.plugins.is_enabled("plugin-web"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn slash_app_moore_memory_sessions_new_clear_undo_redo_after_btw_theme_quit() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("sl-6");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    assert!(app.handle_slash("/moore snapshot s1").lines.join(" ").contains("Snapshot #"));
    assert!(app.handle_slash("/remember key fact").lines.join(" ").contains("Remembered"));
    assert!(app.handle_slash("/memory search key").lines.join(" ").contains("match(es)"));
    app.handle_slash("/after next check");
    assert_eq!(app.session.meta.get("after_prompt").map(String::as_str), Some("next check"));
    app.handle_slash("/btw keep it small");
    assert_eq!(app.session.meta.get("btw").map(String::as_str), Some("keep it small"));
    app.handle_slash("/theme dark");
    assert_eq!(app.theme, "dark");
    app.session.push(ChatMessage::user("hi"));
    app.session.push(ChatMessage::assistant("yo", vec![]));
    app.handle_slash("/undo");
    assert!(app.session.messages.is_empty());
    app.handle_slash("/redo");
    assert_eq!(app.session.messages.len(), 2);
    app.handle_slash("/clear");
    assert!(app.session.messages.is_empty());
    let old_id = app.session.id.clone();
    app.handle_slash("/new fresh");
    assert_ne!(app.session.id, old_id);
    assert!(app.handle_slash("/sessions").lines.len() >= 2);
    assert!(app.handle_slash("/quit").quit);
    assert!(app.handle_slash("/gaol").lines.iter().any(|l| l.contains("/goal")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn depth_bound_zero_and_unlimited_allow_3_levels() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for val in ["0", "unlimited"] {
        let root = fresh_root(&format!("db-{val}"));
        let _env = EnvGuard::isolate(&root);
        std::env::set_var(SUBAGENT_DEPTH_ENV, val);
        let mut app = App::open(&root, SessionPick::Blank).unwrap();
        let prov = ScriptedProvider::new(
            "d3",
            vec![
                Ok(tool_resp("c1", "task", json!({"agent":"explore","prompt":"d2"}))),
                Ok(tool_resp("c2", "task", json!({"agent":"explore","prompt":"d3"}))),
                Ok(stop_resp("D3")),
                Ok(stop_resp("D2")),
                Ok(stop_resp("D1")),
            ],
        );
        let out = app.run_direct_subagent("explore", "d1", &prov, &mut |_| {}, None).unwrap();
        assert!(out.contains("D1"), "{out}");
        assert_eq!(prov.requests.lock().unwrap().len(), 5);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn depth_bound_one_blocks_nested_task_from_depth_1() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("db-1");
    let _env = EnvGuard::isolate(&root);
    std::env::set_var(SUBAGENT_DEPTH_ENV, "1");
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "d1",
        vec![
            Ok(tool_resp("c1", "task", json!({"agent":"explore","prompt":"blocked"}))),
            Ok(stop_resp("DONE-1")),
        ],
    );
    let out = app.run_direct_subagent("explore", "start", &prov, &mut |_| {}, None).unwrap();
    assert!(out.contains("DONE-1"), "{out}");
    let reqs = prov.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[1].messages.iter().any(|m| m.role == "tool" && m.content.contains("Subagent depth limit reached (1)")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn depth_bound_two_allows_depth_2_blocks_depth_3() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("db-2");
    let _env = EnvGuard::isolate(&root);
    std::env::set_var(SUBAGENT_DEPTH_ENV, "2");
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "d2",
        vec![
            Ok(tool_resp("c1", "task", json!({"agent":"explore","prompt":"d2"}))),
            Ok(tool_resp("c2", "task", json!({"agent":"explore","prompt":"d3"}))),
            Ok(stop_resp("D2")),
            Ok(stop_resp("D1")),
        ],
    );
    let out = app.run_direct_subagent("explore", "d1", &prov, &mut |_| {}, None).unwrap();
    assert!(out.contains("D1"), "{out}");
    let reqs = prov.requests.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    assert!(reqs[2].messages.iter().any(|m| m.role == "tool" && m.content.contains("Subagent depth limit reached (2)")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn depth_bound_alias_env_respected_when_primary_empty() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("db-alias");
    let _env = EnvGuard::isolate(&root);
    std::env::set_var(SUBAGENT_DEPTH_ENV, "");
    std::env::set_var(SUBAGENT_DEPTH_ENV_ALIAS, "1");
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    let prov = ScriptedProvider::new(
        "alias",
        vec![
            Ok(tool_resp("c1", "task", json!({"agent":"explore","prompt":"blocked"}))),
            Ok(stop_resp("ALIAS-OK")),
        ],
    );
    let out = app.run_direct_subagent("explore", "start", &prov, &mut |_| {}, None).unwrap();
    assert!(out.contains("ALIAS-OK"), "{out}");
    let reqs = prov.requests.lock().unwrap();
    assert!(reqs[1].messages.iter().any(|m| m.role == "tool" && m.content.contains("Subagent depth limit reached (1)")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn depth_bound_primary_refusal_and_followup_ownership_rejection() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = fresh_root("db-own");
    let _env = EnvGuard::isolate(&root);
    let mut app = App::open(&root, SessionPick::Blank).unwrap();
    app.save().unwrap();
    let prov = ScriptedProvider::new("unused", vec![]);
    for primary in ["sisyphus", "prometheus", "atlas"] {
        let err = app
            .run_direct_subagent(primary, "hi", &prov, &mut |_| {}, None)
            .unwrap_err();
        assert!(err.contains("cannot run as a subagent"), "{err}");
    }
    let missing = app
        .execute_stateful_tool("task", &json!({"agent":"explore","prompt":"x","sessionID":"ses_missing"}), &prov, None, &mut |_| {})
        .unwrap();
    assert_eq!(missing, "Error: Subagent session not found: ses_missing");

    let root_id = app.session.id.clone();
    let foreign = app
        .execute_stateful_tool("task", &json!({"agent":"explore","prompt":"x","sessionID":root_id}), &prov, None, &mut |_| {})
        .unwrap();
    assert_eq!(foreign, format!("Error: Session {root_id} is not a child of the current session"));
    let _ = std::fs::remove_dir_all(&root);
}
