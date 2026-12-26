//! Ann Freefall-Flash — voice-first desktop agent UI and Rust CLI built on the
//! same architecture as Ann Harness: a shared config, selectable model
//! presets, a loopback OpenCode/DeepSeek bridge, managed Freefall brain and
//! client processes, persistent sessions, a `doctor` diagnostics surface and
//! an native egui desktop window.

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
