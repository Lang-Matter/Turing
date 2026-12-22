#[allow(dead_code)]
mod swarm2_common;

use omo_agent::provider::{ChatProvider, ChatRequest, OpenRouterProvider};
use omo_core::session::ChatMessage;
use serde_json::json;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use swarm2_common::{sse_event, MockReply, MockServer, TestEnv};

fn chat_request() -> ChatRequest {
    ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high")
}

fn stop_sse(content: &str) -> Vec<u8> {
    [
        sse_event(json!({"choices": [{"delta": {"content": content}}]})),
        sse_event(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat()
    .into_bytes()
}

#[test]
fn repeated_streaming_churn_closes_every_upstream_socket() {
    let _env = TestEnv::new("relay-churn");
    let rounds = 10usize;
    let replies: Vec<MockReply> = (0..rounds)
        .map(|i| {
            MockReply::sse(vec![stop_sse(&format!("chunk-{i}"))], false, 0).observe_close()
        })
        .collect();
    let server = MockServer::start(replies);
    let provider = OpenRouterProvider::new("sk-churn-secret").with_endpoint(server.url.clone());
    let req = chat_request();
    let start = Instant::now();
    for i in 0..rounds {
        let mut deltas = String::new();
        let resp = provider
            .complete_streaming(&req, &mut |d| deltas.push_str(d), None)
            .unwrap_or_else(|e| panic!("round {i} failed: {e}"));
        assert_eq!(resp.content, format!("chunk-{i}"), "round {i}");
        assert_eq!(deltas, format!("chunk-{i}"), "round {i}");
    }
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "churn took too long: {:?}",
        start.elapsed()
    );
    let outcome = server.finish();
    assert_eq!(outcome.requests.len(), rounds);
    assert_eq!(
        outcome.closed,
        vec![true; rounds],
        "relay left upstream socket(s) open after streaming completion"
    );
    for request in &outcome.requests {
        assert_eq!(
            request.header("authorization"),
            Some("Bearer sk-churn-secret")
        );
        assert!(
            request.header("proxy-authorization").is_none(),
            "relay forwarded Proxy-Authorization upstream"
        );
    }
}

#[test]
fn concurrent_lingering_streams_cancel_and_close_promptly() {
    let _env = TestEnv::new("relay-lingering");
    let streams = 4usize;
    let replies: Vec<MockReply> = (0..streams)
        .map(|i| {
            let chunk = sse_event(json!({"choices": [{"delta": {"content": format!("d{i}")}}]}));
            MockReply::sse(vec![chunk.into_bytes()], true, 0)
                .omit_final_chunk()
                .observe_close()
        })
        .collect();
    let server = MockServer::start(replies);
    let endpoint = server.url.clone();
    let workers: Vec<_> = (0..streams)
        .map(|i| {
            let endpoint = endpoint.clone();
            std::thread::spawn(move || {
                let provider = OpenRouterProvider::new("sk-lingering").with_endpoint(endpoint);
                let req = chat_request();
                let cancel = Arc::new(AtomicBool::new(false));
                let cancel_bg = Arc::clone(&cancel);
                let trigger = std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    cancel_bg.store(true, Ordering::Relaxed);
                });
                let start = Instant::now();
                let mut got = String::new();
                let result =
                    provider.complete_streaming(&req, &mut |d| got.push_str(d), Some(cancel.as_ref()));
                let elapsed = start.elapsed();
                trigger.join().expect("cancel trigger thread");
                (i, result, got, elapsed)
            })
        })
        .collect();
    let mut contents = Vec::new();
    for worker in workers {
        let (i, result, got, elapsed) = worker.join().expect("stream worker thread");
        assert!(
            matches!(&result, Err(e) if e == "Stopped by user."),
            "stream {i} expected stop, got {:?}",
            result.as_ref().err()
        );
        assert!(
            elapsed < Duration::from_millis(2500),
            "stream {i} shutdown with lingering connection took {elapsed:?}"
        );
        contents.push(got);
    }
    contents.sort();
    let mut expected: Vec<String> = (0..streams).map(|i| format!("d{i}")).collect();
    expected.sort();
    assert_eq!(contents, expected, "each lingering stream must deliver its delta before cancel");
    let outcome = server.finish();
    assert_eq!(outcome.closed, vec![true; streams]);
}

#[test]
fn panicking_delta_callback_closes_relay_socket() {
    let _env = TestEnv::new("relay-panic");
    let chunk = sse_event(json!({"choices": [{"delta": {"content": "boom"}}]}));
    let server = MockServer::start(vec![
        MockReply::sse(vec![chunk.into_bytes()], true, 0)
            .omit_final_chunk()
            .observe_close(),
    ]);
    let provider = OpenRouterProvider::new("sk-panic").with_endpoint(server.url.clone());
    let req = chat_request();
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
        provider.complete_streaming(
            &req,
            &mut |_| panic!("simulated consumer panic"),
            None,
        )
    }));
    assert!(outcome.is_err(), "callback panic must propagate");
    let server_outcome = server.finish();
    assert_eq!(
        server_outcome.closed,
        vec![true],
        "StreamRelay leaked upstream socket after on_delta panic"
    );
}
