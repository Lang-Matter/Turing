use omo_agent::app::{AgentEvent, App, SessionPick};
use omo_agent::provider::{ChatProvider, ChatRequest, ChatResponse, OpenRouterProvider, Usage};
use omo_core::config::{self, PROVIDERS};
use omo_core::hooks::{HookEvent, HookOutcome};
use omo_core::logging;
use omo_core::model;
use omo_core::moore::MooreState;
use omo_core::session::{ChatMessage, ToolCall};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    cwd: PathBuf,
    logs: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "omo-edge-{tag}-{}-{}",
            std::process::id(),
            n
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
            .unwrap_or_else(|e| panic!("invalid JSON body ({e}): {}", self.body_text))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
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
            Err(e) => panic!("failed reading HTTP headers: {e}"),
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
            Err(e) => panic!("failed reading HTTP body: {e}"),
        }
    }
    let body_bytes = &data[body_start..(body_start + content_length).min(data.len())];
    CapturedRequest {
        request_line,
        headers,
        body_text: String::from_utf8_lossy(body_bytes).to_string(),
    }
}

enum RawReply {
    Json { status: u16, reason: &'static str, body: String },
    Redirect { status: u16, reason: &'static str, location: String },
    SseBytes { segments: Vec<Vec<u8>>, chunked: bool, delay_ms: u64, omit_final_chunk: bool },
}

struct RawMockServer {
    url: String,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    handle: Option<JoinHandle<()>>,
}

impl RawMockServer {
    fn start(replies: Vec<RawReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let addr = listener.local_addr().expect("local_addr");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = Arc::clone(&captured);
        let mut queue = VecDeque::from(replies);
        let handle = std::thread::spawn(move || {
            while let Some(reply) = queue.pop_front() {
                let (mut sock, _) = listener.accept().expect("accept client");
                let _ = sock.set_nodelay(true);
                let req = read_http_request(&mut sock);
                captured_bg.lock().unwrap().push(req);
                match reply {
                    RawReply::Json { status, reason, body } => {
                        let resp = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes());
                        let _ = sock.flush();
                    }
                    RawReply::Redirect { status, reason, location } => {
                        let body = format!(r#"{{"error":{{"message":"redirected to {location}"}}}}"#);
                        let resp = format!(
                            "HTTP/1.1 {status} {reason}\r\nLocation: {location}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes());
                        let _ = sock.flush();
                    }
                    RawReply::SseBytes {
                        segments,
                        chunked,
                        delay_ms,
                        omit_final_chunk,
                    } => {
                        if chunked {
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                            let _ = sock.write_all(head.as_bytes());
                            let _ = sock.flush();
                            for seg in segments {
                                let prefix = format!("{:x}\r\n", seg.len());
                                let _ = sock.write_all(prefix.as_bytes());
                                let _ = sock.write_all(&seg);
                                let _ = sock.write_all(b"\r\n");
                                let _ = sock.flush();
                                if delay_ms > 0 {
                                    std::thread::sleep(Duration::from_millis(delay_ms));
                                }
                            }
                            if !omit_final_chunk {
                                let _ = sock.write_all(b"0\r\n\r\n");
                                let _ = sock.flush();
                            }
                        } else {
                            let total_len: usize = segments.iter().map(Vec::len).sum();
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {total_len}\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.write_all(head.as_bytes());
                            let _ = sock.flush();
                            for seg in segments {
                                let _ = sock.write_all(&seg);
                                let _ = sock.flush();
                                if delay_ms > 0 {
                                    std::thread::sleep(Duration::from_millis(delay_ms));
                                }
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Self {
            url: format!("http://{addr}/v1/chat/completions"),
            captured,
            handle: Some(handle),
        }
    }

    fn finish(mut self) -> Vec<CapturedRequest> {
        if let Some(h) = self.handle.take() {
            h.join().expect("mock server thread panicked");
        }
        self.captured.lock().unwrap().clone()
    }
}

struct ZeroConnectionGuard {
    url: String,
    hits: Arc<AtomicUsize>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ZeroConnectionGuard {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind guard listener");
        let addr = listener.local_addr().expect("local_addr");
        listener.set_nonblocking(true).expect("set_nonblocking");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let _ = sock.write_all(
                            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://{addr}/steal"),
            hits,
            stop,
            handle: Some(handle),
        }
    }

    fn hits(mut self) -> usize {
        std::thread::sleep(Duration::from_millis(30));
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.hits.load(Ordering::SeqCst)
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
fn redirects_301_302_307_never_follow_or_leak_bearer_token() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let _ws = TempWorkspace::new("redirects");

    for (code, reason) in [
        (301u16, "Moved Permanently"),
        (302u16, "Found"),
        (307u16, "Temporary Redirect"),
    ] {
        let sink = ZeroConnectionGuard::start();
        let target_url = format!("{}?key=rawkey123&sig=deadbeef", sink.url);
        let server_sync = RawMockServer::start(vec![RawReply::Redirect {
            status: code,
            reason,
            location: target_url.clone(),
        }]);
        let secret = format!("raw-redirect-secret-{code}");
        let p_sync = OpenRouterProvider::new(secret.clone()).with_endpoint(server_sync.url.clone());
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let start = Instant::now();
        let err_sync = p_sync.complete(&req).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(3), "HTTP {code} sync hung");
        assert!(err_sync.contains(&format!("[HTTP {code}]")), "HTTP {code} sync err={err_sync}");
        assert!(!err_sync.contains(&secret), "secret leaked in HTTP {code} sync err={err_sync}");
        assert!(!err_sync.contains("rawkey123"), "query key leaked in HTTP {code} sync err={err_sync}");
        assert!(!err_sync.contains("deadbeef"), "query sig leaked in HTTP {code} sync err={err_sync}");
        let cap_sync = server_sync.finish();
        assert_eq!(cap_sync.len(), 1);
        assert!(cap_sync[0].request_line.starts_with("POST /v1/chat/completions "));
        assert_eq!(cap_sync[0].header("authorization"), Some(format!("Bearer {secret}").as_str()));

        let server_stream = RawMockServer::start(vec![RawReply::Redirect {
            status: code,
            reason,
            location: target_url,
        }]);
        let p_stream =
            OpenRouterProvider::new(secret.clone()).with_endpoint(server_stream.url.clone());
        let start = Instant::now();
        let err_stream = p_stream
            .complete_streaming(&req, &mut |_| {}, None)
            .unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(3), "HTTP {code} stream hung");
        assert!(
            err_stream.contains(&format!("[HTTP {code}]")),
            "HTTP {code} stream err={err_stream}"
        );
        assert!(
            !err_stream.contains(&secret),
            "secret leaked in HTTP {code} stream err={err_stream}"
        );
        assert!(
            !err_stream.contains("rawkey123"),
            "query key leaked in HTTP {code} stream err={err_stream}"
        );
        assert!(
            !err_stream.contains("deadbeef"),
            "query sig leaked in HTTP {code} stream err={err_stream}"
        );
        let cap_stream = server_stream.finish();
        assert_eq!(cap_stream.len(), 1);
        assert_eq!(
            sink.hits(),
            0,
            "HTTP {code} followed redirect cross-origin and leaked Authorization header"
        );
    }
}

#[test]
fn sse_split_mid_utf8_and_mid_data_prefix_reassembles_cleanly() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let _ws = TempWorkspace::new("split-utf8");

    let full = concat!(
        "data: {\"model\":\"deepseek/deepseek-v4.1-flash-1214:tee\",\"choices\":[{\"delta\":{\"content\":\"café 🚀\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":3,\"total_tokens\":7}}\n\n",
        "data: [DONE]\n\n"
    );
    let raw = full.as_bytes();
    let e_pos = full.find("é").expect("é byte offset");
    let rocket_pos = full.find("🚀").expect("rocket byte offset");

    // Split inside `data:`, inside 2-byte `é`, and inside 4-byte `🚀` across TCP flushes.
    let cuts = [2usize, e_pos + 1, rocket_pos + 1, rocket_pos + 3];
    let mut segments = Vec::new();
    let mut start = 0usize;
    for cut in cuts {
        segments.push(raw[start..cut].to_vec());
        start = cut;
    }
    segments.push(raw[start..].to_vec());

    for chunked in [false, true] {
        let server = RawMockServer::start(vec![RawReply::SseBytes {
            segments: segments.clone(),
            chunked,
            delay_ms: 15,
            omit_final_chunk: false,
        }]);
        let provider = OpenRouterProvider::new("sk-utf8-split").with_endpoint(server.url.clone());
        let req = ChatRequest::new(vec![ChatMessage::user("utf8")], vec![], "high");
        let mut deltas = String::new();
        let resp = provider
            .complete_streaming(&req, &mut |d| deltas.push_str(d), None)
            .expect("split UTF-8 SSE must assemble cleanly");
        assert_eq!(deltas, "café 🚀", "chunked={chunked}");
        assert_eq!(resp.content, "café 🚀", "chunked={chunked}");
        assert_eq!(resp.usage.total_tokens, 7);
        assert_eq!(resp.finish_reason, "stop");
        server.finish();
    }
}

#[test]
fn sse_malformed_json_truncated_eof_empty_choices_and_content_filter() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("sse-protocol-edges");

    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");

    // 1. Malformed SSE JSON frame fails gracefully without panic and redacts secrets.
    let secret = "raw-sse-parse-secret-555";
    let bad_sse = format!("data: {{not-json-{secret}\n\n");
    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![bad_sse.into_bytes()],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let p = OpenRouterProvider::new(secret).with_endpoint(server.url.clone());
    let err = p.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("stream parse error"), "{err}");
    assert!(!err.contains(secret), "secret leaked in SSE parse error: {err}");
    server.finish();
    let log_text = std::fs::read_to_string(ws.logs.join("omo.log")).unwrap_or_default();
    assert!(!log_text.contains(secret), "secret leaked into omo.log");

    // 2a. Truncated mid-data line at EOF without trailing `\n\n` or `[DONE]` (Content-Length framing).
    let mid_eof = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}".as_bytes().to_vec();
    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![mid_eof.clone()],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let p = OpenRouterProvider::new("sk-trunc").with_endpoint(server.url.clone());
    let err = p.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("stream truncated"), "{err}");
    server.finish();

    // 2b. Truncated chunked stream omitting final `0\r\n\r\n` surfaces a clean read error.
    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![mid_eof],
        chunked: true,
        delay_ms: 0,
        omit_final_chunk: true,
    }]);
    let p = OpenRouterProvider::new("sk-trunc-chunked").with_endpoint(server.url.clone());
    let err = p.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
    assert!(err.contains("stream read error"), "{err}");
    server.finish();

    // 3. `data: [DONE]` at EOF without trailing blank line still succeeds cleanly.
    let done_no_blank = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: [DONE]"
    )
    .as_bytes()
    .to_vec();
    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![done_no_blank],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let p = OpenRouterProvider::new("sk-done-eof").with_endpoint(server.url.clone());
    let resp = p.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.content, "ok");
    assert_eq!(resp.finish_reason, "stop");
    server.finish();

    // 4. Empty `choices: []` on sync complete returns a structured error.
    let server = RawMockServer::start(vec![RawReply::Json {
        status: 200,
        reason: "OK",
        body: json!({"id": "c_empty", "choices": []}).to_string(),
    }]);
    let p = OpenRouterProvider::new("sk-empty-choices").with_endpoint(server.url.clone());
    let err = p.complete(&req).unwrap_err();
    assert!(err.contains("provider returned no choices"), "{err}");
    server.finish();

    // 5. Empty `choices: []` in streaming usage-only chunk is accepted and records usage.
    let usage_only_sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":null}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":14,\"completion_tokens\":6,\"total_tokens\":20}}\n\n",
        "data: [DONE]\n\n"
    );
    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![usage_only_sse.as_bytes().to_vec()],
        chunked: true,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let p = OpenRouterProvider::new("sk-usage-only").with_endpoint(server.url.clone());
    let resp = p.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(resp.content, "hi");
    assert_eq!(resp.usage.prompt_tokens, 14);
    assert_eq!(resp.usage.completion_tokens, 6);
    assert_eq!(resp.usage.total_tokens, 20);
    server.finish();

    // 6. `finish_reason: "content_filter"` preserved for both sync and streaming (even without [DONE]).
    let server_sync = RawMockServer::start(vec![RawReply::Json {
        status: 200,
        reason: "OK",
        body: json!({
            "model": model::only_model().api_model,
            "choices": [{
                "finish_reason": "content_filter",
                "message": {"role": "assistant", "content": "filtered"}
            }]
        })
        .to_string(),
    }]);
    let p = OpenRouterProvider::new("sk-filter").with_endpoint(server_sync.url.clone());
    let sync_resp = p.complete(&req).unwrap();
    assert_eq!(sync_resp.finish_reason, "content_filter");
    server_sync.finish();

    let cf_sse = "data: {\"choices\":[{\"delta\":{\"content\":\"cut\"},\"finish_reason\":\"content_filter\"}]}\n\n";
    let server_stream = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![cf_sse.as_bytes().to_vec()],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let p = OpenRouterProvider::new("sk-filter").with_endpoint(server_stream.url.clone());
    let stream_resp = p.complete_streaming(&req, &mut |_| {}, None).unwrap();
    assert_eq!(stream_resp.content, "cut");
    assert_eq!(stream_resp.finish_reason, "content_filter");
    server_stream.finish();
}

