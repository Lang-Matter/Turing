use omo_core::model::{self, ModelSpec};
use omo_core::session::{ChatMessage, ToolCall};
use omo_core::util;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Clone, Debug)]
pub struct ChatRequest {
    pub model: &'static ModelSpec,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<Value>,
    pub reasoning: String,
    pub max_tokens: u32,
}

impl ChatRequest {
    pub fn new(messages: Vec<ChatMessage>, tools: Vec<Value>, reasoning: &str) -> Self {
        Self {
            model: model::only_model(),
            messages,
            tools,
            reasoning: reasoning.to_string(),
            max_tokens: 8_192,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: String,
    pub usage: Usage,
    pub model: String,
    pub reasoning_text: String,
}

pub trait ChatProvider: Send + Sync {
    fn complete(&self, req: &ChatRequest) -> Result<ChatResponse, String>;
    fn complete_streaming(
        &self,
        req: &ChatRequest,
        _on_delta: &mut dyn FnMut(&str),
        _cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<ChatResponse, String> {
        self.complete(req)
    }
    fn name(&self) -> &str;
}

pub struct OpenRouterProvider {
    api_key: String,
    endpoint: String,
    referer: String,
    title: String,
    agent: ureq::Agent,
    provider: String,
}

impl OpenRouterProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::for_base("openrouter", "https://openrouter.ai/api/v1", api_key)
    }

    pub fn for_provider(provider_id: &str, api_key: impl Into<String>) -> Option<Self> {
        let info = omo_core::config::PROVIDERS.iter().find(|p| p.id == provider_id)?;
        Some(Self::for_base(info.id, info.base_url, api_key))
    }

    fn for_base(provider_id: &str, base_url: &str, api_key: impl Into<String>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build();
        Self {
            api_key: api_key.into(),
            endpoint: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            referer: "https://langmatter.ai".to_string(),
            title: "Oh My OpenCode (Rust)".to_string(),
            agent,
            provider: provider_id.to_string(),
        }
    }

    pub fn provider_id(&self) -> &str {
        &self.provider
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    fn redact_error(&self, msg: String) -> String {
        let scrubbed = if !self.api_key.trim().is_empty() {
            msg.replace(&self.api_key, "[REDACTED]")
        } else {
            msg
        };
        util::redact_secrets(&scrubbed)
    }

    fn request_body(&self, req: &ChatRequest) -> Value {
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| match m.role.as_str() {
                "assistant" if !m.tool_calls.is_empty() => {
                    let calls: Vec<Value> = m
                        .tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {"name": tc.name, "arguments": tc.arguments}
                            })
                        })
                        .collect();
                    let content = if m.content.is_empty() {
                        Value::Null
                    } else {
                        Value::String(m.content.clone())
                    };
                    json!({"role": "assistant", "content": content, "tool_calls": calls})
                }
                "tool" => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("role".to_string(), json!("tool"));
                    if let Some(id) = &m.tool_call_id {
                        obj.insert("tool_call_id".to_string(), json!(id));
                    }
                    if let Some(name) = &m.name {
                        obj.insert("name".to_string(), json!(name));
                    }
                    obj.insert("content".to_string(), json!(m.content));
                    Value::Object(obj)
                }
                role => json!({"role": role, "content": m.content}),
            })
            .collect();

        let mut body = json!({
            "model": req.model.api_model,
            "messages": messages,
            "max_tokens": req.max_tokens
        });
        if !req.tools.is_empty() {
            body["tools"] = Value::Array(req.tools.clone());
            body["tool_choice"] = json!("auto");
        }
        let effort = model::normalize_reasoning(&req.reasoning).unwrap_or("high");
        if effort != "off" {
            body["reasoning"] = json!({"effort": effort});
        }
        body
    }

    fn parse_response(value: &Value) -> Result<ChatResponse, String> {
        let choice = value
            .get("choices")
            .and_then(|c| c.get(0))
            .ok_or_else(|| {
                let err = value
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("provider returned no choices");
                format!("OpenRouter response error: {err}")
            })?;
        let message = choice.get("message").cloned().unwrap_or(Value::Null);
        let content = match message.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        };
        let reasoning_text = match message.get("reasoning").or_else(|| message.get("reasoning_content")) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|p| p.as_str().or_else(|| p.get("text").and_then(|t| t.as_str())))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        };
        let mut tool_calls = Vec::new();
        if let Some(calls) = message.get("tool_calls").and_then(|c| c.as_array()) {
            for (i, call) in calls.iter().enumerate() {
                let id = call
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{i}"));
                let func = call.get("function").cloned().unwrap_or(Value::Null);
                let name = func
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let arguments = match func.get("arguments") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => "{}".to_string(),
                };
                tool_calls.push(ToolCall {
                    id,
                    name,
                    arguments,
                });
            }
        }
        let usage = value.get("usage").cloned().unwrap_or(Value::Null);
        Ok(ChatResponse {
            content,
            tool_calls,
            finish_reason: choice
                .get("finish_reason")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            usage: Usage {
                prompt_tokens: usage.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
                completion_tokens: usage
                    .get("completion_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                total_tokens: usage.get("total_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
            },
            model: value
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            reasoning_text,
        })
    }
}

const MAX_STREAM_TOOL_CALLS: u64 = 128;

// The SSE response reader from ureq owns its socket and can block for the full
// 120s request timeout. Tunnel streaming connections through a loopback relay
// we own so cancellation can shut the sockets down and end the reader thread
// promptly. The relay is an authenticated, target-scoped HTTP proxy: every
// local connection must present the per-relay Basic token and may only tunnel
// to the provider endpoint the relay was created for.
struct StreamRelay {
    addr: std::net::SocketAddr,
    token: String,
    auth_creds: String,
    streams: std::sync::Arc<std::sync::Mutex<Vec<(std::net::TcpStream, std::net::TcpStream)>>>,
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
    conn_threads: std::sync::Arc<std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>>,
    accept_thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn relay_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(32);
    for i in 0..4u64 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(i);
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        hasher.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

fn relay_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn parse_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let authority = authority
        .rsplit_once('@')
        .map(|(_, a)| a)
        .unwrap_or(authority);
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok()?,
            None if after.is_empty() => default_port,
            None => return None,
        };
        if host.is_empty() {
            return None;
        }
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Some((host.to_string(), port.parse::<u16>().ok()?)),
        Some(_) => None,
        None if !authority.is_empty() => Some((authority.to_string(), default_port)),
        None => None,
    }
}

