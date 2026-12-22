use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

pub fn sse_event(val: Value) -> String {
    format!("data: {val}\n\n")
}

pub fn sse_stream(events: &[Value]) -> Vec<u8> {
    let mut out = String::new();
    for event in events {
        out.push_str(&sse_event(event.clone()));
    }
    out.push_str("data: [DONE]\n\n");
    out.into_bytes()
}

#[derive(Clone, Debug)]
pub struct CapturedRequest {
    pub request_line: String,
    pub headers: BTreeMap<String, String>,
    pub body_text: String,
}

impl CapturedRequest {
    pub fn json_body(&self) -> Value {
        serde_json::from_str(&self.body_text)
            .unwrap_or_else(|e| panic!("invalid JSON body ({e}): {}", self.body_text))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

#[derive(Clone, Debug)]
pub struct MockReply {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    pub(crate) sse_segments: Option<Vec<Vec<u8>>>,
    pub(crate) chunked: bool,
    pub(crate) delay_ms: u64,
    pub(crate) omit_final_chunk: bool,
    pub(crate) hold_open: bool,
    pub(crate) observe_close: bool,
}

pub(crate) fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

impl MockReply {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        let body = body.into().into_bytes();
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body,
            sse_segments: None,
            chunked: false,
            delay_ms: 0,
            omit_final_chunk: false,
            hold_open: false,
            observe_close: false,
        }
    }

    pub fn json_with_headers(
        status: u16,
        headers: &[(&str, &str)],
        body: impl Into<String>,
    ) -> Self {
        let mut reply = Self::json(status, body);
        for (name, value) in headers {
            reply.headers.push(((*name).to_string(), (*value).to_string()));
        }
        reply
    }

    pub fn redirect(status: u16, location: &str) -> Self {
        let body = format!(r#"{{"error":{{"message":"redirected to {location}"}}}}"#);
        let mut reply = Self::json(status, body);
        reply
            .headers
            .push(("Location".to_string(), location.to_string()));
        reply
    }

    pub fn sse(segments: Vec<Vec<u8>>, chunked: bool, delay_ms: u64) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            body: Vec::new(),
            sse_segments: Some(segments),
            chunked,
            delay_ms,
            omit_final_chunk: false,
            hold_open: false,
            observe_close: false,
        }
    }

    pub fn omit_final_chunk(mut self) -> Self {
        self.omit_final_chunk = true;
        self
    }

    pub fn hold_open(mut self) -> Self {
        self.hold_open = true;
        self
    }

    pub fn observe_close(mut self) -> Self {
        self.observe_close = true;
        self.hold_open = true;
        self
    }
}

pub(crate) const OBSERVE_CLOSE_TIMEOUT: Duration = Duration::from_millis(2500);
pub(crate) const HOLD_OPEN_TIMEOUT: Duration = Duration::from_millis(5000);