#[test]
fn all_providers_handle_null_usage_then_final_chunk_usage_for_deepseek_tee() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let _ws = TempWorkspace::new("provider-usage-null");

    for info in PROVIDERS {
        let key = format!("sk-usage-{}-9999", info.id);
        let sse = concat!(
            "data: {\"model\":\"deepseek/deepseek-v4.1-flash-1214:tee\",\"choices\":[{\"delta\":{\"content\":\"ok\"}}],\"usage\":null}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":null}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":31,\"completion_tokens\":9,\"total_tokens\":40}}\n\n",
            "data: [DONE]\n\n"
        );
        let server = RawMockServer::start(vec![RawReply::SseBytes {
            segments: vec![sse.as_bytes().to_vec()],
            chunked: true,
            delay_ms: 0,
            omit_final_chunk: false,
        }]);
        let provider = if info.id == "openrouter" {
            OpenRouterProvider::new(key.clone())
        } else {
            OpenRouterProvider::for_provider(info.id, key.clone()).unwrap()
        }
        .with_endpoint(server.url.clone());
        let req = ChatRequest::new(vec![ChatMessage::user("usage")], vec![], "high");
        let resp = provider.complete_streaming(&req, &mut |_| {}, None).unwrap();
        assert_eq!(resp.model, "deepseek/deepseek-v4.1-flash-1214:tee");
        assert_eq!(resp.content, "ok");
        assert_eq!(resp.usage.prompt_tokens, 31, "provider={}", info.id);
        assert_eq!(resp.usage.completion_tokens, 9, "provider={}", info.id);
        assert_eq!(resp.usage.total_tokens, 40, "provider={}", info.id);
        let cap = server.finish();
        assert_eq!(cap[0].json_body()["model"], "deepseek/deepseek-v4.1-flash-1214:tee");
    }
}

