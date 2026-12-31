//! Continue (the VS Code and JetBrains extension, and the `cn` CLI): one JSON file
//! per chat session under `~/.continue/sessions`.
//!
//! Checked against the Continue source (`core/index.d.ts`: `Session`,
//! `AssistantChatMessage` and `Usage`). An answer with `usage` is one request.
//! Continue keeps no time per answer, so an answer is dated by the last time its
//! session file was saved. A long session can therefore be dated later than its
//! first answers. `input` excludes the cached tokens, as in the other tools.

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
    let model = text(session, "chatModelTitle").unwrap_or_else(|| UNKNOWN.to_string());
    history
        .iter()
        .enumerate()
        .filter_map(|(position, item)| {
            let tokens = tokens_of(item.pointer("/message/usage")?);
            if tokens.is_empty() {
                return None;
            }
            Some(Call {
                key: format!("{session_id}:{position}"),
                provider_id: UNKNOWN.to_string(),
                model_id: model.clone(),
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

/// `promptTokens` includes the cached tokens, which are counted on their own.
/// `completionTokens` includes the reasoning tokens, which are also shown on their own.
fn tokens_of(usage: &Value) -> TokenCounts {
    let number = |path: &str| {
        let value = usage.pointer(path);
        value.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0).max(0)
    };
    let prompt = number("/promptTokens");
    let cached = number("/promptTokensDetails/cachedTokens");
    TokenCounts {
        input: (prompt - cached).max(0),
        output: number("/completionTokens"),
        cache_read: cached,
        cache_write: number("/promptTokensDetails/cacheWriteTokens"),
        reasoning: number("/completionTokensDetails/reasoningTokens"),
    }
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
                    "promptTokens": 1000,
                    "completionTokens": 200,
                    "promptTokensDetails": {"cachedTokens": 400},
                    "completionTokensDetails": {"reasoningTokens": 50}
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
    fn a_session_without_usage_gives_no_calls() {
        let session = serde_json::json!({"sessionId": "x", "history": [{"message": {"role": "user"}}]});
        assert!(calls_in(&session, "x", "2026-12-31T00:00:00+00:00").is_empty());
    }
}
