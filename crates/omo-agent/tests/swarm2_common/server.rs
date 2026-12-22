use super::http::{
    status_text, CapturedRequest, MockReply, HOLD_OPEN_TIMEOUT, OBSERVE_CLOSE_TIMEOUT,
};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct ServerOutcome {
    pub requests: Vec<CapturedRequest>,
    pub closed: Vec<bool>,
}

pub struct MockServer {
    pub url: String,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    closed: Arc<Mutex<Vec<bool>>>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    pub fn start(replies: Vec<MockReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let addr = listener.local_addr().expect("local_addr");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = Arc::clone(&captured);
        let closed_bg = Arc::clone(&closed);
        let mut queue = VecDeque::from(replies);
        let handle = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            while let Some(reply) = queue.pop_front() {
                let (sock, _) = listener.accept().expect("accept mock client");
                let _ = sock.set_nodelay(true);
                let captured = Arc::clone(&captured_bg);
                let closed = Arc::clone(&closed_bg);
                handlers.push(std::thread::spawn(move || {
                    serve_connection(sock, reply, captured, closed);
                }));
            }
            for handler in handlers {
                handler.join().expect("mock connection handler panicked");
            }
        });
        Self {
            url: format!("http://{addr}/v1/chat/completions"),
            captured,
            closed,
            handle: Some(handle),
        }
    }

    pub fn finish(mut self) -> ServerOutcome {
        if let Some(handle) = self.handle.take() {
            handle.join().expect("mock server thread panicked");
        }
        ServerOutcome {
            requests: self.captured.lock().unwrap().clone(),
            closed: self.closed.lock().unwrap().clone(),
        }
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

fn serve_connection(
    mut sock: TcpStream,
    reply: MockReply,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    closed: Arc<Mutex<Vec<bool>>>,
) {
    let req = read_http_request(&mut sock);
    captured.lock().unwrap().push(req);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        reply.status,
        status_text(reply.status)
    );
    if let Some(segments) = &reply.sse_segments {
        if reply.chunked {
            head.push_str("Transfer-Encoding: chunked\r\n");
        } else {
            let total: usize = segments.iter().map(Vec::len).sum();
            head.push_str(&format!("Content-Length: {total}\r\n"));
        }
    } else {
        head.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    let _ = sock.write_all(head.as_bytes());
    let _ = sock.flush();
    match &reply.sse_segments {
        Some(segments) => {
            for segment in segments {
                if reply.chunked {
                    let prefix = format!("{:x}\r\n", segment.len());
                    let _ = sock.write_all(prefix.as_bytes());
                    let _ = sock.write_all(segment);
                    let _ = sock.write_all(b"\r\n");
                } else {
                    let _ = sock.write_all(segment);
                }
                let _ = sock.flush();
                if reply.delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(reply.delay_ms));
                }
            }
            if reply.chunked && !reply.omit_final_chunk {
                let _ = sock.write_all(b"0\r\n\r\n");
                let _ = sock.flush();
            }
        }
        None => {
            let _ = sock.write_all(&reply.body);
            let _ = sock.flush();
        }
    }
    if reply.hold_open || reply.observe_close {
        let timeout = if reply.observe_close {
            OBSERVE_CLOSE_TIMEOUT
        } else {
            HOLD_OPEN_TIMEOUT
        };
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 128];
        let mut saw_close = false;
        while Instant::now() < deadline {
            let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
            match sock.read(&mut buf) {
                Ok(0) => {
                    saw_close = true;
                    break;
                }
                Ok(_) => continue,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(_) => {
                    saw_close = true;
                    break;
                }
            }
        }
        if reply.observe_close {
            closed.lock().unwrap().push(saw_close);
        }
    }
}