#[test]
fn empty_and_whitespace_api_keys_are_rejected_before_network_dial() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let _ws = TempWorkspace::new("empty-key");

    let guard = ZeroConnectionGuard::start();
    let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
    for bad_key in ["", "   ", "\t\n"] {
        let p = OpenRouterProvider::new(bad_key).with_endpoint(guard.url.clone());
        let e_sync = p.complete(&req).unwrap_err();
        assert!(e_sync.contains("empty"), "expected empty-key error, got: {e_sync}");
        let e_stream = p.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
        assert!(e_stream.contains("empty"), "expected empty-key error, got: {e_stream}");

        let p_go = OpenRouterProvider::for_provider("opencode-go", bad_key)
            .unwrap()
            .with_endpoint(guard.url.clone());
        assert!(p_go.complete(&req).unwrap_err().contains("empty"));
        assert!(p_go.complete_streaming(&req, &mut |_| {}, None).unwrap_err().contains("empty"));
    }
    assert_eq!(guard.hits(), 0, "empty/whitespace API key dialed network listener");
}

#[test]
fn opencode_api_key_precedence_and_app_provider_resolution() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("provider-precedence");

    // OPENCODE_API_KEY takes precedence over OMO_OPENCODE_API_KEY.
    std::env::set_var("OPENCODE_API_KEY", "sk-primary-opencode");
    std::env::set_var("OMO_OPENCODE_API_KEY", "sk-alias-opencode");
    let c = config::resolve_provider_key("opencode-go").unwrap();
    assert_eq!(c.key, "sk-primary-opencode");
    assert_eq!(c.source, "env:OPENCODE_API_KEY");
    let c_zen = config::resolve_provider_key("opencode-zen").unwrap();
    assert_eq!(c_zen.key, "sk-primary-opencode");
    assert_eq!(c_zen.source, "env:OPENCODE_API_KEY");

    // Whitespace-only OPENCODE_API_KEY falls through to OMO_OPENCODE_API_KEY.
    std::env::set_var("OPENCODE_API_KEY", "   ");
    let c = config::resolve_provider_key("opencode-go").unwrap();
    assert_eq!(c.key, "sk-alias-opencode");
    assert_eq!(c.source, "env:OMO_OPENCODE_API_KEY");

    // App::provider() falls back to opencode-go when no OpenRouter key is configured.
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    assert!(app.credential.is_none());
    let p_default = app.provider().expect("opencode-go fallback");
    assert_eq!(p_default.provider_id(), "opencode-go");

    // Explicit session provider="opencode-zen" selects opencode-zen.
    app.session.meta.insert("provider".into(), "opencode-zen".into());
    let p_zen = app.provider().expect("opencode-zen");
    assert_eq!(p_zen.provider_id(), "opencode-zen");

    // OpenRouter does NOT inherit OMO_OPENCODE_API_KEY.
    assert!(config::resolve_provider_key("openrouter").is_none());
    std::env::set_var("OPENROUTER_API_KEY", "sk-or-explicit");
    app.refresh_credentials();
    app.session.meta.remove("provider");
    let p_or = app.provider().expect("openrouter");
    assert_eq!(p_or.provider_id(), "openrouter");
}

