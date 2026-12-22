use omo_agent::app::{AgentEvent, App, SessionPick};
use omo_agent::provider::{ChatProvider, ChatRequest, OpenRouterProvider, ScriptedProvider};
use omo_core::config::{self, HARNESS_ENV_VARS, PROVIDERS, SUBAGENT_DEPTH_ENV, SUBAGENT_DEPTH_ENV_ALIAS};
use omo_core::hooks::{HookEvent, HookOutcome};
use omo_core::logging;
use omo_core::model;
use omo_core::session::{ChatMessage, Session};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn lock_env() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

struct EnvRestore {
    vars: Vec<(&'static str, Option<OsString>)>,
}

impl EnvRestore {
    fn capture() -> Self {
        let keys = [
            "HOME",
            "USERPROFILE",
            "OMO_HOME",
            "OMO_CODE_HOME",
            "OMO_PLUGINS_DIR",
            "OPENROUTER_API_KEY",
            "OMO_OPENROUTER_API_KEY",
            "OPENCODE_API_KEY",
            "OMO_OPENCODE_API_KEY",
            SUBAGENT_DEPTH_ENV,
            SUBAGENT_DEPTH_ENV_ALIAS,
            "OMO_LOG",
            "DO_NOT_TRACK",
            "OMO_TRUST_WORKSPACE",
            "OMO_STRICT_READ_ONLY",
        ];
        let vars = keys.iter().map(|&k| (k, std::env::var_os(k))).collect();
        for k in keys {
            std::env::remove_var(k);
        }
        Self { vars }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (k, v) in &self.vars {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

struct TempWorkspace {
    root: PathBuf,
    home: PathBuf,
    _code: PathBuf,
    cwd: PathBuf,
    logs: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "omo-harness-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("omo-home");
        let code = root.join("omo-code");
        let cwd = root.join("ws");
        let logs = code.join("logs");
        let fake_profile = root.join("user-profile");
        for dir in [&home, &code, &cwd, &logs, &fake_profile] {
            std::fs::create_dir_all(dir).expect("create temp dir");
        }
        std::env::set_var("HOME", &fake_profile);
        std::env::set_var("USERPROFILE", &fake_profile);
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        std::env::set_var("OMO_PLUGINS_DIR", root.join("plugins"));
        std::env::set_var("OMO_LOG", "debug");
        logging::init_in(&logs);
        Self {
            root,
            home,
            _code: code,
            cwd,
            logs,
        }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Clone, Debug)]
struct CapturedRequest {
    request_line: String,
    headers: BTreeMap<String, String>,
    body_text: String,
}

impl CapturedRequest {
    fn json_body(&self) -> Value {
        serde_json::from_str(&self.body_text)
            .unwrap_or_else(|e| panic!("invalid captured JSON body ({e}): {}", self.body_text))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

#[derive(Clone, Debug)]
enum MockReply {
    Json { status: u16, body: String },
    Sse { chunks: Vec<String>, chunked: bool },
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        401 => "Unauthorized",
        402 => "Payment Required",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn read_http_request(stream: &mut TcpStream) -> CapturedRequest {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut data: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => panic!("client closed socket before sending HTTP headers"),
            Ok(n) => {
                data.extend_from_slice(&tmp[..n]);
                if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    head_end = pos;
                    break;
                }
            }
            Err(e) => panic!("failed reading HTTP request headers: {e}"),
        }
    }

    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_length = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let body_start = head_end + 4;
    while data.len() < body_start + content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&tmp[..n]),
            Err(e) => panic!("failed reading HTTP request body: {e}"),
        }
    }
    let body_bytes = &data[body_start..(body_start + content_length).min(data.len())];
    CapturedRequest {
        request_line,
        headers,
        body_text: String::from_utf8_lossy(body_bytes).to_string(),
    }
}

