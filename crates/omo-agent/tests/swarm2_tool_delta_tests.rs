#[allow(dead_code)]
mod swarm2_common;

use omo_agent::provider::{ChatProvider, OpenRouterProvider};
use serde_json::json;
use swarm2_common::{chat_request, sse_stream, MockReply, MockServer, TestEnv};

#[test]
fn out_of_order_tool_delta_indices_assemble_by_index() {
    let _env = TestEnv::new("sse-out-of-order-tools");
    let body = sse_stream(&[
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 1, "id": "call_b",
            "function": {"name": "read", "arguments": "{\"path\":\"b"}
        }]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call_a",
            "function": {"name": "bash", "arguments": "{\"command\":\""}
        }]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 1, "function": {"arguments": ".txt\"}"}
        }]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "function": {"arguments": "ls\"}"}
        }]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let server = MockServer::start(vec![MockReply::sse(vec![body], false, 0)]);
    let provider = OpenRouterProvider::new("sk-ooo").with_endpoint(server.url.clone());
    let req = chat_request();
    let resp = provider
        .complete_streaming(&req, &mut |_| {}, None)
        .expect("out-of-order tool deltas assemble");
    assert_eq!(resp.tool_calls.len(), 2);
    assert_eq!(resp.tool_calls[0].id, "call_a");
    assert_eq!(resp.tool_calls[0].name, "bash");
    assert_eq!(resp.tool_calls[0].arguments, "{\"command\":\"ls\"}");
    assert_eq!(resp.tool_calls[1].id, "call_b");
    assert_eq!(resp.tool_calls[1].name, "read");
    assert_eq!(resp.tool_calls[1].arguments, "{\"path\":\"b.txt\"}");
    server.finish();
}

#[test]
fn duplicate_identical_tool_delta_headers_preserve_arguments() {
    let _env = TestEnv::new("sse-duplicate-tool-deltas");
    let body = sse_stream(&[
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call_dup",
            "function": {"name": "read", "arguments": "{\"path\":"}
        }]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call_dup",
            "function": {"name": "read", "arguments": "\"dup.txt\"}"}
        }]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let server = MockServer::start(vec![MockReply::sse(vec![body], false, 0)]);
    let provider = OpenRouterProvider::new("sk-dup").with_endpoint(server.url.clone());
    let req = chat_request();
    let resp = provider
        .complete_streaming(&req, &mut |_| {}, None)
        .expect("duplicate identical tool headers preserve fragments");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_dup");
    assert_eq!(resp.tool_calls[0].name, "read");
    assert_eq!(resp.tool_calls[0].arguments, "{\"path\":\"dup.txt\"}");
    server.finish();
}
