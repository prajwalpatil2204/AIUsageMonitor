//! Pi coding agent token usage from session JSONL files.
//!
//! Pi writes one JSONL file per session under `<agent dir>/sessions`. The
//! agent directory is `~/.pi/agent` unless `PI_CODING_AGENT_DIR` overrides it
//! (the variable Pi itself sets from `--agent-dir`). The format was verified
//! against the Pi source
//! (<https://github.com/badlogic/pi-mono/tree/main/packages/coding-agent>)
//! and the ccusage and tokscale readers:
//!
//! * The first line is a `{"type":"session","id":...,"cwd":...}` header.
//! * A `{"type":"message",...}` entry whose `message.role` is `assistant`
//!   carries `message.provider`, `message.model` and
//!   `message.usage{input, output, cacheRead, cacheWrite, reasoning, cost}`.
//!   `reasoning` is a subset of `output`, and `cost.total` is the US dollar
//!   amount Pi recorded for the call.
//!
//! Forked sessions copy earlier entries with their original `id` and
//! `timestamp`. Entry ids are only random eight-character values, unique
//! inside one session but not across independently created sessions, so the
//! key is the entry id together with its timestamp: a copied entry keeps the
//! same key, while two unrelated sessions cannot collide on the short id alone.

use super::{count, text, Call, LocalTool, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::jsonl::read_jsonl_since;
use crate::providers::opencode::normalize_provider_id;
use crate::types::TokenCounts;
use crate::util_time::normalize_ts;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub static TOOL: LocalTool = LocalTool {
    id: "pi",
    name: "Pi",
    description: "Reads the tokens of each request from the sessions Pi saves on this PC.",
    docs_url: "https://github.com/badlogic/pi-mono/tree/main/packages/coding-agent",
    folders: pi_folders,
    files: pi_files,
    read: read_pi,
};

const USAGE_FIELDS: Keep = Keep::Fields(&[
    ("input", Keep::All),
    ("output", Keep::All),
    ("cacheRead", Keep::All),
    ("cacheWrite", Keep::All),
    ("reasoning", Keep::All),
    ("cost", Keep::Fields(&[("total", Keep::All)])),
]);

/// Fields used from a session header or entry. Message content and tool
/// results are dropped while parsing.
const LINE_FIELDS: Keep = Keep::Fields(&[
    ("type", Keep::All),
    ("id", Keep::All),
    ("timestamp", Keep::All),
    ("cwd", Keep::All),
    (
        "message",
        Keep::Fields(&[
            ("role", Keep::All),
            ("provider", Keep::All),
            ("model", Keep::All),
            ("usage", USAGE_FIELDS),
        ]),
    ),
]);

fn pi_folders(env: &PathEnv) -> Vec<PathBuf> {
    let agent_dir = match env.var("PI_CODING_AGENT_DIR") {
        Some(dir) => expand_tilde(env, dir),
        None => env.home.join(".pi").join("agent"),
    };
    vec![agent_dir.join("sessions")]
}

fn pi_files(folder: &Path) -> Vec<PathBuf> {
    collect_files(folder, Some("jsonl"), WalkLimits::default())
}

fn fallback_session_id(path: &Path) -> String {
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("");
    let id = stem.split_once('_').map_or(stem, |(_, id)| id).trim();
    if id.is_empty() {
        UNKNOWN.to_string()
    } else {
        id.to_string()
    }
}

fn message_tokens(usage: &Value) -> TokenCounts {
    TokenCounts {
        input: count(usage, "input"),
        output: count(usage, "output"),
        cache_read: count(usage, "cacheRead"),
        cache_write: count(usage, "cacheWrite"),
        // Pi reports reasoning as a subset of output, not as extra tokens.
        reasoning: count(usage, "reasoning"),
    }
}

fn recorded_cost(usage: &Value) -> Option<f64> {
    usage
        .pointer("/cost/total")
        .and_then(Value::as_f64)
        .filter(|total| total.is_finite() && *total > 0.0)
}

fn assistant_call(
    entry: &Value,
    session_id: &str,
    folder: Option<&str>,
    line_index: usize,
) -> Option<Call> {
    let message = entry.get("message")?;
    if message.get("role").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    let usage = message.get("usage").filter(|usage| usage.is_object())?;
    let tokens = message_tokens(usage);
    if tokens.is_empty() {
        return None;
    }
    let timestamp = normalize_ts(entry.get("timestamp").and_then(Value::as_str)?)?;
    let model_id = text(message, "model").unwrap_or(UNKNOWN).to_string();
    let provider_id = normalize_provider_id(text(message, "provider").unwrap_or(""));
    let key = match text(entry, "id") {
        Some(id) => format!("message:{id}:{timestamp}"),
        None => format!("message:{session_id}:line:{line_index}:{timestamp}"),
    };
    Some(Call {
        key,
        provider_id,
        model_id,
        session_id: session_id.to_string(),
        folder: folder.map(str::to_string),
        timestamp,
        tokens,
        cost_usd: recorded_cost(usage),
        ..Default::default()
    })
}

fn read_pi(path: &Path, _since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let mut session_id = fallback_session_id(path);
    let mut folder: Option<String> = None;
    let mut calls = Vec::new();
    let mut line_index = 0usize;
    read_jsonl_since(path, None, |line| {
        let index = line_index;
        line_index += 1;
        let Ok(line) = std::str::from_utf8(line) else { return };
        let Ok(entry) = parse_kept(line, LINE_FIELDS) else { return };
        match entry.get("type").and_then(Value::as_str) {
            Some("session") => {
                if let Some(id) = text(&entry, "id") {
                    session_id = id.to_string();
                }
                if let Some(cwd) = text(&entry, "cwd") {
                    folder = Some(cwd.to_string());
                }
            }
            Some("message") => {
                if let Some(call) = assistant_call(&entry, &session_id, folder.as_deref(), index) {
                    calls.push(call);
                }
            }
            _ => {}
        }
    })?;
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;

    fn write_session(root: &Path, relative: &str, lines: &[&str]) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    const HEADER: &str = r#"{"type":"session","version":3,"id":"sess-1","timestamp":"2026-12-04T08:00:00.000Z","cwd":"C:\\code\\shop"}"#;

    #[test]
    fn assistant_usage_splits_cache_and_keeps_reasoning_in_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_session(
            dir.path(),
            "sessions/--C-code-shop--/2026-12-04T08-00-00-000Z_sess-1.jsonl",
            &[
                HEADER,
                r#"{"type":"message","id":"e1","parentId":null,"timestamp":"2026-12-04T08:09:10.500Z","message":{"role":"user","content":[{"type":"text","text":"secret prompt"}]}}"#,
                concat!(
                    r#"{"type":"message","id":"e2","parentId":"e1","timestamp":"2026-12-04T08:09:12Z","message":{"role":"assistant","#,
                    r#""content":[{"type":"text","text":"secret answer"}],"provider":"anthropic","model":"claude-sonnet-4-5","#,
                    r#""usage":{"input":1200,"output":340,"cacheRead":800,"cacheWrite":150,"reasoning":40,"totalTokens":2490,"#,
                    r#""cost":{"input":0.001,"output":0.002,"cacheRead":0.0001,"cacheWrite":0.0002,"total":0.0125}},"timestamp":1796371750000}}"#
                ),
            ],
        );
        let calls = read_pi(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.key, "message:e2:2026-12-04T08:09:12Z");
        assert_eq!(call.provider_id, "anthropic");
        assert_eq!(call.model_id, "claude-sonnet-4-5");
        assert_eq!(call.session_id, "sess-1");
        assert_eq!(call.folder.as_deref(), Some("C:\\code\\shop"));
        assert_eq!(call.timestamp, "2026-12-04T08:09:12Z");
        assert_eq!(
            call.tokens,
            TokenCounts { input: 1200, output: 340, cache_read: 800, cache_write: 150, reasoning: 40 }
        );
        assert_eq!(call.cost_usd, Some(0.0125));
    }

    #[test]
    fn forked_session_copies_keep_the_original_key() {
        let dir = tempfile::tempdir().unwrap();
        let original = write_session(
            dir.path(),
            "sessions/--C-code-shop--/2026-12-04T08-00-00-000Z_orig.jsonl",
            &[
                r#"{"type":"session","id":"orig","timestamp":"2026-12-04T08:00:00Z","cwd":"C:\\code\\shop"}"#,
                r#"{"type":"message","id":"e1","parentId":null,"timestamp":"2026-12-04T08:01:00Z","message":{"role":"assistant","provider":"openai","model":"gpt-6","usage":{"input":100,"output":20,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}}}}"#,
                r#"{"type":"message","id":"e2","parentId":"e1","timestamp":"2026-12-04T08:02:00Z","message":{"role":"assistant","provider":"openai","model":"gpt-6","usage":{"input":200,"output":30,"cacheRead":5,"cacheWrite":0,"cost":{"total":0.25}}}}"#,
            ],
        );
        let fork = write_session(
            dir.path(),
            "sessions/--C-code-shop--/2026-12-04T09-00-00-000Z_fork.jsonl",
            &[
                r#"{"type":"session","id":"fork","parentSession":"C:\\sessions\\orig.jsonl","timestamp":"2026-12-04T09:00:00Z","cwd":"C:\\code\\shop"}"#,
                r#"{"type":"message","id":"e1","parentId":null,"timestamp":"2026-12-04T08:01:00Z","message":{"role":"assistant","provider":"openai","model":"gpt-6","usage":{"input":100,"output":20,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}}}}"#,
                r#"{"type":"message","id":"e3","parentId":"e1","timestamp":"2026-12-04T09:01:00Z","message":{"role":"assistant","provider":"openai","model":"gpt-6","usage":{"input":50,"output":10,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.5}}}}"#,
            ],
        );
        let first = read_pi(&original, None).unwrap();
        let second = read_pi(&fork, None).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(second.len(), 2);
        assert_eq!(first[0].key, "message:e1:2026-12-04T08:01:00Z");
        assert_eq!(first[0].key, second[0].key);
        assert_eq!(second[0].session_id, "fork");
        assert_ne!(first[1].key, second[1].key);
        assert_eq!(second[1].key, "message:e3:2026-12-04T09:01:00Z");
        assert_eq!(first[0].cost_usd, None, "a zero recorded cost is omitted");
        assert_eq!(first[1].cost_usd, Some(0.25));
    }

    #[test]
    fn broken_and_incomplete_entries_are_skipped_with_safe_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_session(
            dir.path(),
            "sessions/--C-code-shop--/2026-12-04T10-00-00-000Z_fallback-id.jsonl",
            &[
                "not json",
                r#"{"type":"message","id":"u1","timestamp":"2026-12-04T10:00:01Z","message":{"role":"user","usage":{"input":100,"output":100}}}"#,
                r#"{"type":"message","id":"no-ts","message":{"role":"assistant","model":"m","usage":{"input":10,"output":1}}}"#,
                r#"{"type":"message","id":"zero","timestamp":"2026-12-04T10:00:02Z","message":{"role":"assistant","model":"m","usage":{"input":0,"output":0,"cost":{"total":1.0}}}}"#,
                r#"{"type":"message","timestamp":"2026-12-04T10:00:03Z","message":{"role":"assistant","content":[{"type":"text","text":"secret"}],"usage":{"input":7,"output":3,"reasoning":1}}}"#,
            ],
        );
        let calls = read_pi(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.session_id, "fallback-id");
        assert_eq!(call.folder, None);
        assert_eq!(call.provider_id, "unknown");
        assert_eq!(call.model_id, "unknown");
        assert_eq!(call.key, "message:fallback-id:line:4:2026-12-04T10:00:03Z");
        assert_eq!(call.tokens, TokenCounts { input: 7, output: 3, reasoning: 1, ..Default::default() });
    }

    #[test]
    fn folders_follow_pi_coding_agent_dir_and_files_find_jsonl() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let env = PathEnv::for_test(HostOs::Windows, home.to_str().unwrap());
        assert_eq!(pi_folders(&env), vec![home.join(".pi").join("agent").join("sessions")]);
        let custom_agent = dir.path().join("custom-agent");
        let env = env.with_var("PI_CODING_AGENT_DIR", custom_agent.to_str().unwrap());
        assert_eq!(pi_folders(&env), vec![custom_agent.join("sessions")]);

        let sessions = custom_agent.join("sessions");
        write_session(
            dir.path(),
            "custom-agent/sessions/--C-code-shop--/2026-12-04T10-00-00-000Z_a.jsonl",
            &[HEADER],
        );
        write_session(
            dir.path(),
            "custom-agent/sessions/--C-code-shop--/2026-12-04T10-00-00-000Z_a.md",
            &["text"],
        );
        assert_eq!(
            pi_files(&sessions),
            vec![sessions.join("--C-code-shop--").join("2026-12-04T10-00-00-000Z_a.jsonl")]
        );
    }
}