struct MockServer {
    url: String,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(replies: Vec<MockReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock server");
        let addr = listener.local_addr().expect("local_addr");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = Arc::clone(&captured);
        let mut queue = VecDeque::from(replies);
        let handle = std::thread::spawn(move || {
            while let Some(reply) = queue.pop_front() {
                let (mut sock, _) = listener.accept().expect("accept mock client");
                let req = read_http_request(&mut sock);
                captured_bg.lock().unwrap().push(req);
                match reply {
                    MockReply::Json { status, body } => {
                        let resp = format!(
                            "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            status_text(status),
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes());
                        let _ = sock.flush();
                    }
                    MockReply::Sse { chunks, chunked } => {
                        if chunked {
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                            let _ = sock.write_all(head.as_bytes());
                            for chunk in chunks {
                                let frame = format!("{:x}\r\n{}\r\n", chunk.len(), chunk);
                                let _ = sock.write_all(frame.as_bytes());
                                let _ = sock.flush();
                            }
                            let _ = sock.write_all(b"0\r\n\r\n");
                            let _ = sock.flush();
                        } else {
                            let full = chunks.concat();
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{full}",
                                full.len()
                            );
                            let _ = sock.write_all(resp.as_bytes());
                            let _ = sock.flush();
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        Self {
            url: format!("http://{addr}/v1/chat/completions"),
            captured,
            handle: Some(handle),
        }
    }

    fn captured(&self) -> Vec<CapturedRequest> {
        self.captured.lock().unwrap().clone()
    }

    fn finish(mut self) -> Vec<CapturedRequest> {
        if let Some(handle) = self.handle.take() {
            handle.join().expect("mock server thread finished cleanly");
        }
        self.captured()
    }
}

fn sse_event(val: Value) -> String {
    format!("data: {val}\n\n")
}

fn shell_hook_entry(name: &str, matcher: Option<&str>, script: &str, fail_open: Option<bool>) -> Value {
    #[cfg(windows)]
    let (cmd, args) = ("cmd", vec!["/C", script]);
    #[cfg(not(windows))]
    let (cmd, args) = ("sh", vec!["-c", script]);
    let mut obj = json!({
        "name": name,
        "command": cmd,
        "args": args,
    });
    if let Some(m) = matcher {
        obj["matcher"] = json!(m);
    }
    if let Some(fo) = fail_open {
        obj["fail_open"] = json!(fo);
    }
    obj
}

#[test]
fn all_providers_complete_roundtrip_headers_body_usage_and_reasoning_toggle() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let _ws = TempWorkspace::new("providers-complete");

    for info in PROVIDERS {
        let key = format!("sk-test-{}-token-987654", info.id);
        let server = MockServer::start(vec![
            MockReply::Json {
                status: 200,
                body: json!({
                    "id": "chatcmpl_1",
                    "model": model::only_model().api_model,
                    "choices": [{
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": format!("hello from {}", info.id),
                            "reasoning": "checked invariants"
                        }
                    }],
                    "usage": {
                        "prompt_tokens": 120,
                        "completion_tokens": 34,
                        "total_tokens": 154
                    }
                })
                .to_string(),
            },
            MockReply::Json {
                status: 200,
                body: json!({
                    "model": model::only_model().api_model,
                    "choices": [{
                        "finish_reason": "stop",
                        "message": {"role": "assistant", "content": "no-reasoning-ok"}
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
                })
                .to_string(),
            },
        ]);

        let provider = if info.id == "openrouter" {
            OpenRouterProvider::new(key.clone())
        } else {
            OpenRouterProvider::for_provider(info.id, key.clone())
                .unwrap_or_else(|| panic!("for_provider missing {}", info.id))
        }
        .with_endpoint(server.url.clone());
        assert_eq!(provider.name(), info.id);

        let tools = vec![json!({
            "type": "function",
            "function": {"name": "read", "parameters": {"type": "object"}}
        })];
        let req = ChatRequest::new(vec![ChatMessage::user("ping")], tools, "xhigh");
        let resp = provider.complete(&req).expect("complete ok");
        assert_eq!(resp.content, format!("hello from {}", info.id));
        assert_eq!(resp.reasoning_text, "checked invariants");
        assert_eq!(resp.usage.prompt_tokens, 120);
        assert_eq!(resp.usage.completion_tokens, 34);
        assert_eq!(resp.usage.total_tokens, 154);

        let req_off = ChatRequest::new(vec![ChatMessage::user("fast")], vec![], "off");
        let resp_off = provider.complete(&req_off).expect("complete off ok");
        assert_eq!(resp_off.content, "no-reasoning-ok");

        let captured = server.finish();
        assert_eq!(captured.len(), 2);
        let first = &captured[0];
        assert!(first.request_line.starts_with("POST /v1/chat/completions "));
        assert_eq!(first.header("authorization"), Some(format!("Bearer {key}").as_str()));
        assert_eq!(first.header("http-referer"), Some("https://langmatter.ai"));
        assert_eq!(first.header("x-title"), Some("Oh My OpenCode (Rust)"));
        assert_eq!(first.header("content-type"), Some("application/json"));

        let body = first.json_body();
        assert_eq!(body["model"], "deepseek/deepseek-v4.1-flash-1214:tee");
        assert_eq!(body["reasoning"]["effort"], "xhigh");
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert!(body.get("stream").is_none());

        let body_off = captured[1].json_body();
        assert!(body_off.get("reasoning").is_none(), "reasoning must be omitted when off: {body_off}");
        assert!(body_off.get("tool_choice").is_none());
    }
}

#[test]
fn streaming_sse_handles_text_reasoning_parallel_tool_calls_and_multi_turn_app_loop() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("streaming-parallel-tools");
    // Persistence assertions below require tracking allowed; DO_NOT_TRACK=1 will
    // short-circuit telemetry once the DNT hardening lands, so explicitly override it.
    std::env::set_var("DO_NOT_TRACK", "0");

    let target_a = ws.cwd.join("alpha.txt");
    let target_b = ws.cwd.join("beta.txt");

    let turn1_chunks = vec![
        sse_event(json!({
            "model": "deepseek/deepseek-v4.1-flash-1214:tee",
            "choices": [{"delta": {"reasoning_content": "plan two writes"}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {"content": "Writing "}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call_alpha",
                "function": {"name": "write", "arguments": "{\"path\":\"alpha.txt\","}
            }]}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 1, "id": "call_beta",
                "function": {"name": "write", "arguments": "{\"path\":\"beta.txt\",\"content\":\"B\"}"}
            }]}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0,
                "function": {"arguments": "\"content\":\"A\"}"}
            }]}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 50, "completion_tokens": 20, "total_tokens": 70}
        })),
        "data: [DONE]\n\n".to_string(),
    ];
    let turn2_chunks = vec![
        sse_event(json!({
            "model": "deepseek/deepseek-v4.1-flash-1214:tee",
            "choices": [{"delta": {"reasoning": "verify both succeeded"}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {"content": "All "}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {"content": "done."}}]
        })),
        sse_event(json!({
            "choices": [{"delta": {}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 80, "completion_tokens": 12, "total_tokens": 92}
        })),
        "data: [DONE]\n\n".to_string(),
    ];

    let server = MockServer::start(vec![
        MockReply::Sse {
            chunks: turn1_chunks,
            chunked: true,
        },
        MockReply::Sse {
            chunks: turn2_chunks,
            chunked: false,
        },
    ]);

    let key = "sk-stream-test-key-abcdef";
    let provider = OpenRouterProvider::for_provider("opencode-go", key)
        .unwrap()
        .with_endpoint(server.url.clone());
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let mut deltas = String::new();
    let mut tool_events = Vec::new();
    let before_tel = logging::telemetry_summary().total_tokens;

    let final_text = app
        .run_turn("write alpha and beta", &provider, &mut |ev| match ev {
            AgentEvent::AssistantDelta(d) => deltas.push_str(&d),
            AgentEvent::ToolCall { name, .. } => tool_events.push(name),
            _ => {}
        })
        .expect("multi-turn stream succeeds");

    assert_eq!(final_text, "All done.");
    assert!(deltas.contains("Writing ") && deltas.contains("All done."), "{deltas}");
    assert_eq!(tool_events, vec!["write", "write"]);
    assert_eq!(std::fs::read_to_string(&target_a).unwrap(), "A");
    assert_eq!(std::fs::read_to_string(&target_b).unwrap(), "B");

    assert_eq!(app.last_usage.prompt_tokens, 80);
    assert_eq!(app.last_usage.completion_tokens, 12);
    assert_eq!(app.last_usage.total_tokens, 92);
    assert!(app.session.estimate_tokens() > 0);

    let status_joined = app.status_report().join("\n");
    assert!(status_joined.contains("Last usage: prompt=80 completion=12 total=92"), "{status_joined}");
    assert!(status_joined.contains("Telemetry:"), "{status_joined}");
    assert!(status_joined.contains("dnt=false"), "{status_joined}");
    assert!(status_joined.contains("remote_upload=false"), "{status_joined}");

    let tel_path = ws.logs.join("telemetry.jsonl");
    let tel_text = std::fs::read_to_string(&tel_path).expect("telemetry.jsonl written");
    let parsed_lines: Vec<Value> = tel_text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("valid telemetry jsonl"))
        .collect();
    let turn_ev = parsed_lines
        .iter()
        .rev()
        .find(|v| v["event"] == "turn_complete" && v["session_id"] == app.session.id)
        .expect("turn_complete event recorded");
    assert_eq!(turn_ev["provider"], "opencode-go");
    assert_eq!(turn_ev["model"], "deepseek/deepseek-v4.1-flash-1214:tee");
    assert_eq!(turn_ev["prompt_tokens"], 130, "turn total accumulates both steps");
    assert_eq!(turn_ev["completion_tokens"], 32);
    assert_eq!(turn_ev["total_tokens"], 162);
    assert_eq!(turn_ev["steps"], 2);
    assert_eq!(turn_ev["do_not_track"], false);
    assert_eq!(turn_ev["remote_upload"], false);
    assert!(!tel_text.contains(key), "API key leaked into telemetry.jsonl");
    assert!(logging::telemetry_summary().total_tokens >= before_tel + 162);
    assert!(
        logging::recent_timings(200).iter().any(|t| t.starts_with("turn:")),
        "turn timing span missing"
    );

    let captured = server.finish();
    assert_eq!(captured.len(), 2);
    for req in &captured {
        assert_eq!(req.header("authorization"), Some(format!("Bearer {key}").as_str()));
        assert!(
            req.header("proxy-authorization").is_none(),
            "relay must strip proxy-authorization before forwarding upstream"
        );
        let b = req.json_body();
        assert_eq!(b["stream"], true);
        assert_eq!(b["stream_options"]["include_usage"], true);
        assert_eq!(b["model"], "deepseek/deepseek-v4.1-flash-1214:tee");
    }
    let second_msgs = captured[1].json_body()["messages"].as_array().unwrap().clone();
    let tool_msgs: Vec<&Value> = second_msgs
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert_eq!(tool_msgs.len(), 2, "both parallel tool results must return to model");
    assert_eq!(tool_msgs[0]["tool_call_id"], "call_alpha");
    assert_eq!(tool_msgs[0]["name"], "write");
    assert_eq!(tool_msgs[1]["tool_call_id"], "call_beta");
    assert_eq!(tool_msgs[1]["name"], "write");
}

