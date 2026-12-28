//! GitHub Copilot CLI token usage from `session-state/<id>/events.jsonl`.
//!
//! Copilot CLI writes one JSON event per line under `$COPILOT_HOME` (default
//! `~/.copilot`). Two kinds of events carry token counts:
//! * `session.usage_record`: one request in `data.usage`. `inputTokens`
//!   includes both cache buckets; `outputTokens` includes reasoning tokens.
//! * `session.shutdown`: cumulative per-model totals in `data.modelMetrics`.
//!
//! Totals written after the first request record would repeat it and are
//! ignored. Older versions of the CLI wrote no such records: there, and for the
//! time before the first record, the increase from one total to the next counts.
//! Credits (`totalNanoAiu`) are not US dollars and are never stored as a cost.

use super::{count, text, Call, LocalTool, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::jsonl::read_jsonl_since;
use crate::types::TokenCounts;
use crate::util_time::{normalize_ts, parse_ts};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const PROVIDER_ID: &str = "github-copilot";

pub static TOOL: LocalTool = LocalTool {
    id: "copilot-cli",
    name: "GitHub Copilot CLI",
    description: "Reads the tokens from the sessions the GitHub Copilot command line tool saves on this PC.",
    docs_url: "https://docs.github.com/copilot/how-tos/copilot-cli",
    folders: copilot_folders,
    files: copilot_files,
    read: read_copilot,
};

/// The parts of an event line that are used. Prompts and other payload fields
/// are dropped while parsing.
const EVENT_FIELDS: Keep = Keep::Fields(&[
    ("type", Keep::All),
    ("id", Keep::All),
    ("timestamp", Keep::All),
    (
        "data",
        Keep::Fields(&[
            (
                "usage",
                Keep::Fields(&[
                    ("model", Keep::All),
                    ("inputTokens", Keep::All),
                    ("outputTokens", Keep::All),
                    ("cacheReadTokens", Keep::All),
                    ("cacheWriteTokens", Keep::All),
                    ("reasoningTokens", Keep::All),
                    (
                        "accounting",
                        Keep::Fields(&[("sourceSessionId", Keep::All), ("sequence", Keep::All)]),
                    ),
                ]),
            ),
            // Model names are dynamic keys, so this block cannot be narrowed further.
            ("modelMetrics", Keep::All),
        ]),
    ),
]);

fn copilot_folders(env: &PathEnv) -> Vec<PathBuf> {
    let root = match env.var("COPILOT_HOME") {
        Some(dir) => expand_tilde(env, dir),
        None => env.home.join(".copilot"),
    };
    vec![root]
}

fn copilot_files(folder: &Path) -> Vec<PathBuf> {
    let session_state = folder.join("session-state");
    let limits = WalkLimits { max_depth: 2, max_files: 20_000 };
    collect_files(&session_state, Some("jsonl"), limits)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("events.jsonl"))
        })
        .filter(|path| {
            path.parent()
                .and_then(Path::parent)
                .is_some_and(|dir| dir == session_state.as_path())
        })
        .collect()
}

/// Tokens as the log writes them: `input_tokens` still includes both cache buckets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RawUsage {
    input_tokens: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    reasoning: i64,
}

impl RawUsage {
    fn from_value(value: &Value) -> Self {
        let get = |field: &str| count(value, field);
        Self {
            input_tokens: get("inputTokens"),
            output: get("outputTokens"),
            cache_read: get("cacheReadTokens"),
            cache_write: get("cacheWriteTokens"),
            reasoning: get("reasoningTokens"),
        }
    }

    fn is_zero(self) -> bool {
        self.input_tokens == 0
            && self.output == 0
            && self.cache_read == 0
            && self.cache_write == 0
            && self.reasoning == 0
    }

    /// Increase from an earlier cumulative snapshot, per bucket.
    fn increase_over(self, earlier: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_sub(earlier.input_tokens),
            output: self.output.saturating_sub(earlier.output),
            cache_read: self.cache_read.saturating_sub(earlier.cache_read),
            cache_write: self.cache_write.saturating_sub(earlier.cache_write),
            reasoning: self.reasoning.saturating_sub(earlier.reasoning),
        }
    }

    /// Keeps the highest value seen so far so a reset snapshot cannot count twice.
    fn raise_to(&mut self, other: Self) {
        self.input_tokens = self.input_tokens.max(other.input_tokens);
        self.output = self.output.max(other.output);
        self.cache_read = self.cache_read.max(other.cache_read);
        self.cache_write = self.cache_write.max(other.cache_write);
        self.reasoning = self.reasoning.max(other.reasoning);
    }

    /// Builds stored counts: `input` without cache, `output` with reasoning.
    fn to_counts(self) -> TokenCounts {
        TokenCounts {
            input: self.input_tokens.saturating_sub(self.cache_read).saturating_sub(self.cache_write),
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            reasoning: self.reasoning,
        }
    }
}

