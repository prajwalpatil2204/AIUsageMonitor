//! Cline and Roo Code, extensions for VS Code and the editors based on it, and
//! the command line version of Cline.
//!
//! Checked against <https://github.com/cline/cline> and
//! <https://github.com/RooCodeInc/Roo-Code>. The extensions keep a folder per
//! task. `ui_messages.json` in it has an `api_req_started` message for each
//! request, whose text is JSON with the tokens. The command line version saves
//! `<session>.messages.json` with `metrics` for each answer.
//!
//! What the tokens of the input include differs: with Cline's extension they
//! exclude the cached ones. With its command line version they include them, and
//! with Roo Code since version 3.29.5.

use super::{count, maker, text, Call, LocalTool, MAX_JSON_BYTES, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::jsonl::read_text_bounded;
use crate::providers::opencode::normalize_provider_id;
use crate::types::TokenCounts;
use crate::util_time::from_unix_millis;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub static CLINE: LocalTool = LocalTool {
    id: "cline",
    name: "Cline",
    description: "Reads the tokens of each request from the tasks Cline saves on this PC, in the editor or the command line.",
    docs_url: "https://docs.cline.bot",
    folders: cline_folders,
    files: conversation_files,
    read: |path, _| {
        if path.ends_with(TASK_FILE) {
            read_task(path, |_, _| false)
        } else {
            read_cli_session(path)
        }
    },
};

pub static ROO: LocalTool = LocalTool {
    id: "roo-code",
    name: "Roo Code",
    description: "Reads the tokens of each request from the tasks Roo Code saves on this PC.",
    docs_url: "https://docs.roocode.com",
    folders: |env| task_folders(env, "rooveterinaryinc.roo-cline"),
    files: conversation_files,
    read: |path, _| read_task(path, roo_input_has_cache),
};

const TASK_FILE: &str = "ui_messages.json";
const CLI_FILE_END: &str = ".messages.json";
const EDITORS: [&str; 5] = ["Code", "Code - Insiders", "Cursor", "Windsurf", "VSCodium"];

fn task_folders(env: &PathEnv, extension: &str) -> Vec<PathBuf> {
    let settings = env.config_dir();
    let storage = |editor| settings.join(editor).join("User").join("globalStorage").join(extension);
    EDITORS.iter().map(|editor| storage(editor).join("tasks")).collect()
}

fn cline_folders(env: &PathEnv) -> Vec<PathBuf> {
    let default = || env.home.join(".cline").join("data");
    let data = env.var("CLINE_DATA_DIR").map_or_else(default, |dir| expand_tilde(env, dir));
    let mut folders = task_folders(env, "saoudrizwan.claude-dev");
    folders.extend([data.join("tasks"), data.join("sessions")]);
    folders
}

fn conversation_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = collect_files(folder, Some("json"), WalkLimits { max_depth: 1, ..Default::default() });
    files.retain(|file| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        name == TASK_FILE || name.ends_with(CLI_FILE_END)
    });
    files
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct TaskMessage {
    ts: Option<Value>,
    say: Option<String>,
    text: Option<String>,
    partial: Option<bool>,
    model_info: Option<Value>,
}