#[test]
fn http_error_mapping_and_secret_redaction_cover_401_402_429_5xx() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("http-errors");

    let cases: &[(u16, &str)] = &[
        (401, "auth failed"),
        (402, "credits exhausted"),
        (429, "rate limited"),
        (500, "provider unavailable"),
        (502, "provider unavailable"),
        (503, "provider unavailable"),
    ];
    let raw_key = "raw-nonprefixed-provider-token-xyz789";

    for &(code, expected) in cases {
        let err_body = json!({
            "error": {
                "message": format!("rejected credential {raw_key} and sk-echoed-secret-1234")
            }
        })
        .to_string();

        let server_sync = MockServer::start(vec![MockReply::Json {
            status: code,
            body: err_body.clone(),
        }]);
        let p_sync = OpenRouterProvider::for_provider("opencode-zen", raw_key)
            .unwrap()
            .with_endpoint(server_sync.url.clone());
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let e_sync = p_sync.complete(&req).unwrap_err();
        assert!(e_sync.contains(expected), "HTTP {code} sync err={e_sync}");
        assert!(e_sync.contains(&format!("[HTTP {code}]")), "HTTP {code} sync err={e_sync}");
        assert!(!e_sync.contains(raw_key), "raw key leaked in sync error: {e_sync}");
        assert!(!e_sync.contains("sk-echoed-secret-1234"), "sk- key leaked: {e_sync}");
        server_sync.finish();

        let server_stream = MockServer::start(vec![MockReply::Json {
            status: code,
            body: err_body,
        }]);
        let p_stream = OpenRouterProvider::new(raw_key).with_endpoint(server_stream.url.clone());
        let e_stream = p_stream
            .complete_streaming(&req, &mut |_| {}, None)
            .unwrap_err();
        assert!(e_stream.contains(expected), "HTTP {code} stream err={e_stream}");
        assert!(e_stream.contains(&format!("[HTTP {code}]")), "HTTP {code} stream err={e_stream}");
        assert!(!e_stream.contains(raw_key), "raw key leaked in stream error: {e_stream}");
        assert!(!e_stream.contains("sk-echoed-secret-1234"), "sk- key leaked: {e_stream}");
        server_stream.finish();
    }

    let log_text = std::fs::read_to_string(ws.logs.join("omo.log")).unwrap_or_default();
    assert!(!log_text.contains(raw_key), "raw key leaked into omo.log");
    assert!(!log_text.contains("sk-echoed-secret-1234"), "sk- key leaked into omo.log");
}

