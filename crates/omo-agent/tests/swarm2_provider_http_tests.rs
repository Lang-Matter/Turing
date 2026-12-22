#[allow(dead_code)]
mod swarm2_common;

use omo_agent::provider::{ChatProvider, OpenRouterProvider};
use swarm2_common::{chat_request, MockReply, MockServer, NoConnectGuard, TestEnv};

#[test]
fn rate_limit_error_surfaces_retry_after_seconds() {
    let _env = TestEnv::new("retry-after-seconds");
    let server = MockServer::start(vec![MockReply::json_with_headers(
        429,
        &[("Retry-After", "7")],
        r#"{"error":{"message":"slow down"}}"#,
    )]);
    let provider = OpenRouterProvider::new("sk-retry").with_endpoint(server.url.clone());
    let req = chat_request();
    let err = provider.complete(&req).expect_err("429 must fail");
    let lower = err.to_ascii_lowercase();
    assert!(lower.contains("rate limited"), "{err}");
    assert!(
        lower.contains("retry-after") || lower.contains("retry after") || err.contains('7'),
        "Retry-After seconds not surfaced: {err}"
    );
    server.finish();
}

#[test]
fn rate_limit_error_surfaces_retry_after_http_date() {
    let _env = TestEnv::new("retry-after-date");
    let server = MockServer::start(vec![MockReply::json_with_headers(
        429,
        &[("Retry-After", "Wed, 21 Oct 2026 07:28:00 GMT")],
        r#"{"error":{"message":"slow down"}}"#,
    )]);
    let provider = OpenRouterProvider::new("sk-retry-date").with_endpoint(server.url.clone());
    let req = chat_request();
    let err = provider
        .complete_streaming(&req, &mut |_| {}, None)
        .expect_err("429 must fail");
    let lower = err.to_ascii_lowercase();
    assert!(lower.contains("rate limited"), "{err}");
    assert!(
        lower.contains("retry-after")
            || lower.contains("retry after")
            || lower.contains("retry in")
            || lower.contains("second")
            || err.contains("07:28")
            || err.contains("2026"),
        "Retry-After HTTP-date not surfaced: {err}"
    );
    server.finish();
}

#[test]
fn redirects_301_302_303_307_308_are_refused_for_complete_and_streaming() {
    let _env = TestEnv::new("redirect-matrix");
    let guard = NoConnectGuard::start();
    let target = guard.url_with_query();
    let secret = "sk-redirect-secret-xyz";
    let req = chat_request();
    for code in [301u16, 302, 303, 307, 308] {
        for streaming in [false, true] {
            let server = MockServer::start(vec![MockReply::redirect(code, &target)]);
            let provider = OpenRouterProvider::new(secret).with_endpoint(server.url.clone());
            let err = if streaming {
                provider
                    .complete_streaming(&req, &mut |_| {}, None)
                    .expect_err("redirect must be refused")
            } else {
                provider.complete(&req).expect_err("redirect must be refused")
            };
            assert!(
                err.contains("redirect refused") && err.contains(&format!("[HTTP {code}]")),
                "code={code} streaming={streaming} err={err}"
            );
            assert!(!err.contains(secret), "API key leaked: {err}");
            assert!(!err.contains("rawkey123"), "redirect query key leaked: {err}");
            assert!(!err.contains("deadbeef"), "redirect query sig leaked: {err}");
            let outcome = server.finish();
            assert_eq!(outcome.requests.len(), 1, "code={code} streaming={streaming}");
            assert!(
                outcome.requests[0]
                    .request_line
                    .starts_with("POST /v1/chat/completions "),
                "code={code} streaming={streaming} request_line={}",
                outcome.requests[0].request_line
            );
            assert_eq!(
                outcome.requests[0].header("authorization"),
                Some(format!("Bearer {secret}").as_str())
            );
        }
    }
    assert_eq!(guard.hits(), 0, "provider contacted redirect target");
}