fn read_task(path: &Path, input_has_cache: fn(i64, &Value) -> bool) -> Result<Vec<Call>> {
    let messages: Vec<TaskMessage> = serde_json::from_str(&read_text_bounded(path, MAX_JSON_BYTES)?)?;
    let session_id = name_of(path.parent());
    let folder = task_folder(path);
    let mut models = None;
    let mut calls = Vec::new();
    for message in messages {
        if message.say.as_deref() != Some("api_req_started") || message.partial == Some(true) {
            continue;
        }
        let Some(at) = message.ts.as_ref().and_then(Value::as_i64) else { continue };
        let Some(timestamp) = from_unix_millis(at) else { continue };
        let Ok(request) = serde_json::from_str::<Value>(message.text.as_deref().unwrap_or_default()) else { continue };
        let info = message.model_info.unwrap_or_default();
        let model = match text(&info, "modelId") {
            Some(model) => model.to_string(),
            None => model_at(models.get_or_insert_with(|| models_of_task(path)), at),
        };
        let input = count(&request, "tokensIn");
        let tokens = TokenCounts {
            input,
            output: count(&request, "tokensOut"),
            cache_read: count(&request, "cacheReads"),
            cache_write: count(&request, "cacheWrites"),
            reasoning: 0,
        };
        calls.push(Call {
            key: format!("{session_id}:{at}"),
            provider_id: text(&info, "providerId").map_or_else(|| maker(&model).into(), normalize_provider_id),
            model_id: model,
            session_id: session_id.clone(),
            folder: folder.clone(),
            timestamp,
            tokens: if input_has_cache(at, &request) { without_cache(tokens) } else { tokens },
            cost_usd: cost(&request),
            ..Default::default()
        });
    }
    Ok(calls)
}

/// Before 2 November 2025, when version 3.29.5 was out, only the services that
/// work like OpenAI's reported the input together with the cached tokens.
fn roo_input_has_cache(at: i64, request: &Value) -> bool {
    at >= 1_762_041_600_000 || text(request, "apiProtocol") == Some("openai")
}

fn without_cache(tokens: TokenCounts) -> TokenCounts {
    TokenCounts { input: (tokens.input - tokens.cache_read - tokens.cache_write).max(0), ..tokens }
}

fn cost(value: &Value) -> Option<f64> {
    value.get("cost").and_then(Value::as_f64).filter(|cost| *cost > 0.0)
}

fn name_of(path: Option<&Path>) -> String {
    path.and_then(Path::file_name).map_or_else(|| UNKNOWN.into(), |name| name.to_string_lossy().into_owned())
}

/// Roo Code saves the folder of a task in a small file next to it.
fn task_folder(path: &Path) -> Option<String> {
    let about = read_text_bounded(&path.with_file_name("history_item.json"), MAX_JSON_BYTES).ok()?;
    let about = parse_kept(&about, Keep::Fields(&[("workspace", Keep::All)])).ok()?;
    text(&about, "workspace").map(str::to_string)
}

/// The models of a task with the time from which they were used. Without
/// `modelInfo` the only trace of a model is what the extension told it itself.
fn models_of_task(path: &Path) -> Vec<(i64, String)> {
    #[derive(Deserialize)]
    struct Sent {
        ts: Option<i64>,
        #[serde(default)]
        content: Value,
    }
    let history = read_text_bounded(&path.with_file_name("api_conversation_history.json"), MAX_JSON_BYTES);
    let sent: Vec<Sent> = history.ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let model_in = |content: &Value| {
        let parts = content.as_array().into_iter().flatten().filter_map(|part| text(part, "text"));
        parts.chain(content.as_str()).filter_map(model_in_details).next_back()
    };
    sent.iter().filter_map(|sent| Some((sent.ts.unwrap_or(0), model_in(&sent.content)?))).collect()
}

fn model_in_details(text: &str) -> Option<String> {
    let (_, details) = text.rsplit_once("<environment_details>")?;
    let (_, model) = details.split_once("<model>")?;
    let (model, _) = model.split_once("</model>")?;
    Some(model.trim().to_string()).filter(|model| !model.is_empty())
}

/// A request is shown in the task just before it is added to the history.
fn model_at(models: &[(i64, String)], at: i64) -> String {
    let found = models.iter().find(|(sent, _)| *sent >= at).or(models.last());
    found.map_or_else(|| UNKNOWN.into(), |(_, model)| model.clone())
}