#[test]
fn connect_status_doctor_disconnect_persists_per_provider_in_isolated_home() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("connect-matrix");
    std::env::set_var("OPENROUTER_API_KEY", "sk-env-secret-should-not-print");

    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let auth_path = ws.home.join("agent").join("auth.json");

    for info in PROVIDERS {
        let key = format!("sk-matrix-{}-1234567890", info.id);
        let conn = app.handle_slash(&format!("/connect {} {key}", info.id));
        assert!(
            conn.lines.join(" ").contains(&format!("Connected {}", info.name)),
            "{:?}",
            conn.lines
        );
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(saved[info.id]["key"], key);

        let status = app.status_report().join("\n");
        assert!(!status.contains(&key), "status leaked provider key: {status}");
        assert!(!status.contains("sk-env-secret-should-not-print"), "status leaked env key");

        let doctor = app.doctor_report().join("\n");
        for var in HARNESS_ENV_VARS {
            assert!(doctor.contains(&format!("INFO env {var}:")), "missing env var {var} in doctor:\n{doctor}");
        }
        assert!(doctor.contains("INFO env OPENROUTER_API_KEY: set"), "{doctor}");
        assert!(doctor.contains("INFO env OPENCODE_API_KEY: unset"), "{doctor}");
        assert!(!doctor.contains("sk-env-secret-should-not-print"), "doctor leaked env secret");
        assert!(!doctor.contains(&key), "doctor leaked provider secret");

        let disc = app.handle_slash(&format!("/disconnect {}", info.id));
        assert!(
            disc.lines.join(" ").contains(&format!("Disconnected {}", info.name)),
            "{:?}",
            disc.lines
        );
        let after: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert!(after.get(info.id).is_none(), "provider {} still in auth.json", info.id);
    }
    let _ = config::harness_env_report();
}

