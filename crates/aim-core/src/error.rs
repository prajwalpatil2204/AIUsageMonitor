//! Error types for the AI Usage Monitor core engine.
//!
//! Every fallible operation in the core returns [`AimError`]. Provider
//! collectors never panic on malformed data: unreadable files, unexpected JSON
//! shapes and missing fields are turned into typed errors that the scheduler
//! records in `sync_history` and surfaces in the UI as integration health.

use std::path::PathBuf;

/// Convenient result alias used across the core crate.
pub type Result<T> = std::result::Result<T, AimError>;

#[derive(Debug, thiserror::Error)]
pub enum AimError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("database migration error: {0}")]
    Migration(String),

    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("provider '{provider}' error: {message}")]
    Provider { provider: String, message: String },

    #[error("provider '{provider}' data not found: {message}")]
    ProviderDataMissing { provider: String, message: String },

    #[error("http error: {0}")]
    Http(String),

    #[error("http status {status} from {url}")]
    HttpStatus { status: u16, url: String },

    #[error("secret store error: {0}")]
    Secret(String),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid data: {0}")]
    InvalidData(String),

    #[error("operation not supported on this platform: {0}")]
    UnsupportedPlatform(String),
}

impl AimError {
    pub fn provider(provider: impl Into<String>, message: impl Into<String>) -> Self {
        AimError::Provider { provider: provider.into(), message: message.into() }
    }

    pub fn missing_data(provider: impl Into<String>, message: impl Into<String>) -> Self {
        AimError::ProviderDataMissing { provider: provider.into(), message: message.into() }
    }

    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        AimError::Io { path: path.into(), source }
    }

    /// True when the error means "this provider simply has no local data",
    /// which is a normal state rather than a failure worth alerting about.
    pub fn is_missing_data(&self) -> bool {
        matches!(self, AimError::ProviderDataMissing { .. })
    }
}
