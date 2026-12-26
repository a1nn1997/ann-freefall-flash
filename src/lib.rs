//! Ann Voice Agent: a voice-first desktop agent UI and Rust CLI sharing one
//! config, provider-neutral model catalog, token-protected loopback model
//! gateway, managed desktop runtime processes, persistent sessions, shared
//! diagnostics and a native egui desktop window.

pub mod applog;
pub mod bridge;
pub mod cli;
pub mod config;
pub mod diagnostics;
pub mod engine;
pub mod history;
pub mod install;
pub mod launcher;
pub mod model_presets;
pub mod voice;

#[cfg(feature = "ui")]
pub mod ui;
