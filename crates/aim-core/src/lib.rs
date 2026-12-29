//! # aim-core
//!
//! Platform-independent engine behind **TokenPulse**, a Windows desktop
//! application that monitors AI coding tools and AI provider usage.
//!
//! Layering:
//!
//! ```text
//! providers/   collectors (Claude Code, Codex, OpenCode, OpenRouter, …)
//! quota/       quota engine   — provider-reported vs. estimated vs. unavailable
//! usage/       usage engine   — normalisation + aggregation (models/providers/sessions)
//! pricing/     cost engine    — API-equivalent estimates from list prices
//! notifications/ alert engine — thresholds, resets, disconnects, failures, staleness
//! db/          SQLite persistence, versioned migrations, repositories
//! scheduler/   polling interval, single-flight, debounce
//! security/    secret storage (DPAPI on Windows) + redaction
//! engine.rs    collect → normalise → persist → alert orchestration
//! ```
//!
//! The desktop app (`aim-app`) and the headless CLI (`aim-cli`) are thin
//! layers over this crate; all authoritative numbers are produced here.

pub mod db;
pub mod engine;
pub mod error;
pub mod logging;
pub mod mcp;
pub mod models;
pub mod notifications;
pub mod paths;
pub mod pricing;
pub mod providers;
pub mod quota;
pub mod scheduler;
pub mod security;
pub mod settings;
pub mod types;
pub mod updates;
pub mod usage;
pub mod util_time;

pub use engine::{CollectSummary, Engine, MonitorStatus, ProviderRunOutcome};
pub use error::{AimError, Result};
pub use paths::{HostOs, PathEnv};
pub use settings::AppSettings;
pub use types::*;

/// Application name, used in window titles, notifications and the installer.
pub const APP_NAME: &str = "TokenPulse";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
