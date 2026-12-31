//! Zed: the threads of its Agent Panel, in one SQLite file,
//! `threads/threads.db` in the local data folder.
//!
//! Checked against the Zed source (v1.31.0): `crates/agent/src/db.rs` (`DbThread`:
//! `updated_at`, `model`, `request_token_usage`), `crates/agent/src/legacy_thread.rs`
//! (`SerializedLanguageModel`) and `crates/language_model_core` (`TokenUsage`).
//! The `data` column is zstd-compressed JSON, or plain JSON in older rows.
//!
//! Each request with usage is one call. Zed keeps no time per request, so a request
//! is dated by its thread's last update. The model is the thread's current model,
//! which can differ from the model of an earlier request in the same thread.

use super::{Call, LocalTool, UNKNOWN};
use crate::db::Database;
use crate::error::{AimError, Result};
use crate::paths::PathEnv;
use crate::providers::common::rollout::MAX_DECOMPRESSED_BYTES;
use crate::types::TokenCounts;
use chrono::{DateTime, Utc};
use ruzstd::decoding::StreamingDecoder;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

pub static TOOL: LocalTool = LocalTool {
    id: "zed",
    name: "Zed",
    description: "Reads the tokens of each request from the agent threads Zed saves on this PC.",
    docs_url: "https://zed.dev/docs",
    folders: |env| threads_folders(env),
    files: database_file,
    read,
};

/// Windows keeps it under the local app data folder. macOS and Linux use the
/// Application Support and XDG data folders.
fn threads_folders(env: &PathEnv) -> Vec<PathBuf> {
    vec![
        env.local_data_dir().join("Zed").join("threads"),
        env.home.join(".local").join("share").join("zed").join("threads"),
        env.home.join("Library").join("Application Support").join("Zed").join("threads"),
    ]
}

fn database_file(folder: &Path) -> Vec<PathBuf> {
    let file = folder.join("threads.db");
    if file.is_file() {
        vec![file]
    } else {
        Vec::new()
    }
}

fn read(path: &Path, _since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let db = Database::open_read_only(path)?;
    let mut rows = db.connection().prepare("SELECT id, summary, updated_at, data_type, data FROM threads")?;
    let threads = rows.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Vec<u8>>(4)?,
        ))
    })?;
    let mut calls = Vec::new();
    for thread in threads {
        let (id, summary, updated_at, data_type, data) = thread?;
        // A thread that cannot be read is skipped; the others still count.
        let Ok(json) = thread_json(&data_type, &data) else { continue };
        let fallback_time = updated_at.unwrap_or_default();
        calls.extend(calls_in(&json, &id, summary, &fallback_time));
    }
    Ok(calls)
}

fn thread_json(data_type: &str, data: &[u8]) -> Result<Value> {
    let bytes = match data_type {
        "zstd" => decompress(data)?,
        "json" => data.to_vec(),
        other => return Err(AimError::InvalidData(format!("unknown Zed data type {other}"))),
    };
    Ok(serde_json::from_slice(&bytes)?)
}

fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    let mut decoder = StreamingDecoder::new(data)
        .map_err(|e| AimError::InvalidData(format!("invalid zstd data in Zed thread: {e}")))?;
    let mut out = Vec::new();
    (&mut decoder)
        .take(MAX_DECOMPRESSED_BYTES)
        .read_to_end(&mut out)
        .map_err(|e| AimError::InvalidData(format!("invalid zstd data in Zed thread: {e}")))?;
    Ok(out)
}

/// The requests of one thread that have usage. The key is the thread and the
/// request id, which do not change when the thread is saved again.
fn calls_in(thread: &Value, thread_id: &str, summary: Option<String>, fallback_time: &str) -> Vec<Call> {
    let Some(requests) = thread.get("request_token_usage").and_then(Value::as_object) else {
        return Vec::new();
    };
    let title = text(thread, "title").or(summary);
    let timestamp = text(thread, "updated_at").unwrap_or_else(|| fallback_time.to_string());
    let (provider_id, model_id) = match thread.get("model") {
        Some(model) => (
            text(model, "provider").unwrap_or_else(|| UNKNOWN.to_string()),
            text(model, "model").unwrap_or_else(|| UNKNOWN.to_string()),
        ),
        None => (UNKNOWN.to_string(), UNKNOWN.to_string()),
    };
    requests
        .iter()
        .filter_map(|(request, usage)| {
            let tokens = tokens_of(usage);
            if tokens.is_empty() {
                return None;
            }
            Some(Call {
                key: format!("{thread_id}:{request}"),
                provider_id: provider_id.clone(),
                model_id: model_id.clone(),
                session_id: thread_id.to_string(),
                title: title.clone(),
                folder: None,
                timestamp: timestamp.clone(),
                tokens,
                cost_usd: None,
            })
        })
        .collect()
}

/// Zed reports the uncached input on its own, so the cache reads are separate.
/// It does not report reasoning tokens separately.
fn tokens_of(usage: &Value) -> TokenCounts {
    let number = |field: &str| usage.get(field).and_then(Value::as_i64).unwrap_or(0).max(0);
    TokenCounts {
        input: number("input_tokens"),
        output: number("output_tokens"),
        cache_read: number("cache_read_input_tokens"),
        cache_write: number("cache_creation_input_tokens"),
        reasoning: 0,
    }
}

fn text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_with_usage_become_calls_with_cache_reads_separate() {
        let thread = serde_json::json!({
            "title": "Fix the parser",
            "updated_at": "2026-12-31T10:00:00Z",
            "model": {"provider": "anthropic", "model": "claude-sonnet"},
            "request_token_usage": {
                "req-1": {"input_tokens": 300, "output_tokens": 80,
                          "cache_creation_input_tokens": 20, "cache_read_input_tokens": 500},
                "req-2": {}
            }
        });
        let calls = calls_in(&thread, "thread-a", None, "2026-12-30T00:00:00Z");
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.key, "thread-a:req-1");
        assert_eq!(call.provider_id, "anthropic");
        assert_eq!(call.model_id, "claude-sonnet");
        assert_eq!(call.title.as_deref(), Some("Fix the parser"));
        assert_eq!(call.timestamp, "2026-12-31T10:00:00Z");
        assert_eq!(call.tokens.input, 300);
        assert_eq!(call.tokens.output, 80);
        assert_eq!(call.tokens.cache_write, 20);
        assert_eq!(call.tokens.cache_read, 500);
    }

    #[test]
    fn plain_json_rows_are_read_and_unknown_types_are_refused() {
        let json = br#"{"title":"t","request_token_usage":{}}"#;
        assert!(thread_json("json", json).is_ok());
        assert!(thread_json("bogus", json).is_err());
    }
}