#[derive(Deserialize)]
struct CliSession {
    messages: Vec<CliMessage>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CliMessage {
    id: Option<String>,
    ts: Option<Value>,
    model_info: Option<Value>,
    metrics: Option<Value>,
}

fn read_cli_session(path: &Path) -> Result<Vec<Call>> {
    const ABOUT: Keep = Keep::Fields(&[
        ("cwd", Keep::All),
        ("workspace_root", Keep::All),
        ("model", Keep::All),
        ("provider", Keep::All),
    ]);
    let session: CliSession = serde_json::from_str(&read_text_bounded(path, MAX_JSON_BYTES)?)?;
    let name = name_of(Some(path));
    let session_id = name.trim_end_matches(CLI_FILE_END);
    let about = read_text_bounded(&path.with_file_name(format!("{session_id}.json")), MAX_JSON_BYTES);
    let about = about.ok().and_then(|text| parse_kept(&text, ABOUT).ok()).unwrap_or_default();
    let folder = text(&about, "workspace_root").or(text(&about, "cwd"));
    let call = |message: &CliMessage| {
        let metrics = message.metrics.as_ref()?;
        let info = message.model_info.clone().unwrap_or_default();
        let model = text(&info, "id").or(text(&about, "model")).unwrap_or(UNKNOWN);
        let provider = text(&info, "provider").or(text(&about, "provider"));
        let at = message.ts.as_ref()?.as_i64()?;
        let id = message.id.clone().unwrap_or_else(|| at.to_string());
        Some(Call {
            key: format!("{session_id}:{id}"),
            provider_id: provider.map_or_else(|| maker(model).into(), normalize_provider_id),
            model_id: model.into(),
            session_id: session_id.into(),
            folder: folder.map(str::to_string),
            timestamp: from_unix_millis(at)?,
            tokens: without_cache(TokenCounts {
                input: count(metrics, "inputTokens"),
                output: count(metrics, "outputTokens"),
                cache_read: count(metrics, "cacheReadTokens"),
                cache_write: count(metrics, "cacheWriteTokens"),
                reasoning: 0,
            }),
            cost_usd: cost(metrics),
            ..Default::default()
        })
    };
    Ok(session.messages.iter().filter_map(call).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;
    use serde_json::json;

    const START: i64 = 1_798_452_000_000; // 2026-12-28T10:00:00Z

    fn write(folder: &Path, name: &str, value: Value) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join(name), value.to_string()).unwrap();
        folder.join(name)
    }

    fn request(at: i64, protocol: &str) -> Value {
        let text = json!({"apiProtocol": protocol, "tokensIn": 1000, "tokensOut": 50, "cacheReads": 600,
            "cacheWrites": 100, "cost": 0.25});
        json!({"ts": at, "type": "say", "say": "api_req_started", "text": text.to_string()})
    }

    #[test]
    fn a_task_of_cline() {
        let dir = tempfile::tempdir().unwrap();
        let mut answered = request(START, "");
        answered["modelInfo"] = json!({"providerId": "openrouter", "modelId": "anthropic/claude-sonnet-4.5", "mode": "act"});
        let mut unfinished = request(START + 1, "");
        unfinished["partial"] = json!(true);
        let waiting = json!({"ts": START + 2, "type": "say", "say": "api_req_started", "text": "{\"request\":\"x\"}"});
        let other = json!({"ts": START + 3, "type": "say", "say": "text", "text": "secret"});
        let file = write(&dir.path().join("t1"), TASK_FILE, json!([other, answered, unfinished, waiting]));
        let calls = (CLINE.read)(&file, None).unwrap();
        let expected = Call {
            key: format!("t1:{START}"),
            provider_id: "openrouter".into(),
            model_id: "anthropic/claude-sonnet-4.5".into(),
            session_id: "t1".into(),
            timestamp: "2026-12-28T10:00:00Z".into(),
            tokens: TokenCounts { input: 1000, output: 50, cache_read: 600, cache_write: 100, reasoning: 0 },
            cost_usd: Some(0.25),
            ..Default::default()
        };
        assert_eq!(calls[0], expected);
        assert_eq!(calls.len(), 2);
        assert!(calls[1].tokens.is_empty(), "a request without an answer yet is skipped later");
    }

