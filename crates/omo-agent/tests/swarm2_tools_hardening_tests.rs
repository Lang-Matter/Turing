#[allow(dead_code)]
mod swarm2_common;

use omo_agent::app::{App, SessionPick};
use omo_agent::provider::OpenRouterProvider;
use omo_agent::tools_exec::tool_read;
use serde_json::json;
use swarm2_common::{sse_event, MockReply, MockServer, TestEnv};

#[test]
fn tool_read_reports_line_numbers_offset_and_remaining_lines() {
    let env = TestEnv::new("read-basics");
    std::fs::write(env.cwd.join("notes.txt"), "l1\nl2\nl3\nl4\n").expect("write fixture");
    let out = tool_read(&env.cwd, &json!({"path": "notes.txt", "offset": 2, "limit": 2}))
        .expect("valid UTF-8 read succeeds");
    assert!(out.contains("    2 | l2\n"), "{out}");
    assert!(out.contains("    3 | l3\n"), "{out}");
    assert!(!out.contains("| l1"), "offset must skip line 1: {out}");
    assert!(out.contains("1 more lines"), "limit overflow notice missing: {out}");
}

#[test]
fn tool_read_rejects_paths_outside_workspace() {
    let env = TestEnv::new("read-containment");
    let outside = env.root.join("outside.txt");
    std::fs::write(&outside, "secret").expect("write outside fixture");
    std::fs::write(env.cwd.join("inside.txt"), "inside-ok").expect("write inside fixture");

    let rel_err = tool_read(&env.cwd, &json!({"path": "../outside.txt"}))
        .expect_err("relative traversal outside workspace must fail");
    assert!(rel_err.contains("outside the workspace"), "{rel_err}");

    let abs_arg = outside.to_string_lossy().to_string();
    let abs_err = tool_read(&env.cwd, &json!({"path": abs_arg}))
        .expect_err("absolute path outside workspace must fail");
    assert!(abs_err.contains("outside the workspace"), "{abs_err}");

    let inside = tool_read(&env.cwd, &json!({"path": "inside.txt"})).expect("inside read works");
    assert!(inside.contains("inside-ok"), "{inside}");
}

#[cfg(windows)]
#[test]
fn tool_read_accepts_verbatim_prefixed_path_inside_workspace() {
    let env = TestEnv::new("read-verbatim");
    let inside = env.cwd.join("inside.txt");
    std::fs::write(&inside, "verbatim-ok").expect("write fixture");
    let verbatim = format!("\\\\?\\{}", inside.display());
    let out = tool_read(&env.cwd, &json!({"path": verbatim}))
        .expect("verbatim-prefixed path inside workspace must be accepted");
    assert!(out.contains("verbatim-ok"), "{out}");
}

#[cfg(windows)]
#[test]
fn tool_read_rejects_unc_and_verbatim_unc_paths_outside_workspace() {
    let env = TestEnv::new("read-unc");
    for path in [
        "\\\\localhost\\C$\\Windows\\win.ini".to_string(),
        "\\\\?\\UNC\\localhost\\C$\\Windows\\win.ini".to_string(),
    ] {
        let err = tool_read(&env.cwd, &json!({"path": path}))
            .expect_err("UNC path outside workspace must be rejected");
        assert!(err.contains("outside the workspace"), "{path}: {err}");
    }
}

#[test]
fn tool_read_non_utf8_file_uses_lossy_fallback() {
    let env = TestEnv::new("read-non-utf8");
    let path = env.cwd.join("binary.dat");
    let mut bytes = b"alpha ".to_vec();
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    bytes.extend_from_slice(b" omega\nbeta ");
    bytes.push(0x80);
    bytes.extend_from_slice(b" gamma\n");
    std::fs::write(&path, bytes).expect("write non-utf8 fixture");
    let out = tool_read(&env.cwd, &json!({"path": "binary.dat"}))
        .expect("non-UTF-8 file must be read with lossy conversion");
    assert!(out.contains("alpha") && out.contains("omega"), "{out}");
    assert!(out.contains("beta") && out.contains("gamma"), "{out}");
    assert!(out.contains('\u{FFFD}'), "lossy replacement char missing: {out}");
    assert!(out.contains("    1 | ") && out.contains("    2 | "), "{out}");
}

#[test]
fn parallel_tool_batch_partial_io_failure_preserves_sibling_result() {
    let env = TestEnv::new("parallel-partial");
    std::fs::write(env.cwd.join("good.txt"), "GOOD-CONTENT").expect("write fixture");

    let turn1 = [
        sse_event(json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "t_ok", "function": {"name": "read", "arguments": "{\"path\":\"good.txt\"}"}},
            {"index": 1, "id": "t_fail", "function": {"name": "read", "arguments": "{\"path\":\"missing.txt\"}"}}
        ]}}]})),
        sse_event(json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat()
    .into_bytes();
    let turn2 = [
        sse_event(json!({"choices": [{"delta": {"content": "partial handled"}}]})),
        sse_event(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat()
    .into_bytes();

    let server = MockServer::start(vec![
        MockReply::sse(vec![turn1], false, 0),
        MockReply::sse(vec![turn2], false, 0),
    ]);
    let provider = OpenRouterProvider::new("sk-partial").with_endpoint(server.url.clone());
    let mut app = App::open(&env.cwd, SessionPick::Blank).expect("app");
    let res = app
        .run_turn("read both", &provider, &mut |_| {})
        .expect("turn completes after partial tool failure");
    assert_eq!(res, "partial handled");

    let outcome = server.finish();
    assert_eq!(outcome.requests.len(), 2);
    let body = outcome.requests[1].json_body();
    let msgs = body["messages"].as_array().expect("messages array");
    let tool_msgs: Vec<_> = msgs.iter().filter(|m| m["role"] == "tool").collect();
    assert_eq!(tool_msgs.len(), 2, "both tool results must return to model");
    let ok = msgs
        .iter()
        .find(|m| m["tool_call_id"] == "t_ok")
        .expect("t_ok result")["content"]
        .as_str()
        .expect("t_ok content");
    let failed = msgs
        .iter()
        .find(|m| m["tool_call_id"] == "t_fail")
        .expect("t_fail result")["content"]
        .as_str()
        .expect("t_fail content");
    assert!(ok.contains("GOOD-CONTENT"), "{ok}");
    assert!(
        failed.contains("Error:") && failed.contains("missing.txt"),
        "failed sibling must report error: {failed}"
    );
    assert!(!failed.contains("GOOD-CONTENT"), "{failed}");
}