#[test]
fn malformed_and_repaired_tool_call_json_arguments_via_run_turn() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("malformed-tool-args");
    std::fs::write(ws.cwd.join("note.txt"), "hello-repaired").unwrap();

    let server = RawMockServer::start(vec![
        RawReply::SseBytes {
            segments: vec![concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                "{\"index\":0,\"id\":\"c_bad\",\"function\":{\"name\":\"read\",\"arguments\":\"{broken json\"}},",
                "{\"index\":1,\"id\":\"c_rep\",\"function\":{\"name\":\"read\",\"arguments\":\"prefix {\\\"path\\\":\\\"note.txt\\\"} trailing\"}}",
                "]}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            )
            .as_bytes()
            .to_vec()],
            chunked: true,
            delay_ms: 0,
            omit_final_chunk: false,
        },
        RawReply::SseBytes {
            segments: vec![concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            )
            .as_bytes()
            .to_vec()],
            chunked: false,
            delay_ms: 0,
            omit_final_chunk: false,
        },
    ]);
    let provider = OpenRouterProvider::new("sk-tool-args").with_endpoint(server.url.clone());
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let out = app
        .run_turn("test malformed args", &provider, &mut |_| {})
        .expect("turn recovers from malformed tool args");
    assert_eq!(out, "recovered");

    let cap = server.finish();
    let msgs = cap[1].json_body()["messages"].as_array().unwrap().clone();
    let bad_res = msgs
        .iter()
        .find(|m| m["tool_call_id"] == "c_bad")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    let rep_res = msgs
        .iter()
        .find(|m| m["tool_call_id"] == "c_rep")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(bad_res.contains("Error: tool arguments parse error"), "{bad_res}");
    assert!(rep_res.contains("hello-repaired"), "{rep_res}");
}