    #[test]
    fn a_task_of_roo_code_with_two_models() {
        let dir = tempfile::tempdir().unwrap();
        let task = dir.path().join("t2");
        let details = |model: &str| format!("<environment_details>\n<slug>code</slug>\n<model>{model}</model>\n</environment_details>");
        let history = json!([
            {"role": "user", "ts": START + 10, "content": [{"type": "text", "text": "use <model>x</model>"},
                {"type": "text", "text": details("claude-sonnet-4-5")}]},
            {"role": "assistant", "ts": START + 500, "content": "done"},
            {"role": "user", "ts": START + 1_010, "content": details("gpt-5.5")},
        ]);
        write(&task, "api_conversation_history.json", history);
        write(&task, "history_item.json", json!({"id": "t2", "task": "secret", "workspace": "C:\\code\\shop"}));
        let requests = json!([request(START, "anthropic"), request(START + 1_000, "openai"), request(START + 2_000, "openai")]);
        let calls = (ROO.read)(&write(&task, TASK_FILE, requests), None).unwrap();
        let found: Vec<_> = calls.iter().map(|c| (c.provider_id.as_str(), c.model_id.as_str(), c.tokens.input)).collect();
        assert_eq!(found, [("anthropic", "claude-sonnet-4-5", 300), ("openai", "gpt-5.5", 300), ("openai", "gpt-5.5", 300)]);
        assert_eq!(calls[0].folder.as_deref(), Some("C:\\code\\shop"));
    }

    #[test]
    fn older_versions_of_roo_code_excluded_the_cache_for_claude() {
        let dir = tempfile::tempdir().unwrap();
        let old = 1_750_000_000_000;
        let file = write(&dir.path().join("t3"), TASK_FILE, json!([request(old, "anthropic"), request(old + 1, "openai")]));
        let calls = (ROO.read)(&file, None).unwrap();
        assert_eq!([calls[0].tokens.input, calls[1].tokens.input], [1000, 300]);
        assert_eq!([calls[0].model_id.as_str(), calls[0].provider_id.as_str()], ["unknown", "unknown"]);
    }

    #[test]
    fn a_session_of_the_cline_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("s1");
        write(&folder, "s1.json", json!({"cwd": "C:\\code\\shop", "provider": "anthropic", "model": "claude-opus-4-5"}));
        let metrics = json!({"inputTokens": 1000, "outputTokens": 50, "cacheReadTokens": 600, "cacheWriteTokens": 100});
        let messages = json!({"messages": [
            {"id": "u", "role": "user", "ts": START, "content": [{"type": "text", "text": "secret"}]},
            {"id": "a", "role": "assistant", "ts": START, "metrics": metrics},
            {"id": "b", "role": "assistant", "ts": START, "metrics": metrics, "modelInfo": {"id": "gpt-5.5", "provider": "openai"}},
        ]});
        let calls = (CLINE.read)(&write(&folder, "s1.messages.json", messages), None).unwrap();
        let found: Vec<_> = calls.iter().map(|c| (c.key.as_str(), c.provider_id.as_str(), c.model_id.as_str())).collect();
        assert_eq!(found, [("s1:a", "anthropic", "claude-opus-4-5"), ("s1:b", "openai", "gpt-5.5")]);
        assert_eq!(calls[0].tokens, TokenCounts { input: 300, output: 50, cache_read: 600, cache_write: 100, reasoning: 0 });
        assert_eq!(calls[0].folder.as_deref(), Some("C:\\code\\shop"));
    }

    #[test]
    fn tasks_of_every_editor_and_the_command_line_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Windows, dir.path().to_str().unwrap());
        let folders = cline_folders(&env);
        assert_eq!(folders.len(), 7);
        assert!(folders[0].ends_with("Code/User/globalStorage/saoudrizwan.claude-dev/tasks"));
        assert_eq!(folders[6], dir.path().join(".cline").join("data").join("sessions"));
        let wanted = write(&folders[0].join("t1"), TASK_FILE, json!([]));
        write(&folders[0].join("t1"), "task_metadata.json", json!({}));
        assert_eq!(conversation_files(&folders[0]), [wanted]);
    }
}