#[test]
fn lifecycle_hooks_enforce_order_env_vars_matcher_and_fail_closed_blocking() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("lifecycle-hooks");
    std::env::set_var("OPENROUTER_API_KEY", "sk-secret-must-be-scrubbed-from-hooks");

    let trace_file = ws.root.join("hook-trace.txt");
    let blocked_file = ws.cwd.join("blocked.txt");
    let allowed_file = ws.cwd.join("allowed.txt");

    #[cfg(windows)]
    let trace_script = |label: &str| {
        format!(
            ">> \"{}\" echo {label} EVT=%OMO_HOOK_EVENT% SID=%OMO_SESSION_ID% TOOL=%OMO_TOOL_NAME% KEY=%OPENROUTER_API_KEY%",
            trace_file.display()
        )
    };
    #[cfg(not(windows))]
    let trace_script = |label: &str| {
        format!(
            "echo \"{label} EVT=$OMO_HOOK_EVENT SID=$OMO_SESSION_ID TOOL=$OMO_TOOL_NAME KEY=$OPENROUTER_API_KEY\" >> '{}'",
            trace_file.display()
        )
    };
    #[cfg(windows)]
    let deny_write_script = format!(
        "echo policy-denied-write 1>&2 & >> \"{}\" echo DENIED:%OMO_TOOL_NAME% & exit /b 2",
        trace_file.display()
    );
    #[cfg(not(windows))]
    let deny_write_script = format!(
        "echo policy-denied-write >&2; echo \"DENIED:$OMO_TOOL_NAME\" >> '{}'; exit 2",
        trace_file.display()
    );

    let omo_json = json!({
        "hooks": {
            "SessionStart": [shell_hook_entry("session-start", None, &trace_script("START"), None)],
            "PreToolUse": [
                shell_hook_entry("deny-write", Some("write"), &deny_write_script, None),
                shell_hook_entry("allow-read", Some("read"), &trace_script("PRE_READ"), None),
            ],
            "PostToolUse": [
                shell_hook_entry("post-any", Some("read|write"), &trace_script("POST"), None)
            ],
            "Stop": [shell_hook_entry("session-stop", None, &trace_script("STOP"), None)],
        }
    });
    std::fs::write(
        ws.home.join("omo.jsonc"),
        serde_json::to_string_pretty(&omo_json).unwrap(),
    )
    .unwrap();
    std::fs::write(&allowed_file, "safe-content").unwrap();

    let server = MockServer::start(vec![
        MockReply::Sse {
            chunks: vec![
                sse_event(json!({
                    "choices": [{"delta": {"tool_calls": [
                        {"index": 0, "id": "c_read", "function": {"name": "read", "arguments": "{\"path\":\"allowed.txt\"}"}},
                        {"index": 1, "id": "c_write", "function": {"name": "write", "arguments": "{\"path\":\"blocked.txt\",\"content\":\"NOPE\"}"}}
                    ]}}],
                })),
                sse_event(json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})),
                "data: [DONE]\n\n".to_string(),
            ],
            chunked: false,
        },
        MockReply::Sse {
            chunks: vec![
                sse_event(json!({"choices": [{"delta": {"content": "handled"}}]})),
                sse_event(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
                "data: [DONE]\n\n".to_string(),
            ],
            chunked: false,
        },
    ]);

    let provider = OpenRouterProvider::new("sk-unused-local").with_endpoint(server.url.clone());
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let sid = app.session.id.clone();
    let res = app
        .run_turn("read and try write", &provider, &mut |_| {})
        .expect("turn completes after fail-closed tool block");
    assert_eq!(res, "handled");
    assert!(!blocked_file.exists(), "PreToolUse hook failed to prevent write tool execution");

    let captured = server.finish();
    let follow_msgs = captured[1].json_body()["messages"].as_array().unwrap().clone();
    let read_res = follow_msgs
        .iter()
        .find(|m| m["tool_call_id"] == "c_read")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    let write_res = follow_msgs
        .iter()
        .find(|m| m["tool_call_id"] == "c_write")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(read_res.contains("safe-content"), "{read_res}");
    assert!(write_res.contains("blocked by PreToolUse hook 'deny-write'"), "{write_res}");
    assert!(write_res.contains("policy-denied-write"), "{write_res}");

    let trace = std::fs::read_to_string(&trace_file).expect("hook trace written");
    let lines: Vec<&str> = trace.lines().collect();
    assert_eq!(lines.len(), 5, "expected START, PRE_READ, POST(read), DENIED(write), STOP — got: {lines:?}");
    assert!(lines[0].contains("START") && lines[0].contains("EVT=SessionStart") && lines[0].contains(&format!("SID={sid}")), "{}", lines[0]);
    assert!(lines[1].contains("PRE_READ") && lines[1].contains("TOOL=read"), "{}", lines[1]);
    assert!(lines[2].contains("POST") && lines[2].contains("TOOL=read"), "{}", lines[2]);
    assert!(lines[3].contains("DENIED:write"), "{}", lines[3]);
    assert!(lines[4].contains("STOP") && lines[4].contains("EVT=Stop"), "{}", lines[4]);
    assert!(!trace.contains("sk-secret-must-be-scrubbed-from-hooks"), "secret leaked into hook env: {trace}");

    assert_eq!(app.hook_log.total_runs, 5);
    assert_eq!(app.hook_log.total_allowed, 4);
    assert_eq!(app.hook_log.total_blocked, 1);
    assert!(app.hook_log.recent(10).iter().any(|r| {
        r.event == HookEvent::PreToolUse && r.outcome == HookOutcome::Blocked && r.rule_name == "deny-write"
    }));
    let status = app.status_report().join("\n");
    assert!(status.contains("Hooks: 5 configured · runs=5 allowed=4 blocked=1"), "{status}");
    let doctor = app.doctor_report().join("\n");
    assert!(doctor.contains("WARN hooks: 5 rule(s) configured · runs=5 allowed=4 blocked=1"), "{doctor}");
}