/// One model's cumulative usage inside a `session.shutdown` event.
#[derive(Debug, Clone)]
struct ShutdownSnapshot {
    timestamp: String,
    timestamp_ms: i64,
    event_id: Option<String>,
    model: String,
    raw: RawUsage,
}

fn dir_name(dir: Option<&Path>) -> Option<String> {
    let name = dir?.file_name()?.to_str()?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn usage_record_key(event: &Value, usage: &Value, session_id: &str, line_index: usize) -> String {
    let accounting = usage.get("accounting");
    let source = accounting.and_then(|a| text(a, "sourceSessionId"));
    let sequence = accounting
        .and_then(|a| a.get("sequence"))
        .and_then(Value::as_u64)
        .filter(|sequence| *sequence > 0);
    if let (Some(source), Some(sequence)) = (source, sequence) {
        return format!("usage-record:{source}:{sequence}");
    }
    match text(event, "id") {
        Some(event_id) => format!("usage-record:{session_id}:event:{event_id}"),
        None => format!("usage-record:{session_id}:line:{line_index}"),
    }
}

fn usage_record_call(event: &Value, usage: &Value, session_id: &str, line_index: usize) -> Option<Call> {
    let timestamp = normalize_ts(event.get("timestamp").and_then(Value::as_str)?)?;
    let tokens = RawUsage::from_value(usage).to_counts();
    Some(Call {
        key: usage_record_key(event, usage, session_id, line_index),
        provider_id: PROVIDER_ID.into(),
        model_id: text(usage, "model").unwrap_or(UNKNOWN).to_string(),
        session_id: session_id.into(),
        timestamp,
        tokens,
        ..Default::default()
    })
}

fn shutdown_snapshots(event: &Value) -> Vec<ShutdownSnapshot> {
    let Some(raw_timestamp) = event.get("timestamp").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(timestamp) = normalize_ts(raw_timestamp) else {
        return Vec::new();
    };
    let timestamp_ms = parse_ts(raw_timestamp).map(|at| at.timestamp_millis()).unwrap_or(0);
    let event_id = text(event, "id").map(str::to_string);
    let Some(metrics) = event.pointer("/data/modelMetrics").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut snapshots = Vec::new();
    for (name, metric) in metrics {
        let Some(usage) = metric.get("usage").filter(|usage| usage.is_object()) else {
            continue;
        };
        let raw = RawUsage::from_value(usage);
        if raw.is_zero() {
            continue;
        }
        snapshots.push(ShutdownSnapshot {
            timestamp: timestamp.clone(),
            timestamp_ms,
            event_id: event_id.clone(),
            model: name.clone(),
            raw,
        });
    }
    snapshots
}

fn shutdown_key(session_id: &str, snapshot: &ShutdownSnapshot) -> String {
    if let Some(event_id) = &snapshot.event_id {
        return format!("shutdown:{session_id}:{event_id}:{}", snapshot.model);
    }
    let raw = snapshot.raw;
    format!(
        "shutdown:{session_id}:{}:{}:{}:{}:{}:{}:{}",
        snapshot.timestamp,
        snapshot.model,
        raw.input_tokens,
        raw.output,
        raw.cache_read,
        raw.cache_write,
        raw.reasoning
    )
}

fn shutdown_calls(session_id: &str, mut snapshots: Vec<ShutdownSnapshot>) -> Vec<Call> {
    // A later snapshot normally only grows; ordering by time makes "increase"
    // mean the previous shutdown even if lines were written out of order.
    snapshots.sort_by_key(|snapshot| snapshot.timestamp_ms);
    let mut peaks: BTreeMap<String, RawUsage> = BTreeMap::new();
    let mut calls = Vec::new();
    for snapshot in snapshots {
        let peak = peaks.entry(snapshot.model.clone()).or_default();
        let delta = snapshot.raw.increase_over(*peak);
        peak.raise_to(snapshot.raw);
        if delta.is_zero() {
            continue;
        }
        let tokens = delta.to_counts();
        if tokens.is_empty() {
            continue;
        }
        let key = shutdown_key(session_id, &snapshot);
        calls.push(Call {
            key,
            provider_id: PROVIDER_ID.into(),
            model_id: snapshot.model,
            session_id: session_id.into(),
            timestamp: snapshot.timestamp,
            tokens,
            ..Default::default()
        });
    }
    calls
}

fn read_copilot(path: &Path, _since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let session_id = dir_name(path.parent()).unwrap_or_else(|| UNKNOWN.to_string());
    let mut records: Vec<Call> = Vec::new();
    let mut has_records = false;
    let mut shutdowns: Vec<ShutdownSnapshot> = Vec::new();
    let mut line_index = 0usize;
    read_jsonl_since(path, None, |line| {
        let index = line_index;
        line_index += 1;
        let Ok(line) = std::str::from_utf8(line) else { return };
        let Ok(event) = parse_kept(line, EVENT_FIELDS) else { return };
        match event.get("type").and_then(Value::as_str) {
            // `session.usage_record` is the event name in the CLI's logs.
            Some("session.usage_record") | Some("assistant.usage") => {
                let Some(usage) = event.pointer("/data/usage").filter(|usage| usage.is_object()) else {
                    return;
                };
                let Some(call) = usage_record_call(&event, usage, &session_id, index) else {
                    return;
                };
                has_records = true;
                if !call.tokens.is_empty() {
                    records.push(call);
                }
            }
            Some("session.shutdown") if !has_records => shutdowns.extend(shutdown_snapshots(&event)),
            _ => {}
        }
    })?;
    let mut calls = shutdown_calls(&session_id, shutdowns);
    calls.append(&mut records);
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;

    fn read_events(session: &str, lines: &[&str]) -> Vec<Call> {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("session-state").join(session);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("events.jsonl");
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        read_copilot(&path, None).unwrap()
    }

    #[test]
    fn usage_record_splits_cache_out_of_input_and_keeps_reasoning_in_output() {
        let calls = read_events(
            "sess-1",
            &[concat!(
                r#"{"type":"session.usage_record","id":"ev-1","timestamp":"2026-12-03T05:01:01.000Z","data":{"usage":{"#,
                r#""model":"gpt-6-luna","inputTokens":25422,"outputTokens":306,"cacheReadTokens":9516,"#,
                r#""cacheWriteTokens":15903,"reasoningTokens":269,"#,
                r#""accounting":{"sourceSessionId":"sess-1","sequence":7},"#,
                r#""copilotUsage":{"totalNanoAiu":223633500},"private":"not kept"}}}"#
            )],
        );
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.key, "usage-record:sess-1:7");
        assert_eq!(call.provider_id, "github-copilot");
        assert_eq!(call.model_id, "gpt-6-luna");
        assert_eq!(call.session_id, "sess-1");
        assert_eq!(call.timestamp, "2026-12-03T05:01:01Z");
        assert_eq!(
            call.tokens,
            TokenCounts { input: 3, output: 306, cache_read: 9516, cache_write: 15903, reasoning: 269 }
        );
        assert_eq!(call.cost_usd, None, "credits are not US dollars");
    }

    #[test]
    fn shutdown_usage_counts_the_increase_between_snapshots() {
        let calls = read_events(
            "sess-a",
            &[
                r#"{"type":"session.start","id":"start","timestamp":"2026-01-02T01:20:00Z","data":{"sessionId":"sess-a","prompt":"private"}}"#,
                concat!(
                    r#"{"type":"session.shutdown","id":"shut-1","timestamp":"2026-01-02T01:20:00Z","data":{"modelMetrics":{"claude-sonnet-4-5":{"#,
                    r#""usage":{"inputTokens":100,"outputTokens":50,"cacheReadTokens":10,"cacheWriteTokens":20,"reasoningTokens":5},"#,
                    r#""requests":{"count":1}}},"privatePrompt":"not kept"}}"#
                ),
                concat!(
                    r#"{"type":"session.shutdown","id":"shut-2","timestamp":"2026-01-02T02:20:00Z","data":{"modelMetrics":{"claude-sonnet-4-5":{"#,
                    r#""usage":{"inputTokens":200,"outputTokens":80,"cacheReadTokens":20,"cacheWriteTokens":30,"reasoningTokens":10},"#,
                    r#""requests":{"count":3}}}}}"#
                ),
            ],
        );
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].key, "shutdown:sess-a:shut-1:claude-sonnet-4-5");
        assert_eq!(calls[0].timestamp, "2026-01-02T01:20:00Z");
        assert_eq!(
            calls[0].tokens,
            TokenCounts { input: 70, output: 50, cache_read: 10, cache_write: 20, reasoning: 5 }
        );
        assert_eq!(calls[1].key, "shutdown:sess-a:shut-2:claude-sonnet-4-5");
        assert_eq!(calls[1].timestamp, "2026-01-02T02:20:00Z");
        assert_eq!(
            calls[1].tokens,
            TokenCounts { input: 80, output: 30, cache_read: 10, cache_write: 10, reasoning: 5 }
        );
        assert!(calls.iter().all(|call| call.cost_usd.is_none()));
    }

    #[test]
    fn totals_after_the_first_usage_record_are_ignored() {
        let calls = read_events(
            "sess-b",
            &[
                concat!(
                    r#"{"type":"session.shutdown","id":"before","timestamp":"2026-01-02T01:00:00Z","data":{"modelMetrics":{"#,
                    r#""gpt-6-luna":{"usage":{"inputTokens":999,"outputTokens":999}}}}}"#
                ),
                r#"{"type":"session.usage_record","id":"ev-9","timestamp":"2026-01-02T01:05:00Z","data":{"usage":{"model":"gpt-6-luna","inputTokens":100,"outputTokens":20}}}"#,
                concat!(
                    r#"{"type":"session.shutdown","id":"after","timestamp":"2026-01-02T02:00:00Z","data":{"modelMetrics":{"#,
                    r#""gpt-6-luna":{"usage":{"inputTokens":2000,"outputTokens":2000}}}}}"#
                ),
            ],
        );
        assert_eq!(calls.len(), 2, "the total before it still counts, also when the file is read again");
        assert_eq!(calls[0].key, "shutdown:sess-b:before:gpt-6-luna");
        assert_eq!(calls[1].key, "usage-record:sess-b:event:ev-9");
        assert_eq!(calls[1].tokens, TokenCounts { input: 100, output: 20, ..Default::default() });
    }

    #[test]
    fn repeated_or_reset_shutdown_snapshots_do_not_double_count() {
        let calls = read_events(
            "sess-r",
            &[
                r#"{"type":"session.shutdown","id":"a","timestamp":"2026-01-02T01:00:00Z","data":{"modelMetrics":{"m":{"usage":{"inputTokens":200}}}}}"#,
                r#"{"type":"session.shutdown","id":"b","timestamp":"2026-01-02T02:00:00Z","data":{"modelMetrics":{"m":{"usage":{"inputTokens":100}}}}}"#,
                r#"{"type":"session.shutdown","id":"c","timestamp":"2026-01-02T03:00:00Z","data":{"modelMetrics":{"m":{"usage":{"inputTokens":250}}}}}"#,
            ],
        );
        let totals: Vec<i64> = calls.iter().map(|call| call.tokens.input).collect();
        assert_eq!(totals, vec![200, 50]);
    }

    #[test]
    fn broken_and_incomplete_lines_are_skipped() {
        let calls = read_events(
            "sess-c",
            &[
                "not json",
                r#"{"type":"session.usage_record","timestamp":"2026-01-02T01:20:00Z","data":{"usage":{"inputTokens":10,"outputTokens":5}}}"#,
                r#"{"type":"session.usage_record","id":"no-ts","data":{"usage":{"model":"m","inputTokens":10}}}"#,
                r#"{"type":"session.usage_record","id":"zero","timestamp":"2026-01-02T01:20:01Z","data":{"usage":{"model":"m","inputTokens":0,"outputTokens":0}}}"#,
            ],
        );
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].model_id, "unknown");
        assert_eq!(calls[0].key, "usage-record:sess-c:line:1");
        assert_eq!(calls[0].tokens, TokenCounts { input: 10, output: 5, ..Default::default() });
    }

    #[test]
    fn folders_honour_copilot_home_and_files_find_session_events() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let env = PathEnv::for_test(HostOs::Windows, home.to_str().unwrap());
        assert_eq!(copilot_folders(&env), vec![home.join(".copilot")]);
        let custom = dir.path().join("custom");
        let env = env.with_var("COPILOT_HOME", custom.to_str().unwrap());
        assert_eq!(copilot_folders(&env), vec![custom.clone()]);

        let session = custom.join("session-state").join("abc");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("events.jsonl"), "{}\n").unwrap();
        std::fs::write(session.join("other.jsonl"), "{}\n").unwrap();
        let nested = custom.join("session-state").join("nested").join("deep");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("events.jsonl"), "{}\n").unwrap();
        assert_eq!(copilot_files(&custom), vec![session.join("events.jsonl")]);
    }
}
