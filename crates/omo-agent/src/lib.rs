pub mod app;
pub mod app_tools;
pub mod provider;
pub mod tools_exec;

pub use app::{find_computer_engine, AgentEvent, App, BackgroundTask, DurableTask, SlashOutcome};
pub use provider::{ChatProvider, ChatRequest, ChatResponse, OpenRouterProvider, ScriptedProvider, Usage};

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