#[test]
fn sessions_compaction_agent_overrides_lineage_and_depth_enforcement() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("sessions-lineage-depth");

    // User config adds override; untrusted project tries to inject prompt_append.
    std::fs::write(
        ws.home.join("omo.jsonc"),
        json!({
            "agents": {
                "explore": {
                    "reasoning": "medium",
                    "prompt_append": "USER-EXPLORE-RULE"
                }
            },
            "categories": {
                "quick": {
                    "reasoning": "low"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(ws.cwd.join(".omo")).unwrap();
    std::fs::write(
        ws.cwd.join(".omo").join("omo.jsonc"),
        json!({
            "agents": {
                "explore": { "prompt_append": "UNTRUSTED-PROJECT-INJECT" }
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    assert!(!app.config.workspace_trusted);
    assert_eq!(
        app.config.agent_overrides["explore"].prompt_append.as_deref(),
        Some("USER-EXPLORE-RULE")
    );
    assert_eq!(
        app.config.category_overrides["quick"].reasoning.as_deref(),
        Some("low")
    );
    let explore = app.agents.iter().find(|a| a.id == "explore").expect("explore agent");
    assert_eq!(explore.reasoning, "medium");
    assert!(explore.prompt.contains("USER-EXPLORE-RULE"), "{}", explore.prompt);
    assert!(!explore.prompt.contains("UNTRUSTED-PROJECT-INJECT"), "{}", explore.prompt);

    // Session creation, auto-title, rename, save, switch, and reload from disk.
    let first_id = app.session.id.clone();
    app.session.push(ChatMessage::user("initial prompt title"));
    assert_eq!(app.session.title, "initial prompt title");
    app.session.title = "Renamed Session Alpha".to_string();
    app.save().unwrap();

    let out = app.handle_slash("/new Second Session");
    assert!(out.lines.join(" ").contains("New session"));
    let second_id = app.session.id.clone();
    assert_ne!(first_id, second_id);
    assert_eq!(app.session.title, "Second Session");
    app.save().unwrap();

    let sw = app.handle_slash(&format!("/resume {first_id}"));
    assert!(sw.lines.join(" ").contains("Renamed Session Alpha"), "{:?}", sw.lines);
    assert_eq!(app.session.id, first_id);

    let reloaded = App::open(&ws.cwd, SessionPick::Id(&first_id)).expect("reload first session");
    assert_eq!(reloaded.session.title, "Renamed Session Alpha");
    assert_eq!(reloaded.session.messages.len(), 1);

    // Compaction via mocked loopback provider.
    for i in 0..8 {
        app.session.push(ChatMessage::user(format!(
            "turn-{i} {}",
            "context-payload-".repeat(20)
        )));
    }
    let before_tokens = app.session.estimate_tokens();
    let compact_server = MockServer::start(vec![MockReply::Json {
        status: 200,
        body: json!({
            "model": model::only_model().api_model,
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "Concise summary of turns 0..5"}
            }],
            "usage": {"prompt_tokens": 200, "completion_tokens": 20, "total_tokens": 220}
        })
        .to_string(),
    }]);
    let compact_provider =
        OpenRouterProvider::new("sk-compact-test").with_endpoint(compact_server.url.clone());
    assert!(app.compact_with_provider(&compact_provider, Some(3), Some("test compact"), &mut |_| {}));
    compact_server.finish();
    assert_eq!(app.session.messages.len(), 4, "summary + 3 kept messages");
    assert!(app.session.messages[0].content.contains("Concise summary of turns 0..5"));
    assert_eq!(app.session.meta.get("compaction_count").map(String::as_str), Some("1"));
    assert!(app.session.estimate_tokens() < before_tokens);

    // OMO_SUBAGENT_DEPTH and OPENCODE_SUBAGENT_DEPTH enforcement + causal lineage propagation.
    std::env::set_var(SUBAGENT_DEPTH_ENV, "1");
    let mut depth_app = App::open(&ws.cwd, SessionPick::Blank).expect("depth app");
    assert_eq!(depth_app.config.subagent_depth, config::SubagentDepthLimit::Max(1));
    depth_app.session.thread_id = Some("thr_lineage_test".into());
    depth_app.session.sync_automaton_lineage();
    depth_app.session.automaton.step("prompt");
    let parent_id = depth_app.session.id.clone();
    let parent_seq = depth_app.session.automaton.event_count;
    depth_app.save().expect("persist parent session before lineage verification");

    let child_server = MockServer::start(vec![MockReply::Sse {
        chunks: vec![
            sse_event(json!({"choices": [{"delta": {"content": "child finished"}}]})),
            sse_event(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
            "data: [DONE]\n\n".to_string(),
        ],
        chunked: false,
    }]);
    let child_provider =
        OpenRouterProvider::new("sk-child-test").with_endpoint(child_server.url.clone());
    let task_out = depth_app
        .execute_stateful_tool(
            "task",
            &json!({"subagent_type": "explore", "prompt": "inspect"}),
            &child_provider,
            None,
            &mut |_| {},
        )
        .expect("task tool handled");
    child_server.finish();
    assert!(task_out.contains("Subagent explore finished"), "{task_out}");

    let run = depth_app.subagents.last().expect("subagent run").clone();
    let child: Session = depth_app.store.load(&run.session_id).expect("child persisted");
    assert_eq!(child.thread_id.as_deref(), Some("thr_lineage_test"));
    assert_eq!(child.parent_id.as_deref(), Some(parent_id.as_str()));
    assert_eq!(child.depth, 1);
    assert!(!child.automaton.transitions.is_empty());
    for tr in &child.automaton.transitions {
        assert_eq!(tr.thread_id.as_deref(), Some("thr_lineage_test"));
        assert_eq!(tr.parent_session_id.as_deref(), Some(parent_id.as_str()));
        assert_eq!(tr.parent_seq, Some(parent_seq));
        assert_eq!(tr.subagent_run_id.as_deref(), Some(run.id.as_str()));
    }

    // At depth 1 with OMO_SUBAGENT_DEPTH=1, spawning a nested child must fail closed.
    let mut nested = App::open_thread_reply(&ws.cwd, &run.session_id).expect("open child thread");
    assert_eq!(nested.depth, 1);
    let nested_err = nested
        .execute_stateful_tool(
            "task",
            &json!({"subagent_type": "explore", "prompt": "too deep"}),
            &OpenRouterProvider::new("sk-unused"),
            None,
            &mut |_| {},
        )
        .unwrap();
    assert!(nested_err.contains("Subagent depth limit reached (1)"), "{nested_err}");

    // Alias OPENCODE_SUBAGENT_DEPTH is honored when OMO_SUBAGENT_DEPTH is unset.
    std::env::remove_var(SUBAGENT_DEPTH_ENV);
    std::env::set_var(SUBAGENT_DEPTH_ENV_ALIAS, "2");
    let alias_app = App::open(&ws.cwd, SessionPick::Blank).expect("alias app");
    assert_eq!(alias_app.config.subagent_depth, config::SubagentDepthLimit::Max(2));
}

#[test]
fn agent_turn_with_do_not_track_persists_no_telemetry() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    std::env::set_var("DO_NOT_TRACK", "1");
    let ws = TempWorkspace::new("dnt-no-telemetry");
    let provider = ScriptedProvider::text("scripted", "hello");
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let out = app
        .run_turn("hi", &provider, &mut |_| {})
        .expect("scripted turn succeeds");
    assert_eq!(out, "hello");
    assert!(
        !ws.logs.join("telemetry.jsonl").exists(),
        "DO_NOT_TRACK=1 must not create or write telemetry.jsonl"
    );
    let status = app.status_report().join("\n");
    assert!(status.contains("dnt=true"), "{status}");
    assert!(status.contains("remote_upload=false"), "{status}");
}
