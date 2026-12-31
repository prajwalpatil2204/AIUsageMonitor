//! Continue (the VS Code and JetBrains extension, and the `cn` CLI): one JSON file
//! per chat session under `~/.continue/sessions`.
//!
//! Checked against a session file that the Continue CLI (1.5.47) wrote for a fake
//! OpenAI-compatible model (see tools/check-continue-session.py and the Continue
//! check workflow). An answer keeps the usage of its provider, as the provider
//! reported it: OpenAI names (`prompt_tokens`, `prompt_tokens_details`) or
//! Anthropic names (`input_tokens`, `cache_read_input_tokens`). The usage of the
//! whole session is not used, because it is a running total that drops the cached
//! tokens. Continue keeps no time per answer, so an answer is dated by the last
//! time its session file was saved. `input` excludes the cached tokens.

use super::{Call, LocalTool, MAX_JSON_BYTES, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::jsonl::read_text_bounded;
use crate::types::TokenCounts;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub static TOOL: LocalTool = LocalTool {
    id: "continue",
    name: "Continue",
    description: "Reads the tokens of each answer from the chat sessions Continue saves on this PC.",
    docs_url: "https://docs.continue.dev",
    folders: |env| vec![sessions_folder(env)],
    files: session_files,
    read,
};

/// `CONTINUE_GLOBAL_DIR` moves the whole `.continue` folder.
fn sessions_folder(env: &PathEnv) -> PathBuf {
    let dir = env
        .var("CONTINUE_GLOBAL_DIR")
        .map_or_else(|| env.home.join(".continue"), |dir| expand_tilde(env, dir));
    dir.join("sessions")
}

/// Every session file, but not the index that lists them.
fn session_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = collect_files(folder, Some("json"), WalkLimits { max_depth: 0, ..Default::default() });
    files.retain(|file| file.file_name().is_some_and(|name| name != "sessions.json"));
    files
}

fn read(path: &Path, _since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let session: Value = serde_json::from_str(&read_text_bounded(path, MAX_JSON_BYTES)?)?;
    let Ok(modified) = std::fs::metadata(path).and_then(|meta| meta.modified()) else {
        return Ok(Vec::new());
    };
    let timestamp = DateTime::<Utc>::from(modified).to_rfc3339();
    let fallback_id = path.file_stem().map_or_else(|| UNKNOWN.to_string(), |stem| stem.to_string_lossy().into_owned());
    Ok(calls_in(&session, &fallback_id, &timestamp))
}

/// The answers of one session that have usage. The key is the position in the
/// history: answers are only added to the end, so a key does not change.
fn calls_in(session: &Value, fallback_id: &str, timestamp: &str) -> Vec<Call> {
    let Some(history) = session.get("history").and_then(Value::as_array) else {
        return Vec::new();
    };
    let session_id = text(session, "sessionId").unwrap_or_else(|| fallback_id.to_string());
    let title = text(session, "title");
    let folder = text(session, "workspaceDirectory");
    let session_model = text(session, "chatModelTitle");
    history
        .iter()
        .enumerate()
        .filter_map(|(position, item)| {
            let usage = item.pointer("/message/usage")?;
            let tokens = tokens_of(usage);
            if tokens.is_empty() {
                return None;
            }
            let model = text(usage, "model").or_else(|| session_model.clone()).unwrap_or_else(|| UNKNOWN.to_string());
            Some(Call {
                key: format!("{session_id}:{position}"),
                provider_id: UNKNOWN.to_string(),
                model_id: model,
                session_id: session_id.clone(),
                title: title.clone(),
                folder: folder.clone(),
                timestamp: timestamp.to_string(),
                tokens,
                cost_usd: None,
            })
        })
        .collect()
}

