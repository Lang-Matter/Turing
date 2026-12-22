#![allow(dead_code, unused_imports)]

pub mod env;
pub mod guard;
pub mod http;
pub mod server;

pub use env::TestEnv;
pub use guard::NoConnectGuard;
pub use http::{sse_event, sse_stream, CapturedRequest, MockReply};
pub use server::{MockServer, ServerOutcome};

use omo_agent::provider::ChatRequest;
use omo_core::session::ChatMessage;

pub fn chat_request() -> ChatRequest {
    ChatRequest::new(vec![ChatMessage::user("hi")], vec![], "high")
}
