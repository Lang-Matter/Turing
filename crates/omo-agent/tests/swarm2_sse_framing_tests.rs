#[allow(dead_code)]
mod swarm2_common;

use omo_agent::provider::{ChatProvider, OpenRouterProvider};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use swarm2_common::{chat_request, sse_stream, MockReply, MockServer, TestEnv};

#[test]
fn one_byte_tcp_splits_reassemble_multibyte_utf8() {
    let _env = TestEnv::new("sse-one-byte-utf8");
    let content = "héllo 🦀 世界";
    let body = sse_stream(&[
        json!({"choices": [{"delta": {"content": content}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
    ]);
    let segments: Vec<Vec<u8>> = body.iter().map(|byte| vec![*byte]).collect();
    for chunked in [true, false] {
        let server = MockServer::start(vec![MockReply::sse(segments.clone(), chunked, 0)]);
        let provider =
            OpenRouterProvider::new("sk-one-byte").with_endpoint(server.url.clone());
        let req = chat_request();
        let mut deltas = String::new();
        let resp = provider
            .complete_streaming(&req, &mut |d| deltas.push_str(d), None)
            .unwrap_or_else(|e| panic!("chunked={chunked}: {e}"));
        assert_eq!(deltas, content, "chunked={chunked}");
        assert_eq!(resp.content, content, "chunked={chunked}");
        assert_eq!(resp.finish_reason, "stop", "chunked={chunked}");
        server.finish();
    }
}

#[test]
fn invalid_utf8_sse_bytes_fail_cleanly_without_panic() {
    let _env = TestEnv::new("sse-invalid-utf8");
    let mut body = b"data: {\"choices\":[{\"delta\":{\"content\":\"ok".to_vec();
    body.extend_from_slice(&[0xFF, 0xFE]);
    body.extend_from_slice(b"\"}}]}\n\ndata: [DONE]\n\n");
    let server = MockServer::start(vec![MockReply::sse(vec![body], false, 0)]);
    let provider = OpenRouterProvider::new("sk-invalid-utf8").with_endpoint(server.url.clone());
    let req = chat_request();
    let res = provider.complete_streaming(&req, &mut |_| {}, None);
    let err = res.expect_err("invalid UTF-8 SSE bytes must be rejected");
    let lower = err.to_ascii_lowercase();
    assert!(
        lower.contains("stream read error")
            || lower.contains("utf-8")
            || lower.contains("utf8"),
        "unexpected invalid-UTF-8 error: {err}"
    );
    assert!(
        !lower.contains("\"content\":\"ok"),
        "invalid UTF-8 line leaked into error: {err}"
    );
    server.finish();
}

#[test]
fn truncated_eof_with_finish_reason_tool_calls_is_rejected() {
    let _env = TestEnv::new("sse-truncated-tool-calls");
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_t\",",
        "\"function\":{\"name\":\"write\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\",\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n"
    );
    let server = MockServer::start(vec![MockReply::sse(vec![body.as_bytes().to_vec()], false, 0)]);
    let provider = OpenRouterProvider::new("sk-truncated").with_endpoint(server.url.clone());
    let req = chat_request();
    let res = provider.complete_streaming(&req, &mut |_| {}, None);
    let err = res.expect_err(
        "truncated finish_reason=tool_calls without [DONE] must not return Ok with broken arguments",
    );
    let lower = err.to_ascii_lowercase();
    assert!(
        lower.contains("tool")
            || lower.contains("truncat")
            || lower.contains("json")
            || lower.contains("incomplete"),
        "error must explain truncated tool-call stream: {err}"
    );
    server.finish();
}

#[test]
fn done_line_without_trailing_blank_line_returns_promptly_on_keepalive() {
    let _env = TestEnv::new("sse-done-no-blank");
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"done-now\"}}]}\n\ndata: [DONE]\n";
    let server = MockServer::start(vec![MockReply::sse(vec![body.as_bytes().to_vec()], true, 0)
        .omit_final_chunk()
        .hold_open()]);
    let provider = OpenRouterProvider::new("sk-done-keepalive").with_endpoint(server.url.clone());
    let req = chat_request();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = Arc::clone(&cancel);
    let trigger = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(900));
        cancel_bg.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let res = provider.complete_streaming(&req, &mut |_| {}, Some(cancel.as_ref()));
    let elapsed = start.elapsed();
    trigger.join().expect("cancel trigger thread");
    let resp = res.expect("data: [DONE]\\n must complete without waiting for a blank line");
    assert_eq!(resp.content, "done-now");
    assert!(
        elapsed < Duration::from_millis(600),
        "keep-alive [DONE] completion took {elapsed:?}"
    );
    server.finish();
}

#[test]
fn oversized_sse_line_is_rejected_cleanly() {
    let _env = TestEnv::new("sse-line-cap");
    let huge = "a".repeat(4 * 1024 * 1024);
    let body = sse_stream(&[json!({"choices": [{"delta": {"content": huge}}]})]);
    let server = MockServer::start(vec![MockReply::sse(vec![body], false, 0)]);
    let provider = OpenRouterProvider::new("sk-line-cap").with_endpoint(server.url.clone());
    let req = chat_request();
    let res = provider.complete_streaming(&req, &mut |_| {}, None);
    let err = res.expect_err("oversized SSE line must be rejected by a line cap");
    let lower = err.to_ascii_lowercase();
    assert!(
        lower.contains("line")
            || lower.contains("limit")
            || lower.contains("cap")
            || lower.contains("long")
            || lower.contains("large"),
        "error must identify the oversized line: {err}"
    );
    server.finish();
}