/// OpenAI-style usage: `prompt_tokens` includes the cached tokens, and
/// `completion_tokens` includes the reasoning tokens. Anthropic-style usage keeps
/// the cache on its own. Both shapes are read, so either provider counts.
fn tokens_of(usage: &Value) -> TokenCounts {
    let number = |path: &str| {
        let value = usage.pointer(path);
        value.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0).max(0)
    };
    if usage.get("prompt_tokens").is_some() || usage.get("completion_tokens").is_some() {
        let prompt = number("/prompt_tokens");
        let cached = number("/prompt_tokens_details/cached_tokens");
        return TokenCounts {
            input: (prompt - cached).max(0),
            output: number("/completion_tokens"),
            cache_read: cached,
            cache_write: number("/prompt_tokens_details/cache_write_tokens"),
            reasoning: number("/completion_tokens_details/reasoning_tokens"),
        };
    }
    if usage.get("input_tokens").is_some() || usage.get("output_tokens").is_some() {
        return TokenCounts {
            input: number("/input_tokens"),
            output: number("/output_tokens"),
            cache_read: number("/cache_read_input_tokens"),
            cache_write: number("/cache_creation_input_tokens"),
            reasoning: 0,
        };
    }
    TokenCounts { input: 0, output: 0, cache_read: 0, cache_write: 0, reasoning: 0 }
}

fn text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_with_usage_become_calls_and_cached_tokens_are_not_input() {
        let session = serde_json::json!({
            "sessionId": "abc",
            "title": "Fix retry",
            "workspaceDirectory": "/w/api",
            "chatModelTitle": "Claude Sonnet",
            "history": [
                {"message": {"role": "user", "content": "hi"}},
                {"message": {"role": "assistant", "content": "ok", "usage": {
                    "prompt_tokens": 1000,
                    "completion_tokens": 200,
                    "prompt_tokens_details": {"cached_tokens": 400},
                    "completion_tokens_details": {"reasoning_tokens": 50}
                }}}
            ]
        });
        let calls = calls_in(&session, "fallback", "2026-12-31T00:00:00+00:00");
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.key, "abc:1");
        assert_eq!(call.model_id, "Claude Sonnet");
        assert_eq!(call.folder.as_deref(), Some("/w/api"));
        assert_eq!(call.tokens.input, 600);
        assert_eq!(call.tokens.cache_read, 400);
        assert_eq!(call.tokens.output, 200);
        assert_eq!(call.tokens.reasoning, 50);
    }

    #[test]
    fn the_shape_the_cli_wrote_is_read() {
        // Taken from a session file the Continue CLI wrote for a fake OpenAI model.
        let session = serde_json::json!({
            "sessionId": "0b2c",
            "title": "Say hello",
            "usage": {"totalCost": 0.000213, "promptTokens": 123, "completionTokens": 45},
            "history": [
                {"message": {"role": "user", "content": "Say hello."}},
                {"message": {"role": "assistant", "content": "Hello.", "usage": {
                    "prompt_tokens": 123, "completion_tokens": 45, "total_tokens": 168,
                    "prompt_tokens_details": {"cached_tokens": 10},
                    "completion_tokens_details": {"reasoning_tokens": 5},
                    "model": "mock-model", "cost_cents": 0}}}
            ]
        });
        let calls = calls_in(&session, "fallback", "2026-12-31T00:00:00+00:00");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].model_id, "mock-model");
        assert_eq!(calls[0].tokens.input, 113);
        assert_eq!(calls[0].tokens.cache_read, 10);
        assert_eq!(calls[0].tokens.output, 45);
        assert_eq!(calls[0].tokens.reasoning, 5);
    }

    #[test]
    fn anthropic_style_usage_keeps_the_cache_separate() {
        let session = serde_json::json!({
            "sessionId": "a",
            "history": [{"message": {"role": "assistant", "usage": {
                "input_tokens": 50, "output_tokens": 7,
                "cache_read_input_tokens": 400, "cache_creation_input_tokens": 20}}}]
        });
        let calls = calls_in(&session, "a", "2026-12-31T00:00:00+00:00");
        assert_eq!(calls[0].tokens.input, 50);
        assert_eq!(calls[0].tokens.cache_read, 400);
        assert_eq!(calls[0].tokens.cache_write, 20);
    }

    #[test]
    fn a_session_without_usage_gives_no_calls() {
        let session = serde_json::json!({"sessionId": "x", "history": [{"message": {"role": "user"}}]});
        assert!(calls_in(&session, "x", "2026-12-31T00:00:00+00:00").is_empty());
    }
}