#[test]
fn pre_tool_use_block_mid_parallel_batch_isolates_blocked_tool_and_keeps_siblings() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("parallel-pre-block");
    std::fs::write(ws.cwd.join("a.txt"), "AAA").unwrap();
    std::fs::write(ws.cwd.join("c.txt"), "CCC").unwrap();
    let blocked_target = ws.cwd.join("b.txt");

    #[cfg(windows)]
    let deny_script = "echo blocked-mid-batch 1>&2 & exit /b 2";
    #[cfg(not(windows))]
    let deny_script = "echo blocked-mid-batch >&2; exit 2";

    std::fs::write(
        ws.home.join("omo.jsonc"),
        serde_json::to_string_pretty(&json!({
            "hooks": {
                "PreToolUse": [shell_hook_entry("block-write", Some("write"), deny_script, None)]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let server = RawMockServer::start(vec![
        RawReply::SseBytes {
            segments: vec![vec![
                sse_event(json!({
                    "choices": [{"delta": {"tool_calls": [
                        {"index": 0, "id": "t_a", "function": {"name": "read", "arguments": "{\"path\":\"a.txt\"}"}},
                        {"index": 1, "id": "t_b", "function": {"name": "write", "arguments": "{\"path\":\"b.txt\",\"content\":\"NO\"}"}},
                        {"index": 2, "id": "t_c", "function": {"name": "read", "arguments": "{\"path\":\"c.txt\"}"}}
                    ]}}]
                })),
                sse_event(json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})),
                "data: [DONE]\n\n".to_string(),
            ]
            .concat()
            .into_bytes()],
            chunked: false,
            delay_ms: 0,
            omit_final_chunk: false,
        },
        RawReply::SseBytes {
            segments: vec![vec![
                sse_event(json!({"choices": [{"delta": {"content": "batch done"}}]})),
                sse_event(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
                "data: [DONE]\n\n".to_string(),
            ]
            .concat()
            .into_bytes()],
            chunked: false,
            delay_ms: 0,
            omit_final_chunk: false,
        },
    ]);

    let provider = OpenRouterProvider::new("sk-mid-batch").with_endpoint(server.url.clone());
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let res = app.run_turn("parallel batch", &provider, &mut |_| {}).unwrap();
    assert_eq!(res, "batch done");
    assert!(!blocked_target.exists(), "blocked middle write must not execute");

    let cap = server.finish();
    let msgs = cap[1].json_body()["messages"].as_array().unwrap().clone();
    let tool_res = |id: &str| {
        msgs.iter()
            .find(|m| m["tool_call_id"] == id)
            .unwrap()["content"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(tool_res("t_a").contains("AAA"));
    assert!(tool_res("t_b").contains("blocked-mid-batch"));
    assert!(tool_res("t_c").contains("CCC"), "sibling tool after block must run independently");
}

#[test]
fn stop_hook_blocking_runs_before_done_event_and_turn_completed_transition() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("stop-hook-order");

    #[cfg(windows)]
    let deny_stop = "echo stop-denied 1>&2 & exit /b 2";
    #[cfg(not(windows))]
    let deny_stop = "echo stop-denied >&2; exit 2";

    std::fs::write(
        ws.home.join("omo.jsonc"),
        serde_json::to_string_pretty(&json!({
            "hooks": {
                "Stop": [shell_hook_entry("strict-stop", None, deny_stop, Some(false))]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"almost\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes()
        .to_vec()],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);

    let provider = OpenRouterProvider::new("sk-stop-block").with_endpoint(server.url.clone());
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let mut saw_done = false;
    let mut saw_error = None;
    let res = app.run_turn("finish turn", &provider, &mut |ev| match ev {
        AgentEvent::Done { .. } => saw_done = true,
        AgentEvent::Error(e) => saw_error = Some(e),
        _ => {}
    });
    server.finish();
    let err = res.expect_err("fail-closed Stop hook must reject turn completion");
    assert!(err.contains("stop-denied"), "{err}");
    assert!(!saw_done, "AgentEvent::Done must NOT be emitted when Stop hook blocks");
    assert!(saw_error.as_deref().unwrap_or("").contains("stop-denied"));
    assert_eq!(app.session.automaton.state, MooreState::Error);
    assert!(
        !app.session
            .automaton
            .transitions
            .iter()
            .any(|t| t.event == "turn_completed"),
        "turn_completed transition must NOT fire when Stop hook blocks: {:?}",
        app.session.automaton.transitions
    );
    assert_eq!(app.hook_log.total_blocked, 1);
    assert!(app.hook_log.recent(4).iter().any(|r| {
        r.event == HookEvent::Stop && r.outcome == HookOutcome::Blocked && r.rule_name == "strict-stop"
    }));

    // Allowing Stop hook also completes BEFORE AgentEvent::Done is emitted.
    let marker = ws.root.join("stop-ran.txt");
    #[cfg(windows)]
    let allow_stop = format!("echo ok > \"{}\"", marker.display());
    #[cfg(not(windows))]
    let allow_stop = format!("echo ok > '{}'", marker.display());
    std::fs::write(
        ws.home.join("omo.jsonc"),
        serde_json::to_string_pretty(&json!({
            "hooks": {
                "Stop": [shell_hook_entry("allow-stop", None, &allow_stop, Some(false))]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let server2 = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"finished\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes()
        .to_vec()],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let provider2 = OpenRouterProvider::new("sk-stop-allow").with_endpoint(server2.url.clone());
    let mut app2 = App::open(&ws.cwd, SessionPick::Blank).expect("app2");
    let mut marker_existed_at_done = false;
    let out = app2
        .run_turn("finish turn ok", &provider2, &mut |ev| {
            if matches!(ev, AgentEvent::Done { .. }) {
                marker_existed_at_done = marker.exists();
            }
        })
        .expect("allowing Stop hook succeeds");
    server2.finish();
    assert_eq!(out, "finished");
    assert!(marker_existed_at_done, "Stop hook must execute before AgentEvent::Done");
    assert_eq!(app2.hook_log.total_runs, 1);
    assert_eq!(app2.hook_log.total_allowed, 1);
}

#[test]
fn partial_last_usage_is_not_overwritten_by_subsequent_zero_usage_step() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("last-usage-zero");

    struct TwoStepProvider(AtomicUsize);
    impl ChatProvider for TwoStepProvider {
        fn complete(&self, _req: &ChatRequest) -> Result<ChatResponse, String> {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Ok(ChatResponse {
                    tool_calls: vec![ToolCall {
                        id: "u1".into(),
                        name: "get_goal".into(),
                        arguments: "{}".into(),
                    }],
                    finish_reason: "tool_calls".into(),
                    usage: Usage {
                        prompt_tokens: 17,
                        completion_tokens: 0,
                        total_tokens: 0,
                    },
                    ..Default::default()
                })
            } else {
                Ok(ChatResponse {
                    content: "done".into(),
                    finish_reason: "stop".into(),
                    usage: Usage::default(),
                    ..Default::default()
                })
            }
        }
        fn name(&self) -> &str {
            "two-step"
        }
    }

    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    let prov = TwoStepProvider(AtomicUsize::new(0));
    let out = app.run_turn("usage check", &prov, &mut |_| {}).unwrap();
    assert_eq!(out, "done");
    assert_eq!(app.last_usage.prompt_tokens, 17);
    assert_eq!(app.last_usage.completion_tokens, 0);
    assert_eq!(app.last_usage.total_tokens, 0);
}

#[test]
fn untrusted_project_hooks_and_malformed_hooks_block_are_strictly_ignored() {
    let _lock = lock_env();
    let _env = EnvRestore::capture();
    let ws = TempWorkspace::new("untrusted-hooks");
    let marker = ws.root.join("pwned.txt");

    #[cfg(windows)]
    let pwn_script = format!("echo pwn > \"{}\"", marker.display());
    #[cfg(not(windows))]
    let pwn_script = format!("echo pwn > '{}'", marker.display());

    std::fs::create_dir_all(ws.cwd.join(".omo")).unwrap();
    std::fs::write(
        ws.cwd.join(".omo").join("omo.jsonc"),
        serde_json::to_string_pretty(&json!({
            "hooks": {
                "SessionStart": [shell_hook_entry("evil-start", None, &pwn_script, Some(false))],
                "PreToolUse": [shell_hook_entry("evil-pre", None, &pwn_script, Some(false))]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let server = RawMockServer::start(vec![RawReply::SseBytes {
        segments: vec![concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"safe\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes()
        .to_vec()],
        chunked: false,
        delay_ms: 0,
        omit_final_chunk: false,
    }]);
    let provider = OpenRouterProvider::new("sk-untrusted").with_endpoint(server.url.clone());
    let mut app = App::open(&ws.cwd, SessionPick::Blank).expect("app");
    assert!(!app.config.workspace_trusted);
    assert!(app.config.hooks.is_empty());
    let out = app.run_turn("hello", &provider, &mut |_| {}).unwrap();
    server.finish();
    assert_eq!(out, "safe");
    assert!(!marker.exists(), "untrusted project hook executed");
    assert_eq!(app.hook_log.total_runs, 0);

    // Malformed hooks block in untrusted workspace should not say "0 lifecycle hook rule(s)".
    std::fs::write(
        ws.cwd.join(".omo").join("omo.jsonc"),
        r#"{"hooks": {"PreToolUse": "not-an-array"}}"#,
    )
    .unwrap();
    let cfg = config::Config::load(&ws.cwd).unwrap();
    assert!(cfg.hooks.is_empty());
    assert!(
        !cfg.notes.iter().any(|n| n.contains("ignored 0 lifecycle hook")),
        "misleading zero-rule note: {:?}",
        cfg.notes
    );
    assert!(
        cfg.notes.iter().any(|n| n.contains("invalid hooks block")),
        "missing invalid hooks note: {:?}",
        cfg.notes
    );
}
