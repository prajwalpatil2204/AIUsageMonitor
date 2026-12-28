//! Kimi CLI and Kimi Code token usage from `wire.jsonl` session logs.
//!
//! Two on-disk formats are read, verified against the Kimi Code source
//! (<https://github.com/MoonshotAI/kimi-code>) and the ccusage and tokscale
//! readers:
//!
//! * Legacy Kimi CLI: `<sessions>/<group>/<session>/wire.jsonl`. Each
//!   `StatusUpdate` message carries `payload.token_usage` in snake_case with
//!   `input_other`, `output`, `input_cache_read` and `input_cache_creation`;
//!   the envelope `timestamp` is Unix seconds. The legacy log saves no model.
//! * Kimi Code: `<sessions>/<workspace>/<session>/agents/<agent>/wire.jsonl`.
//!   `usage.record` lines carry the same four buckets in camelCase and a model,
//!   with `time` in Unix milliseconds. Only `usageScope: "turn"` records are
//!   per-request; `session` records are running totals and must not be summed.
//!
//! Kimi's buckets are already separate: `input_other` excludes both cache
//! buckets, and the wire format reports no reasoning tokens of its own.

use super::{count, text, Call, LocalTool, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::jsonl::read_jsonl_since;
use crate::types::TokenCounts;
use crate::util_time::from_unix_millis;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

const PROVIDER_ID: &str = "moonshot";
const WIRE_FILE: &str = "wire.jsonl";

pub static TOOL: LocalTool = LocalTool {
    id: "kimi",
    name: "Kimi Code",
    description: "Reads the tokens of each request from the sessions Kimi Code and Kimi CLI save on this PC.",
    docs_url: "https://github.com/MoonshotAI/kimi-code",
    folders: kimi_folders,
    files: kimi_files,
    read: read_kimi,
};

/// Fields used from either wire format. Prompts, tool output and message
/// content are dropped while parsing.
const LINE_FIELDS: Keep = Keep::Fields(&[
    ("type", Keep::All),
    ("timestamp", Keep::All),
    ("time", Keep::All),
    ("model", Keep::All),
    ("usageScope", Keep::All),
    ("agentId", Keep::All),
    (
        "usage",
        Keep::Fields(&[
            ("inputOther", Keep::All),
            ("output", Keep::All),
            ("inputCacheRead", Keep::All),
            ("inputCacheCreation", Keep::All),
        ]),
    ),
    (
        "message",
        Keep::Fields(&[
            ("type", Keep::All),
            (
                "payload",
                Keep::Fields(&[
                    ("message_id", Keep::All),
                    (
                        "token_usage",
                        Keep::Fields(&[
                            ("input_other", Keep::All),
                            ("output", Keep::All),
                            ("input_cache_read", Keep::All),
                            ("input_cache_creation", Keep::All),
                        ]),
                    ),
                ]),
            ),
        ]),
    ),
]);

fn kimi_folders(env: &PathEnv) -> Vec<PathBuf> {
    let mut folders = vec![env.home.join(".kimi").join("sessions")];
    let code_root = match env.var("KIMI_CODE_HOME") {
        Some(dir) => expand_tilde(env, dir),
        None => env.home.join(".kimi-code"),
    };
    let code_sessions = code_root.join("sessions");
    if !folders.contains(&code_sessions) {
        folders.push(code_sessions);
    }
    folders
}

fn relative_parts(root: &Path, file: &Path) -> Option<Vec<String>> {
    let relative = file.strip_prefix(root).ok()?;
    Some(
        relative
            .components()
            .filter_map(|component| match component {
                Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect(),
    )
}

/// Both layouts end in `wire.jsonl`; the new one adds `agents/<agent>` under
/// the session folder.
fn supported_layout(parts: &[String]) -> bool {
    let is_wire = parts
        .last()
        .is_some_and(|name| name.eq_ignore_ascii_case(WIRE_FILE));
    if !is_wire {
        return false;
    }
    match parts.len() {
        3 => true,
        5 => parts[2].eq_ignore_ascii_case("agents"),
        _ => false,
    }
}

fn kimi_files(folder: &Path) -> Vec<PathBuf> {
    collect_files(folder, Some("jsonl"), WalkLimits::default())
        .into_iter()
        .filter(|path| relative_parts(folder, path).is_some_and(|parts| supported_layout(&parts)))
        .collect()
}

/// What a wire file's path says about its session.
#[derive(Debug, Clone)]
struct WirePath {
    session_id: String,
    new_layout: bool,
    own_agent: Option<String>,
    file_key: String,
}

fn unix_millis_from_seconds(value: Option<&Value>) -> Option<i64> {
    let seconds = value?.as_f64()?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    let millis = (seconds * 1000.0).trunc();
    if !(0.0..=i64::MAX as f64).contains(&millis) {
        return None;
    }
    let millis = millis as i64;
    (millis > 0).then_some(millis)
}

fn tail_key(file: &Path, count: usize) -> String {
    let mut names: Vec<String> = file
        .ancestors()
        .filter_map(|path| path.file_name())
        .take(count)
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    names.reverse();
    names.join("/")
}

fn session_name(dir: &Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

fn wire_path(file: &Path) -> Option<WirePath> {
    let name = file.file_name()?.to_str()?;
    if !name.eq_ignore_ascii_case(WIRE_FILE) {
        return None;
    }
    // The reader only receives the file, so recover the sessions root as the
    // outermost ancestor named `sessions` whose relative layout is valid. That
    // keeps folders named `agents` or `sessions` from shifting the session id.
    let mut root_parts: Option<Vec<String>> = None;
    let mut ancestor = file.parent();
    while let Some(dir) = ancestor {
        let named_sessions = dir
            .file_name()
            .and_then(|part| part.to_str())
            .is_some_and(|part| part.eq_ignore_ascii_case("sessions"));
        if named_sessions {
            if let Some(parts) = relative_parts(dir, file).filter(|parts| supported_layout(parts)) {
                root_parts = Some(parts);
            }
        }
        ancestor = dir.parent();
    }
    if let Some(parts) = root_parts {
        let new_layout = parts.len() == 5;
        let session_id = parts
            .get(1)
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| UNKNOWN.to_string());
        let own_agent = new_layout.then(|| parts[3].clone());
        return Some(WirePath { session_id, new_layout, own_agent, file_key: parts.join("/") });
    }
    // Fallback for a copy read outside any `sessions` folder.
    let parent = file.parent()?;
    let parent_name = parent.file_name()?.to_string_lossy().into_owned();
    let grandparent = parent.parent()?;
    let grandparent_name = grandparent.file_name()?.to_string_lossy().into_owned();
    let new_layout = grandparent_name.eq_ignore_ascii_case("agents");
    let session_dir = if new_layout { grandparent.parent()? } else { parent };
    let session_id = session_name(session_dir);
    let own_agent = new_layout.then_some(parent_name);
    let file_key = tail_key(file, if new_layout { 5 } else { 3 });
    Some(WirePath { session_id, new_layout, own_agent, file_key })
}

fn kimi_model(value: Option<&str>) -> String {
    let trimmed = value.map(str::trim).unwrap_or("");
    let stripped = trimmed.strip_prefix("kimi-code/").unwrap_or(trimmed).trim();
    let symbolic = stripped.len() >= 4 && stripped.starts_with("__") && stripped.ends_with("__");
    if stripped.is_empty() || symbolic {
        UNKNOWN.to_string()
    } else {
        stripped.to_string()
    }
}

fn usage_record_call(event: &Value, layout: &WirePath, line_index: usize) -> Option<Call> {
    // `session` records are running totals; only `turn` records are requests.
    if event.get("usageScope").and_then(Value::as_str) != Some("turn") {
        return None;
    }
    if layout.new_layout {
        let own_agent = layout.own_agent.as_deref();
        let agent = text(event, "agentId");
        if let (Some(agent), Some(own_agent)) = (agent, own_agent) {
            if !agent.eq_ignore_ascii_case(own_agent) {
                return None;
            }
        }
    }
    let usage = event.get("usage").filter(|usage| usage.is_object())?;
    let tokens = TokenCounts {
        input: count(usage, "inputOther"),
        output: count(usage, "output"),
        cache_read: count(usage, "inputCacheRead"),
        cache_write: count(usage, "inputCacheCreation"),
        reasoning: 0,
    };
    if tokens.is_empty() {
        return None;
    }
    let timestamp_ms = event.get("time").and_then(Value::as_i64).filter(|ms| *ms > 0)?;
    let timestamp = from_unix_millis(timestamp_ms)?;
    Some(Call {
        key: format!("usage-record:{}:line:{}", layout.file_key, line_index),
        provider_id: PROVIDER_ID.into(),
        model_id: kimi_model(event.get("model").and_then(Value::as_str)),
        session_id: layout.session_id.clone(),
        timestamp,
        tokens,
        ..Default::default()
    })
}

fn status_update_call(event: &Value, layout: &WirePath, line_index: usize) -> Option<Call> {
    let message = event.get("message")?;
    if message.get("type").and_then(Value::as_str) != Some("StatusUpdate") {
        return None;
    }
    let payload = message.get("payload")?;
    let usage = payload.get("token_usage").filter(|usage| usage.is_object())?;
    let tokens = TokenCounts {
        input: count(usage, "input_other"),
        output: count(usage, "output"),
        cache_read: count(usage, "input_cache_read"),
        cache_write: count(usage, "input_cache_creation"),
        reasoning: 0,
    };
    if tokens.is_empty() {
        return None;
    }
    let timestamp_ms = unix_millis_from_seconds(event.get("timestamp"))?;
    let timestamp = from_unix_millis(timestamp_ms)?;
    let key = match text(payload, "message_id") {
        Some(id) => format!("status:{}:msg:{}", layout.session_id, id),
        None => format!("status:{}:line:{}", layout.file_key, line_index),
    };
    Some(Call {
        key,
        provider_id: PROVIDER_ID.into(),
        // The legacy wire format saves no model name.
        model_id: UNKNOWN.to_string(),
        session_id: layout.session_id.clone(),
        timestamp,
        tokens,
        ..Default::default()
    })
}

fn read_kimi(path: &Path, _since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let Some(layout) = wire_path(path) else {
        return Ok(Vec::new());
    };
    let mut calls = Vec::new();
    let mut line_index = 0usize;
    read_jsonl_since(path, None, |line| {
        let index = line_index;
        line_index += 1;
        let Ok(line) = std::str::from_utf8(line) else { return };
        let Ok(event) = parse_kept(line, LINE_FIELDS) else { return };
        let call = if event.get("type").and_then(Value::as_str) == Some("usage.record") {
            usage_record_call(&event, &layout, index)
        } else {
            status_update_call(&event, &layout, index)
        };
        if let Some(call) = call {
            calls.push(call);
        }
    })?;
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;

    const LEGACY_ONE: &str = r#"{"timestamp": 1770983426.420942, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 1562, "output": 2463, "input_cache_read": 4864, "input_cache_creation": 17}, "message_id": "chatcmpl-xxx"}}}"#;
    const LEGACY_PROGRESS: &str = r#"{"timestamp": 1770983410.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 100, "output": 10, "input_cache_read": 0, "input_cache_creation": 0}, "message_id": "msg-progressive"}}}"#;
    const LEGACY_PROGRESS_LATER: &str = r#"{"timestamp": 1770983420.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 120, "output": 30, "input_cache_read": 5, "input_cache_creation": 0}, "message_id": "msg-progressive"}}}"#;

    fn write_wire(root: &Path, relative: &str, lines: &[&str]) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    #[test]
    fn legacy_status_update_keeps_separate_buckets_and_has_no_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_wire(
            dir.path(),
            "sessions/group-1/session-a/wire.jsonl",
            &[
                r#"{"type": "metadata", "protocol_version": "1.3"}"#,
                r#"{"timestamp": 1770983400.0, "message": {"type": "TurnBegin", "payload": {"user_input": "secret prompt"}}}"#,
                LEGACY_ONE,
            ],
        );
        let calls = read_kimi(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.key, "status:session-a:msg:chatcmpl-xxx");
        assert_eq!(call.provider_id, "moonshot");
        assert_eq!(call.model_id, "unknown");
        assert_eq!(call.session_id, "session-a");
        assert_eq!(call.timestamp, from_unix_millis(1_770_983_426_420).unwrap());
        assert_eq!(
            call.tokens,
            TokenCounts { input: 1562, output: 2463, cache_read: 4864, cache_write: 17, reasoning: 0 }
        );
        assert_eq!(call.cost_usd, None);
    }

    #[test]
    fn legacy_progressive_updates_share_a_key_and_missing_ids_stay_separate() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_wire(
            dir.path(),
            "sessions/group-1/session-b/wire.jsonl",
            &[
                LEGACY_PROGRESS,
                LEGACY_PROGRESS_LATER,
                r#"{"timestamp": 1770983430.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 30, "output": 3, "input_cache_read": 0, "input_cache_creation": 0}}}}"#,
                r#"{"timestamp": 1770983440.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 40, "output": 4, "input_cache_read": 0, "input_cache_creation": 0}}}}"#,
            ],
        );
        let calls = read_kimi(&path, None).unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].key, "status:session-b:msg:msg-progressive");
        assert_eq!(calls[1].key, calls[0].key);
        assert_eq!(calls[1].tokens.input, 120);
        assert_eq!(calls[1].tokens.cache_read, 5);
        assert_ne!(calls[2].key, calls[3].key);
        assert_eq!(calls[2].key, "status:group-1/session-b/wire.jsonl:line:2");
        assert_eq!(calls[3].key, "status:group-1/session-b/wire.jsonl:line:3");
    }

    #[test]
    fn new_usage_records_count_only_turn_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_wire(
            dir.path(),
            "sessions/ws/session-c/agents/main/wire.jsonl",
            &[
                r#"{"type":"usage.record","model":"kimi-code/kimi-for-coding","usageScope":"session","time":1780319377000,"usage":{"inputOther":999,"output":999,"inputCacheRead":0,"inputCacheCreation":0}}"#,
                r#"{"type":"usage.record","model":"kimi-code/kimi-for-coding","usageScope":"turn","time":1780319377014,"usage":{"inputOther":5102,"output":172,"inputCacheRead":13312,"inputCacheCreation":3}}"#,
                r#"{"type":"usage.record","model":"kimi-code/kimi-for-coding","time":1780319377020,"usage":{"inputOther":50,"output":50}}"#,
                r#"{"type":"usage.record","agentId":"other","model":"kimi-k2","usageScope":"turn","time":1780319377030,"usage":{"inputOther":70,"output":70}}"#,
                r#"{"type":"usage.record","agentId":"main","model":"kimi-k2","usageScope":"turn","time":1780319377030,"usage":{"inputOther":80,"output":0}}"#,
                r#"{"type":"usage.record","model":"kimi-code/__kimi_env_model__","usageScope":"turn","time":1780319377040,"usage":{"inputOther":1,"output":1}}"#,
                r#"{"type":"usage.record","model":"kimi-k2","usageScope":"turn","time":1780319377050,"usage":{"inputOther":0,"output":0,"inputCacheRead":0,"inputCacheCreation":0}}"#,
            ],
        );
        let calls = read_kimi(&path, None).unwrap();
        assert_eq!(calls.len(), 3);
        let first = &calls[0];
        assert_eq!(first.key, "usage-record:ws/session-c/agents/main/wire.jsonl:line:1");
        assert_eq!(first.provider_id, "moonshot");
        assert_eq!(first.model_id, "kimi-for-coding");
        assert_eq!(first.session_id, "session-c");
        assert_eq!(first.timestamp, from_unix_millis(1_780_319_377_014).unwrap());
        assert_eq!(
            first.tokens,
            TokenCounts { input: 5102, output: 172, cache_read: 13312, cache_write: 3, reasoning: 0 }
        );
        assert_eq!(calls[1].model_id, "kimi-k2");
        assert_eq!(calls[1].tokens.input, 80);
        assert_eq!(calls[2].model_id, "unknown");
        assert_eq!(calls[2].key, "usage-record:ws/session-c/agents/main/wire.jsonl:line:5");
    }

    #[test]
    fn broken_and_timestampless_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_wire(
            dir.path(),
            "sessions/group-1/session-d/wire.jsonl",
            &[
                "not json",
                r#"{"timestamp": -1.5, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 10, "output": 1}, "message_id": "neg"}}}"#,
                r#"{"message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 10, "output": 1}, "message_id": "no-ts"}}}"#,
                r#"{"timestamp": 1770983426.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 0, "output": 0}, "message_id": "zero"}}}"#,
                r#"{"type":"usage.record","model":"kimi-k2","usageScope":"turn","time":-5,"usage":{"inputOther":10,"output":1}}"#,
                r#"{"timestamp": 1770983426.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 9, "output": 2}, "message_id": "ok"}}}"#,
            ],
        );
        let calls = read_kimi(&path, None).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].key, "status:session-d:msg:ok");
        assert_eq!(calls[0].tokens, TokenCounts { input: 9, output: 2, ..Default::default() });
    }

    #[test]
    fn session_ids_survive_folders_named_agents_or_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = write_wire(dir.path(), "sessions/agents/task/wire.jsonl", &[LEGACY_ONE]);
        let nested = write_wire(dir.path(), "sessions/ws/sessions/agents/worker/wire.jsonl", &[LEGACY_ONE]);
        let legacy_calls = read_kimi(&legacy, None).unwrap();
        let nested_calls = read_kimi(&nested, None).unwrap();
        assert_eq!(legacy_calls[0].session_id, "task");
        assert_eq!(nested_calls[0].session_id, "sessions");
    }

    #[test]
    fn files_find_both_layouts_and_folders_honour_kimi_home() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        write_wire(
            dir.path(),
            "sessions/group/session-old/wire.jsonl",
            &[LEGACY_ONE],
        );
        write_wire(
            dir.path(),
            "sessions/ws/session-new/agents/main/wire.jsonl",
            &[r#"{"type":"usage.record","model":"kimi-k2","usageScope":"turn","time":1780319377014,"usage":{"inputOther":1,"output":1}}"#],
        );
        write_wire(
            dir.path(),
            "sessions/ws/session-new/agents/main/other.jsonl",
            &["{}"],
        );
        write_wire(
            dir.path(),
            "sessions/ws/session-wrong/agents/wire.jsonl",
            &[LEGACY_ONE],
        );
        let mut found = kimi_files(&sessions);
        found.sort();
        let expected = {
            let mut paths = vec![
                sessions.join("group").join("session-old").join("wire.jsonl"),
                sessions.join("ws").join("session-new").join("agents").join("main").join("wire.jsonl"),
            ];
            paths.sort();
            paths
        };
        assert_eq!(found, expected);

        let home = dir.path().join("home");
        let env = PathEnv::for_test(HostOs::Windows, home.to_str().unwrap());
        assert_eq!(
            kimi_folders(&env),
            vec![home.join(".kimi").join("sessions"), home.join(".kimi-code").join("sessions")]
        );
        let custom_root = dir.path().join("custom");
        let env = env.with_var("KIMI_CODE_HOME", custom_root.to_str().unwrap());
        assert_eq!(
            kimi_folders(&env),
            vec![home.join(".kimi").join("sessions"), custom_root.join("sessions")]
        );
    }
}
