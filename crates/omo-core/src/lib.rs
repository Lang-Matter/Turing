//! Core library for Oh My OpenCode (Rust).
//!
//! This crate is the shared, UI-agnostic heart of both `omo-code` (terminal) and
//! `omo-desktop` (native egui desktop shell). It is deliberately dependency-light so it
//! can also be vendored into the OpenCode Rust workspace (`packages/cli-rs` and
//! `packages/desktop/features/omo`).

pub mod agents;
pub mod config;
pub mod goal;
pub mod hooks;
pub mod logging;
pub mod mailbox;
pub mod memory;
pub mod model;
pub mod moore;
pub mod plan;
pub mod plugins;
pub mod session;
pub mod slash;
pub mod tools;
pub mod util;

pub const APP_NAME: &str = "Oh My OpenCode";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_TAGLINE: &str = "Rust-native Oh My OpenAgent inside OpenCode Desktop + TUI";