fn endpoint_host_port(endpoint: &str) -> std::io::Result<(String, u16)> {
    let (scheme, rest) = endpoint.split_once("://").ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "endpoint is missing a scheme")
    })?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let default_port = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
    parse_host_port(authority, default_port).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "endpoint has an invalid host")
    })
}

fn relay_auth_valid(header: &str, expected_creds: &str) -> bool {
    let Some((scheme, creds)) = header.trim().split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return false;
    }
    let a = creds.trim().as_bytes();
    let b = expected_creds.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn read_http_head(
    stream: &mut std::net::TcpStream,
    shutdown: &std::sync::atomic::AtomicBool,
) -> Option<(Vec<u8>, Vec<u8>)> {
    use std::io::Read;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(pos + 4);
            return Some((buf, rest));
        }
        if buf.len() > 64 * 1024 || std::time::Instant::now() >= deadline {
            return None;
        }
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => continue,
            Err(_) => return None,
        }
    }
}

fn write_relay_response(stream: &mut std::net::TcpStream, response: &str) {
    use std::io::Write;
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

impl StreamRelay {
    fn start(endpoint: &str) -> std::io::Result<std::sync::Arc<Self>> {
        let (allowed_host, allowed_port) = endpoint_host_port(endpoint)?;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let token = relay_token();
        let auth_creds = relay_base64(format!("omo:{token}").as_bytes());
        let streams = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let shutdown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let conn_threads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let accept_streams = streams.clone();
        let accept_shutdown = shutdown.clone();
        let accept_conns = conn_threads.clone();
        let accept_auth = auth_creds.clone();
        let accept_thread = std::thread::spawn(move || {
            while !accept_shutdown.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((client, _)) => {
                        let s = accept_streams.clone();
                        let sd = accept_shutdown.clone();
                        let creds = accept_auth.clone();
                        let host = allowed_host.clone();
                        let handle = std::thread::spawn(move || {
                            relay_connection(client, &host, allowed_port, &creds, s, sd);
                        });
                        if let Ok(mut guard) = accept_conns.lock() {
                            guard.push(handle);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(std::sync::Arc::new(Self {
            addr,
            token,
            auth_creds,
            streams,
            shutdown,
            conn_threads,
            accept_thread: std::sync::Mutex::new(Some(accept_thread)),
        }))
    }

    fn proxy_url(&self) -> String {
        format!("http://omo:{}@{}", self.token, self.addr)
    }

    fn auth_header_value(&self) -> String {
        format!("Basic {}", self.auth_creds)
    }

    fn shutdown(&self) {
        self.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(guard) = self.streams.lock() {
            for (client, upstream) in guard.iter() {
                let _ = client.shutdown(std::net::Shutdown::Both);
                let _ = upstream.shutdown(std::net::Shutdown::Both);
            }
        }
        if let Ok(mut guard) = self.accept_thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
        let handles = match self.conn_threads.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(_) => Vec::new(),
        };
        for handle in handles {
            let _ = handle.join();
        }
    }
}

impl Drop for StreamRelay {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn pump_stream(
    src: &mut std::net::TcpStream,
    dst: &mut std::net::TcpStream,
    shutdown: &std::sync::atomic::AtomicBool,
) {
    use std::io::{Read, Write};
    let mut buf = [0u8; 16 * 1024];
    loop {
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if dst.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(_) => break,
        }
    }
}

fn relay_connection(
    mut client: std::net::TcpStream,
    allowed_host: &str,
    allowed_port: u16,
    auth_creds: &str,
    streams: std::sync::Arc<std::sync::Mutex<Vec<(std::net::TcpStream, std::net::TcpStream)>>>,
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::io::Write;
    if shutdown.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    if client.set_nonblocking(false).is_err() {
        return;
    }
    let _ = client.set_write_timeout(Some(Duration::from_secs(2)));
    let Some((head_bytes, leftover)) = read_http_head(&mut client, &shutdown) else {
        return;
    };
    let head = String::from_utf8_lossy(&head_bytes).to_string();
    let Some(first_line) = head.split("\r\n").next() else {
        return;
    };
    let mut parts = first_line.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        write_relay_response(
            &mut client,
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let auth_header = head.split("\r\n").skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("proxy-authorization")
            .then(|| v.trim().to_string())
    });
    if !auth_header
        .as_deref()
        .map(|value| relay_auth_valid(value, auth_creds))
        .unwrap_or(false)
    {
        write_relay_response(
            &mut client,
            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"omo-relay\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let (upstream_host, upstream_port, forward_head) = if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_host_port(target, 443) else {
            write_relay_response(
                &mut client,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        };
        (host, port, None)
    } else {
        let Some((scheme, rest)) = target.split_once("://") else {
            write_relay_response(
                &mut client,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        };
        let default_port = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let Some((host, port)) = parse_host_port(authority, default_port) else {
            write_relay_response(
                &mut client,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        };
        let mut rebuilt = String::new();
        rebuilt.push_str(&format!("{method} {path} {version}\r\n"));
        for line in head.split("\r\n").skip(1) {
            if line.is_empty() {
                continue;
            }
            if let Some((k, _)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("proxy-authorization") {
                    continue;
                }
            }
            rebuilt.push_str(line);
            rebuilt.push_str("\r\n");
        }
        rebuilt.push_str("\r\n");
        (host, port, Some(rebuilt))
    };
    if !upstream_host.eq_ignore_ascii_case(allowed_host) || upstream_port != allowed_port {
        write_relay_response(
            &mut client,
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let addrs: Vec<std::net::SocketAddr> =
        match std::net::ToSocketAddrs::to_socket_addrs(&(upstream_host.as_str(), upstream_port)) {
            Ok(iter) => iter.collect(),
            Err(_) => {
                write_relay_response(
                    &mut client,
                    "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                return;
            }
        };
    let mut upstream = None;
    for addr in addrs {
        if let Ok(stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(15)) {
            upstream = Some(stream);
            break;
        }
    }
    let mut upstream = match upstream {
        Some(s) => s,
        None => {
            write_relay_response(
                &mut client,
                "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
    };
    if method.eq_ignore_ascii_case("CONNECT") {
        write_relay_response(&mut client, "HTTP/1.1 200 Connection Established\r\n\r\n");
    } else if let Some(head) = forward_head {
        if upstream.write_all(head.as_bytes()).is_err() {
            return;
        }
    }
    if !leftover.is_empty() && upstream.write_all(&leftover).is_err() {
        return;
    }
    let _ = client.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = upstream.set_read_timeout(Some(Duration::from_millis(100)));
    let (client_ctl, upstream_ctl, client_reader, upstream_writer) = match (
        client.try_clone(),
        upstream.try_clone(),
        client.try_clone(),
        upstream.try_clone(),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d)) => (a, b, c, d),
        _ => return,
    };
    {
        let mut guard = match streams.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if shutdown.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = client_ctl.shutdown(std::net::Shutdown::Both);
            let _ = upstream_ctl.shutdown(std::net::Shutdown::Both);
            return;
        }
        guard.push((client_ctl, upstream_ctl));
    }
    let up_shutdown = shutdown.clone();
    let up = std::thread::spawn(move || {
        let mut c = client_reader;
        let mut u = upstream_writer;
        pump_stream(&mut c, &mut u, &up_shutdown);
        let _ = u.shutdown(std::net::Shutdown::Write);
    });
    let down_shutdown = shutdown.clone();
    let down = std::thread::spawn(move || {
        let mut u = upstream;
        let mut c = client;
        pump_stream(&mut u, &mut c, &down_shutdown);
        let _ = c.shutdown(std::net::Shutdown::Write);
    });
    let _ = up.join();
    let _ = down.join();
}

struct SseState {
    content: String,
    reasoning: String,
    finish_reason: String,
    saw_done: bool,
    model: String,
    usage: Usage,
    partial: Vec<(String, String, String)>,
}

impl SseState {
    fn new() -> Self {
        Self {
            content: String::new(),
            reasoning: String::new(),
            finish_reason: String::new(),
            saw_done: false,
            model: String::new(),
            usage: Usage::default(),
            partial: Vec::new(),
        }
    }

    fn handle_data(&mut self, data: &str, on_delta: &mut dyn FnMut(&str)) -> Result<(), String> {
        if data == "[DONE]" {
            self.saw_done = true;
            return Ok(());
        }
        let value: Value = serde_json::from_str(data).map_err(|e| format!("stream parse error: {e}"))?;
        if let Some(err) = value.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
            return Err(format!("OpenRouter stream error: {err}"));
        }
        if let Some(m) = value.get("model").and_then(|v| v.as_str()) {
            self.model = m.to_string();
        }
        if let Some(u) = value.get("usage").filter(|v| v.is_object()) {
            if let Some(v) = u.get("prompt_tokens").and_then(|v| v.as_u64()) {
                self.usage.prompt_tokens = v;
            }
            if let Some(v) = u.get("completion_tokens").and_then(|v| v.as_u64()) {
                self.usage.completion_tokens = v;
            }
            if let Some(v) = u.get("total_tokens").and_then(|v| v.as_u64()) {
                self.usage.total_tokens = v;
            }
        }
        if let Some(choice) = value.get("choices").and_then(|c| c.get(0)) {
            if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                if !fr.is_empty() {
                    self.finish_reason = fr.to_string();
                }
            }
            if let Some(delta) = choice.get("delta") {
                if let Some(text) = delta.get("content").and_then(|v| v.as_str()) {
                    if !text.is_empty() {
                        self.content.push_str(text);
                        on_delta(text);
                    }
                }
                if let Some(text) = delta
                    .get("reasoning")
                    .or_else(|| delta.get("reasoning_content"))
                    .and_then(|v| v.as_str())
                {
                    self.reasoning.push_str(text);
                }
                if let Some(calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                    for call in calls {
                        let idx = match call.get("index") {
                            Some(v) => match v.as_u64() {
                                Some(i) if i < MAX_STREAM_TOOL_CALLS => i as usize,
                                Some(i) => {
                                    return Err(format!(
                                        "stream protocol error: tool call index {i} out of range (limit {MAX_STREAM_TOOL_CALLS})"
                                    ));
                                }
                                None => {
                                    return Err(
                                        "stream protocol error: tool call delta has invalid index".to_string(),
                                    );
                                }
                            },
                            None => {
                                return Err(
                                    "stream protocol error: tool call delta missing index".to_string(),
                                );
                            }
                        };
                        while self.partial.len() <= idx {
                            self.partial.push((String::new(), String::new(), String::new()));
                        }
                        let entry = &mut self.partial[idx];
                        if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                            if !id.is_empty() {
                                entry.0 = id.to_string();
                            }
                        }
                        if let Some(func) = call.get("function") {
                            if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                                if !name.is_empty() {
                                    entry.1 = name.to_string();
                                }
                            }
                            if let Some(args) = func.get("arguments") {
                                match args {
                                    Value::String(s) => entry.2.push_str(s),
                                    Value::Null => {}
                                    other => entry.2.push_str(&other.to_string()),
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

impl ChatProvider for OpenRouterProvider {
    fn complete(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        if self.api_key.trim().is_empty() {
            return Err(format!(
                "{} auth failed: API key is empty",
                self.provider
            ));
        }
        let t0 = std::time::Instant::now();
        let body = self.request_body(req);
        let response = self
            .agent
            .post(&self.endpoint)
            .set("Authorization", &format!("Bearer {}", self.api_key))
            .set("Content-Type", "application/json")
            .set("HTTP-Referer", &self.referer)
            .set("X-Title", &self.title)
            .send_json(body);
        let result = match response {
            Ok(resp) if resp.status() >= 300 => {
                let code = resp.status();
                let retry_after = resp.header("Retry-After").map(str::to_string);
                let text = resp.into_string().unwrap_or_default();
                Err(self.redact_error(classify_http_error_with_retry(code, &text, retry_after.as_deref())))
            }
            Ok(resp) => {
                let value: Value = resp
                    .into_json()
                    .map_err(|e| self.redact_error(format!("decode OpenRouter response: {e}")))?;
                Self::parse_response(&value).map_err(|e| self.redact_error(e))
            }
            Err(ureq::Error::Status(code, resp)) => {
                let retry_after = resp.header("Retry-After").map(str::to_string);
                let text = resp.into_string().unwrap_or_default();
                Err(self.redact_error(classify_http_error_with_retry(code, &text, retry_after.as_deref())))
            }
            Err(other) => Err(self.redact_error(format!("OpenRouter transport error: {other}"))),
        };
        let ms = t0.elapsed().as_millis() as u64;
        omo_core::logging::timed("provider", &format!("{} complete", self.provider), ms);
        if let Err(e) = &result {
            omo_core::logging::warn("provider", format!("{} complete failed after {ms}ms: {}", self.provider, util::truncate_chars(e, 240)));
        }
        result
    }

    fn complete_streaming(
        &self,
        req: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<ChatResponse, String> {
        use std::io::BufRead;
        if self.api_key.trim().is_empty() {
            return Err(format!(
                "{} auth failed: API key is empty",
                self.provider
            ));
        }
        let t0 = std::time::Instant::now();
        let result = (|| -> Result<ChatResponse, String> {
        let mut body = self.request_body(req);
        if let Some(obj) = body.as_object_mut() {
            obj.insert("stream".to_string(), json!(true));
            obj.insert("stream_options".to_string(), json!({"include_usage": true}));
        }
        let relay = StreamRelay::start(&self.endpoint)
            .map_err(|e| self.redact_error(format!("OpenRouter transport error: {e}")))?;
        let proxy = ureq::Proxy::new(relay.proxy_url())
            .map_err(|e| self.redact_error(format!("OpenRouter transport error: {e}")))?;
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .proxy(proxy)
            .build();
        if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
            relay.shutdown();
            return Err("Stopped by user.".to_string());
        }
        let endpoint = self.endpoint.clone();
        let api_key = self.api_key.clone();
        let referer = self.referer.clone();
        let title = self.title.clone();
        let plain_proxy_auth = self
            .endpoint
            .to_ascii_lowercase()
            .starts_with("http://")
            .then(|| relay.auth_header_value());
        let (request_tx, request_rx) = std::sync::mpsc::channel();
        let request_handle = std::thread::spawn(move || {
            let mut request = agent
                .post(&endpoint)
                .set("Authorization", &format!("Bearer {api_key}"))
                .set("Content-Type", "application/json")
                .set("HTTP-Referer", &referer)
                .set("X-Title", &title);
            if let Some(auth) = plain_proxy_auth.as_deref() {
                request = request.set("Proxy-Authorization", auth);
            }
            let response = request.send_json(body);
            let _ = request_tx.send(response);
        });
        let response = loop {
            if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
                relay.shutdown();
                let _ = request_handle.join();
                return Err("Stopped by user.".to_string());
            }
            match request_rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(response) => {
                    let _ = request_handle.join();
                    break response;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    relay.shutdown();
                    let _ = request_handle.join();
                    return Err(self.redact_error(
                        "OpenRouter transport error: request thread ended without a response"
                            .to_string(),
                    ));
                }
            }
        };
        let resp = match response {
            Ok(r) if r.status() >= 300 => {
                let code = r.status();
                let retry_after = r.header("Retry-After").map(str::to_string);
                let text = r.into_string().unwrap_or_default();
                relay.shutdown();
                return Err(self.redact_error(classify_http_error_with_retry(code, &text, retry_after.as_deref())));
            }
            Ok(r) => r,
            Err(ureq::Error::Status(code, resp)) => {
                let retry_after = resp.header("Retry-After").map(str::to_string);
                let text = resp.into_string().unwrap_or_default();
                relay.shutdown();
                return Err(self.redact_error(classify_http_error_with_retry(code, &text, retry_after.as_deref())));
            }
            Err(other) => {
                relay.shutdown();
                return Err(self.redact_error(format!("OpenRouter transport error: {other}")));
            }
        };
        let (line_tx, line_rx) = std::sync::mpsc::channel::<Result<String, String>>();
        let reader = resp.into_reader();
        let reader_handle = std::thread::spawn(move || {
            use std::io::BufRead;
            const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;
            let mut buf_reader = std::io::BufReader::new(reader);
            loop {
                let mut line: Vec<u8> = Vec::new();
                loop {
                    let available = match buf_reader.fill_buf() {
                        Ok(b) => b,
                        Err(e) => {
                            let _ = line_tx.send(Err(format!("stream read error: {e}")));
                            return;
                        }
                    };
                    if available.is_empty() {
                        if line.is_empty() {
                            return;
                        }
                        break;
                    }
                    let newline = available.iter().position(|&b| b == b'\n');
                    let take = newline.map(|p| p + 1).unwrap_or(available.len());
                    if line.len() + take > MAX_SSE_LINE_BYTES {
                        let _ = line_tx.send(Err(format!(
                            "stream read error: SSE line exceeds line length limit of {MAX_SSE_LINE_BYTES} bytes"
                        )));
                        return;
                    }
                    line.extend_from_slice(&available[..take]);
                    buf_reader.consume(take);
                    if newline.is_some() {
                        break;
                    }
                }
                if line.ends_with(b"\n") {
                    line.pop();
                    if line.ends_with(b"\r") {
                        line.pop();
                    }
                }
                match String::from_utf8(line) {
                    Ok(text) => {
                        if line_tx.send(Ok(text)).is_err() {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = line_tx.send(Err("stream read error: invalid UTF-8 in SSE line".to_string()));
                        return;
                    }
                }
            }
        });
        let result = (|| -> Result<ChatResponse, String> {
            let mut state = SseState::new();
            let mut pending = String::new();
            loop {
                if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
                    return Err("Stopped by user.".to_string());
                }
                let line = match line_rx.recv_timeout(std::time::Duration::from_millis(100)) {
                    Ok(Ok(l)) => l,
                    Ok(Err(e)) => return Err(e),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        if !pending.trim().is_empty() {
                            let data = std::mem::take(&mut pending);
                            state.handle_data(data.trim(), on_delta)?;
                        }
                        break;
                    }
                };
                let line = line.trim();
                if line.is_empty() {
                    if !pending.trim().is_empty() {
                        let data = std::mem::take(&mut pending);
                        state.handle_data(data.trim(), on_delta)?;
                        if state.saw_done {
                            break;
                        }
                    }
                    continue;
                }
                if line.starts_with(':') {
                    continue;
                }
                if let Some(d) = line.strip_prefix("data:") {
                    let d = d.strip_prefix(' ').unwrap_or(d);
                    if d.trim() == "[DONE]" {
                        if !pending.trim().is_empty() {
                            let data = std::mem::take(&mut pending);
                            state.handle_data(data.trim(), on_delta)?;
                        }
                        state.saw_done = true;
                        break;
                    }
                    if !pending.is_empty() {
                        pending.push('\n');
                    }
                    pending.push_str(d);
                }
            }
            if !state.saw_done && state.finish_reason.is_empty() {
                return Err(format!(
                    "stream truncated: EOF before [DONE] or finish_reason ({} partial tool call(s), {} content byte(s))",
                    state.partial.iter().filter(|(_, name, _)| !name.is_empty()).count(),
                    state.content.len()
                ));
            }
            if state.finish_reason == "tool_calls" && !state.saw_done {
                for (_, name, arguments) in &state.partial {
                    if name.is_empty() || arguments.is_empty() {
                        continue;
                    }
                    if serde_json::from_str::<Value>(arguments).is_err() {
                        return Err(format!(
                            "stream truncated: tool call '{name}' has incomplete or invalid JSON arguments"
                        ));
                    }
                }
            }
            let tool_calls: Vec<ToolCall> = state
                .partial
                .into_iter()
                .enumerate()
                .filter(|(_, (_, name, _))| !name.is_empty())
                .map(|(i, (id, name, arguments))| ToolCall {
                    id: if id.is_empty() { format!("call_{i}") } else { id },
                    name,
                    arguments: if arguments.is_empty() { "{}".to_string() } else { arguments },
                })
                .collect();
            let finish = if state.finish_reason.is_empty() {
                if tool_calls.is_empty() { "stop".to_string() } else { "tool_calls".to_string() }
            } else {
                state.finish_reason
            };
            Ok(ChatResponse {
                content: state.content,
                tool_calls,
                finish_reason: finish,
                usage: state.usage,
                model: if state.model.is_empty() { model::only_model().id.to_string() } else { state.model },
                reasoning_text: state.reasoning,
            })
        })();
        drop(line_rx);
        relay.shutdown();
        let _ = reader_handle.join();
        result.map_err(|e| self.redact_error(e))
        })();
        let ms = t0.elapsed().as_millis() as u64;
        omo_core::logging::timed("provider", &format!("{} stream", self.provider), ms);
        if let Err(e) = &result {
            omo_core::logging::warn(
                "provider",
                format!(
                    "{} stream failed after {ms}ms: {}",
                    self.provider,
                    util::truncate_chars(e, 240)
                ),
            );
        }
        result
    }

    fn name(&self) -> &str {
        &self.provider
    }
}

/// Hermetic scripted provider used by tests and `--selftest`.
pub struct ScriptedProvider {
    name: String,
    responses: std::sync::Mutex<std::collections::VecDeque<Result<ChatResponse, String>>>,
    pub requests: std::sync::Mutex<Vec<ChatRequest>>,
}

impl ScriptedProvider {
    pub fn new(name: &str, responses: Vec<Result<ChatResponse, String>>) -> Self {
        Self {
            name: name.to_string(),
            responses: std::sync::Mutex::new(responses.into()),
            requests: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn text(name: &str, content: &str) -> Self {
        Self::new(
            name,
            vec![Ok(ChatResponse {
                content: content.to_string(),
                finish_reason: "stop".to_string(),
                ..Default::default()
            })],
        )
    }
}

impl ChatProvider for ScriptedProvider {
    fn complete(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        self.requests.lock().unwrap().push(req.clone());
        match self.responses.lock().unwrap().pop_front() {
            Some(r) => r,
            None => Err("ScriptedProvider exhausted".to_string()),
        }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

fn strip_url_query_params(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'?' {
            if let Some(rest) = input[i + 1..].strip_prefix("[REDACTED]") {
                let next = rest.as_bytes().first().copied();
                let at_boundary = next.is_none()
                    || next.is_some_and(|b| {
                        b.is_ascii_whitespace()
                            || matches!(
                                b,
                                b'"' | b'\'' | b'\\' | b',' | b';' | b')' | b']' | b'}' | b'<' | b'>'
                            )
                    });
                if at_boundary {
                    let m_end = i + 1 + "[REDACTED]".len();
                    out.push_str(&input[i..m_end]);
                    i = m_end;
                    continue;
                }
            }
            let mut end = i + 1;
            if input[end..].starts_with("[REDACTED]") {
                end += "[REDACTED]".len();
            }
            let mut has_eq = false;
            let mut paren_depth = 0usize;
            while end < bytes.len()
                && !bytes[end].is_ascii_whitespace()
                && !matches!(bytes[end], b'"' | b'\'' | b'\\' | b']' | b'}' | b'<' | b'>')
            {
                if bytes[end] == b'(' {
                    paren_depth += 1;
                } else if bytes[end] == b')' {
                    if paren_depth == 0 {
                        break;
                    }
                    paren_depth -= 1;
                }
                if matches!(bytes[end], b',' | b';')
                    && (end + 1 == bytes.len() || bytes[end + 1].is_ascii_whitespace())
                {
                    break;
                }
                if bytes[end] == b'=' {
                    has_eq = true;
                }
                end += 1;
            }
            if end > i + 1 {
                let mut token_start = i;
                while token_start > 0
                    && !bytes[token_start - 1].is_ascii_whitespace()
                    && !matches!(
                        bytes[token_start - 1],
                        b'"' | b'\'' | b'\\' | b'(' | b'[' | b'{' | b'<'
                    )
                {
                    token_start -= 1;
                }
                let prefix = &input[token_start..i];
                let looks_like_url_or_path = prefix.contains("://") || prefix.contains('/');
                if has_eq || looks_like_url_or_path {
                    out.push_str("?[REDACTED]");
                    i = end;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn classify_http_error(code: u16, text: &str) -> String {
    classify_http_error_with_retry(code, text, None)
}

fn classify_http_error_with_retry(code: u16, text: &str, retry_after: Option<&str>) -> String {
    let detail = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| util::truncate_chars(text.trim(), 600));
    let prefix = match code {
        300..=399 => "OpenRouter redirect refused",
        401 => "OpenRouter auth failed (check the API key)",
        402 => "OpenRouter credits exhausted",
        429 => "OpenRouter rate limited — retry shortly",
        500..=599 => "OpenRouter provider unavailable",
        _ => "OpenRouter error",
    };
    let sanitized = if (300..=399).contains(&code) {
        strip_url_query_params(&detail)
    } else {
        detail
    };
    let base = format!("{prefix} [HTTP {code}]: {}", util::redact_secrets(&sanitized));
    if code == 429 {
        if let Some(ra) = retry_after.map(str::trim).filter(|s| !s.is_empty()) {
            return format!("{base} [Retry-After: {}]", util::truncate_chars(ra, 120));
        }
    }
    base
}

pub fn repair_tool_arguments(raw: &str) -> Result<Value, String> {
    let parse_err = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => return Ok(Value::Object(map)),
        Ok(_) => return Err("tool arguments parse error: expected a JSON object".to_string()),
        Err(e) => e,
    };
    if let (Some(start), Some(end)) = (raw.find('{'), raw.rfind('}')) {
        if start < end {
            match serde_json::from_str::<Value>(&raw[start..=end]) {
                Ok(Value::Object(map)) => return Ok(Value::Object(map)),
                Ok(_) => return Err("tool arguments parse error: expected a JSON object".to_string()),
                Err(_) => {}
            }
        }
    }
    let trimmed = raw.trim().trim_matches('`').trim_start_matches("json").trim();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return Ok(Value::Object(map));
    }
    Err(format!("tool arguments parse error: {parse_err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_openrouter_body_with_single_model() {
        let provider = OpenRouterProvider::new("sk-test");
        let req = ChatRequest::new(
            vec![ChatMessage::user("hi")],
            vec![json!({"type": "function", "function": {"name": "read"}})],
            "high",
        );
        let body = provider.request_body(&req);
        assert_eq!(body["model"], "deepseek/deepseek-v4.1-flash-1214:tee");
        assert_eq!(body["reasoning"]["effort"], "high");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["tool_choice"], "auto");
    }

    #[test]
    fn parses_text_and_tool_calls() {
        let value = json!({
            "model": "deepseek/deepseek-v4.1-flash-1214:tee",
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "reasoning": "thinking...",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "read", "arguments": "{\"path\":\"README.md\"}"}
                    }]
                }
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        });
        let parsed = OpenRouterProvider::parse_response(&value).unwrap();
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].name, "read");
        assert_eq!(parsed.reasoning_text, "thinking...");
        assert_eq!(parsed.usage.total_tokens, 15);
        let err = OpenRouterProvider::parse_response(&json!({"error": {"message": "bad key"}})).unwrap_err();
        assert!(err.contains("bad key"));
    }

    #[test]
    fn repairs_malformed_tool_arguments() {
        assert_eq!(repair_tool_arguments("{\"path\":\"a\"}").unwrap()["path"], "a");
        assert_eq!(repair_tool_arguments("prefix {\"path\":\"b\"} suffix").unwrap()["path"], "b");
        let err = repair_tool_arguments("not json").unwrap_err();
        assert!(err.contains("parse error"), "{err}");
        assert!(repair_tool_arguments("[1,2]").is_err());
    }

    #[test]
    fn parses_reasoning_content_and_omits_null_tool_fields() {
        let value = json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "ok", "reasoning_content": "deep-think"}
            }]
        });
        let parsed = OpenRouterProvider::parse_response(&value).unwrap();
        assert_eq!(parsed.reasoning_text, "deep-think");

        let provider = OpenRouterProvider::new("sk-test");
        let mut tool_msg = ChatMessage::tool("call_1", "bash", "out");
        tool_msg.name = None;
        tool_msg.tool_call_id = None;
        let req = ChatRequest::new(vec![tool_msg], vec![], "high");
        let body = provider.request_body(&req);
        let msg = &body["messages"][0];
        assert_eq!(msg["role"], "tool");
        assert!(msg.get("name").is_none(), "null name serialized: {msg}");
        assert!(msg.get("tool_call_id").is_none(), "null tool_call_id serialized: {msg}");

        let full = ChatMessage::tool("call_2", "read", "out");
        let req = ChatRequest::new(vec![full], vec![], "high");
        let body = provider.request_body(&req);
        assert_eq!(body["messages"][0]["name"], "read");
        assert_eq!(body["messages"][0]["tool_call_id"], "call_2");
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use std::io::{Read, Write};

    fn read_http_request(sock: &mut std::net::TcpStream) {
        let mut data: Vec<u8> = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            let n = match sock.read(&mut tmp) {
                Ok(n) if n > 0 => n,
                _ => return,
            };
            data.extend_from_slice(&tmp[..n]);
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
                let cl = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                    .unwrap_or(0);
                if data.len() >= pos + 4 + cl {
                    return;
                }
            }
        }
    }

    fn spawn_sse_server(body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            read_http_request(&mut sock);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes());
            let _ = sock.flush();
            std::thread::sleep(std::time::Duration::from_millis(80));
        });
        format!("http://{addr}/v1/chat/completions")
    }

    #[test]
    fn streams_content_deltas_and_usage() {
        let body = "data: {\"model\":\"deepseek/deepseek-v4.1-flash-1214:tee\",\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\ndata: [DONE]\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let mut deltas = String::new();
        let resp = provider.complete_streaming(&req, &mut |d| deltas.push_str(d), None).unwrap();
        assert_eq!(deltas, "Hello");
        assert_eq!(resp.content, "Hello");
        assert_eq!(resp.finish_reason, "stop");
        assert_eq!(resp.usage.total_tokens, 5);
    }

    #[test]
    fn assembles_streamed_tool_call_fragments() {
        let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"bash\",\"arguments\":\"{\\\"command\\\":\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\" \\\"ls\\\"}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let resp = provider.complete_streaming(&req, &mut |_| {}, None).unwrap();
        assert_eq!(resp.finish_reason, "tool_calls");
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_1");
        assert_eq!(resp.tool_calls[0].name, "bash");
        assert_eq!(resp.tool_calls[0].arguments, "{\"command\": \"ls\"}");
    }

    #[test]
    fn cancel_interrupts_stalled_stream_quickly() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel::<bool>();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            read_http_request(&mut sock);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            if sock.write_all(head.as_bytes()).is_err() {
                let _ = closed_tx.send(false);
                return;
            }
            let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n";
            let frame = format!("{:x}\r\n{}\r\n", chunk.len(), chunk);
            if sock.write_all(frame.as_bytes()).is_err() || sock.flush().is_err() {
                let _ = closed_tx.send(false);
                return;
            }
            let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut buf = [0u8; 64];
            let closed = match sock.read(&mut buf) {
                Ok(0) => true,
                Ok(_) => false,
                Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
            };
            let _ = closed_tx.send(closed);
        });
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(format!("http://{addr}/v1/chat/completions"));
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            c2.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let start = std::time::Instant::now();
        let mut got = String::new();
        let res = provider.complete_streaming(&req, &mut |d| got.push_str(d), Some(cancel.as_ref()));
        let elapsed = start.elapsed();
        assert!(matches!(&res, Err(e) if e == "Stopped by user."), "expected stop, got {:?}", res.as_ref().err());
        assert_eq!(got, "Hi");
        assert!(elapsed.as_millis() < 800, "cancel took {:?}", elapsed);
        assert_eq!(
            closed_rx.recv_timeout(std::time::Duration::from_millis(500)),
            Ok(true),
            "reader socket stayed open after cancel"
        );
    }

    #[test]
    fn relay_rejects_unauthenticated_and_out_of_scope_callers() {
        let relay = StreamRelay::start("https://example.com:443").unwrap();
        let send = |request: String| -> String {
            let mut sock = std::net::TcpStream::connect(relay.addr).unwrap();
            sock.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
            sock.write_all(request.as_bytes()).unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 512];
            loop {
                match sock.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            String::from_utf8_lossy(&buf).to_string()
        };
        let unauth = send(
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n".to_string(),
        );
        assert!(unauth.starts_with("HTTP/1.1 407"), "{unauth}");
        let wrong = send(
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\nProxy-Authorization: Basic d3Jvbmc=\r\n\r\n"
                .to_string(),
        );
        assert!(wrong.starts_with("HTTP/1.1 407"), "{wrong}");
        let out_of_scope = send(format!(
            "CONNECT 127.0.0.1:9 HTTP/1.1\r\nHost: 127.0.0.1:9\r\nProxy-Authorization: {}\r\n\r\n",
            relay.auth_header_value()
        ));
        assert!(out_of_scope.starts_with("HTTP/1.1 403"), "{out_of_scope}");
        relay.shutdown();
    }

    #[test]
    fn rejects_oversized_tool_call_index() {
        let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":100000,\"id\":\"call_1\",\"function\":{\"name\":\"bash\",\"arguments\":\"{}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let err = provider.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
        assert!(err.contains("stream protocol error"), "unexpected error: {err}");
        assert!(err.contains("index"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_tool_call_delta_missing_index() {
        let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_1\",\"function\":{\"name\":\"bash\",\"arguments\":\"{}\"}}]}}]}\n\ndata: [DONE]\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let err = provider.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
        assert!(err.contains("stream protocol error"), "unexpected error: {err}");
        assert!(err.contains("missing index"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_truncated_eof_with_partial_tool_call() {
        let body = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"bash\",\"arguments\":\"{\\\"command\\\":\"}}]}}]}\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let err = provider.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
        assert!(err.contains("stream truncated"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_truncated_eof_with_partial_content() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let err = provider.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
        assert!(err.contains("stream truncated"), "unexpected error: {err}");
    }

    #[test]
    fn stream_errors_are_timed_and_logged() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n";
        let url = spawn_sse_server(body);
        let mut provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let tag = format!("streamerr-{}-{}", std::process::id(), omo_core::util::now_millis());
        provider.provider = tag.clone();
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let err = provider.complete_streaming(&req, &mut |_| {}, None).unwrap_err();
        assert!(err.contains("stream truncated"), "unexpected error: {err}");
        let label = format!("{tag} stream:");
        let timings = omo_core::logging::recent_timings(300);
        assert!(
            timings.iter().any(|t| t.starts_with(&label)),
            "failed stream must still record timing {label}: {timings:?}"
        );
    }

    #[test]
    fn accepts_finish_reason_without_done_marker() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let resp = provider.complete_streaming(&req, &mut |_| {}, None).unwrap();
        assert_eq!(resp.content, "Hello");
        assert_eq!(resp.finish_reason, "stop");
        assert_eq!(resp.usage.total_tokens, 2);
    }

    #[test]
    fn classifies_http_errors() {
        assert!(classify_http_error(401, "{\"error\":{\"message\":\"bad key\"}}").contains("auth failed"));
        assert!(classify_http_error(429, "slow down").contains("rate limited"));
        assert!(classify_http_error(402, "no credits").contains("credits exhausted"));
        assert!(classify_http_error(503, "{\"error\":{\"message\":\"upstream\"}}").contains("upstream"));
    }

    #[test]
    fn redirect_errors_strip_query_parameters() {
        for code in [301u16, 302, 307, 308] {
            let json_body = r#"{"error":{"message":"redirected to https://evil.example/cb?key=rawkey123&sig=deadbeef"}}"#;
            let err = classify_http_error(code, json_body);
            assert!(err.contains(&format!("[HTTP {code}]")), "{err}");
            assert!(!err.contains("rawkey123"), "key leaked in {err}");
            assert!(!err.contains("deadbeef"), "sig leaked in {err}");
            assert!(!err.contains("key="), "query param name leaked in {err}");
            assert!(!err.contains("sig="), "query param name leaked in {err}");

            let html_body = r#"<a href="https://evil.example/cb?key=rawkey123&sig=deadbeef#frag=tok99">Moved</a>"#;
            let html_err = classify_http_error(code, html_body);
            assert!(!html_err.contains("rawkey123"), "{html_err}");
            assert!(!html_err.contains("deadbeef"), "{html_err}");
            assert!(!html_err.contains("tok99"), "{html_err}");

            let comma_body = r#"redirected to https://evil.example/cb?key=raw,key123&sig=deadbeef, next"#;
            let comma_err = classify_http_error(code, comma_body);
            assert!(!comma_err.contains("key123"), "{comma_err}");
            assert!(!comma_err.contains("deadbeef"), "{comma_err}");

            let prose_body = "Moved? See docs for details.";
            let prose_err = classify_http_error(code, prose_body);
            assert!(prose_err.contains("Moved? See docs for details."), "{prose_err}");

            let paren_body = "redirected to https://evil.example/cb?note=(x)&key=rawkey123";
            let paren_err = classify_http_error(code, paren_body);
            assert!(!paren_err.contains("rawkey123"), "{paren_err}");
            assert!(paren_err.contains("?[REDACTED]"), "{paren_err}");

            let wrapped_body = "(see https://evil.example/cb?key=rawkey123)";
            let wrapped_err = classify_http_error(code, wrapped_body);
            assert!(!wrapped_err.contains("rawkey123"), "{wrapped_err}");
            assert!(wrapped_err.ends_with("?[REDACTED])"), "{wrapped_err}");

            let already = "redirected to https://evil.example/cb?[REDACTED]";
            assert_eq!(strip_url_query_params(already), already);
            let marker_tail = "redirected to https://evil.example/cb?[REDACTED]&key=rawkey123";
            let marker_tail_out = strip_url_query_params(marker_tail);
            assert!(!marker_tail_out.contains("rawkey123"), "{marker_tail_out}");
            assert_eq!(marker_tail_out, already);
        }
    }

    #[test]
    fn parses_multiline_sse_data_and_reasoning_content() {
        let body = "data: {\"choices\":[{\"delta\":\ndata: {\"content\":\"Hello\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let resp = provider.complete_streaming(&req, &mut |_| {}, None).unwrap();
        assert_eq!(resp.content, "Hello");
        assert_eq!(resp.reasoning_text, "thinking");
        assert_eq!(resp.finish_reason, "stop");
    }

    #[test]
    fn cancel_interrupts_ttft_before_response_headers() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel::<bool>();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            read_http_request(&mut sock);
            let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buf = [0u8; 64];
            let closed = match sock.read(&mut buf) {
                Ok(0) => true,
                Ok(_) => false,
                Err(e) => !matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ),
            };
            let _ = closed_tx.send(closed);
        });
        let provider = OpenRouterProvider::new("sk-test")
            .with_endpoint(format!("http://{addr}/v1/chat/completions"));
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            c2.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let start = std::time::Instant::now();
        let res = provider.complete_streaming(&req, &mut |_| {}, Some(cancel.as_ref()));
        let elapsed = start.elapsed();
        assert!(
            matches!(&res, Err(e) if e == "Stopped by user."),
            "expected cancellation before response headers, got {:?}",
            res.as_ref().err()
        );
        assert!(elapsed.as_millis() < 1500, "TTFT cancel took {elapsed:?}");
        assert_eq!(
            closed_rx.recv_timeout(std::time::Duration::from_millis(1000)),
            Ok(true),
            "upstream socket stayed open after TTFT cancel"
        );
    }

    #[test]
    fn provider_does_not_follow_redirects() {
        let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target_addr = target.local_addr().unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits2 = hits.clone();
        std::thread::spawn(move || {
            let (mut sock, _) = target.accept().unwrap();
            hits2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            read_http_request(&mut sock);
            let body = "{\"choices\":[{\"message\":{\"content\":\"redirected\"},\"finish_reason\":\"stop\"}]}";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes());
        });
        let redirector = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let redir_addr = redirector.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut sock, _) = redirector.accept().unwrap();
            read_http_request(&mut sock);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                target_addr
            );
            let _ = sock.write_all(resp.as_bytes());
        });
        let provider = OpenRouterProvider::new("sk-test")
            .with_endpoint(format!("http://{redir_addr}/v1/chat/completions"));
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let res = provider.complete_streaming(&req, &mut |_| {}, None);
        assert!(res.is_err(), "provider followed a redirect: {res:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "redirect target was contacted"
        );
    }

    #[test]
    fn streaming_tool_calls_preserve_non_string_json_arguments_and_ignore_null() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_obj\",\"function\":{\"name\":\"read\",\"arguments\":null}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":{\"path\":\"src/main.rs\",\"limit\":10}}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_str\",\"function\":{\"name\":\"ls\",\"arguments\":\"{\\\"path\\\":\\\".\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let url = spawn_sse_server(body);
        let provider = OpenRouterProvider::new("sk-test").with_endpoint(url);
        let req = ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high");
        let resp = provider.complete_streaming(&req, &mut |_| {}, None).unwrap();
        assert_eq!(resp.tool_calls.len(), 2);
        assert_eq!(resp.tool_calls[0].id, "call_obj");
        assert_eq!(resp.tool_calls[0].name, "read");
        let parsed: Value = serde_json::from_str(&resp.tool_calls[0].arguments)
            .expect("object tool_call arguments should serialize as valid JSON");
        assert_eq!(parsed["path"], "src/main.rs");
        assert_eq!(parsed["limit"], 10);
        assert_eq!(resp.tool_calls[1].id, "call_str");
        assert_eq!(resp.tool_calls[1].name, "ls");
        assert_eq!(resp.tool_calls[1].arguments, "{\"path\":\".\"}");
    }
}
