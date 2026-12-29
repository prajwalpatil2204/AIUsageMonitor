//! Qwen Code: the conversations under `~/.qwen/projects/<project>/chats`, with
//! older ones in `archive`. Early versions used `~/.qwen/tmp` instead.
//!
//! Checked against the source of the tool (<https://github.com/QwenLM/qwen-code>,
//! `chatRecordingService.ts`). An answer is a line of type `assistant` with
//! `usageMetadata`. A branch of a conversation copies its lines with their ids.
//!
//! `promptTokenCount` includes the cached tokens. Whether `candidatesTokenCount`
//! includes the thoughts depends on the service that answered, so the output is
//! the total without the prompt, as in the tool's own cost report.

use super::gemini::chat_files;
use super::{count, maker, text, Call, LocalTool, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::json::{parse_kept, Keep};
use crate::providers::common::jsonl::read_jsonl_since;
use crate::types::TokenCounts;
use crate::util_time::normalize_ts;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub static TOOL: LocalTool = LocalTool {
    id: "qwen-code",
    name: "Qwen Code",
    description: "Reads the tokens of each request from the conversations Qwen Code saves on this PC.",
    docs_url: "https://github.com/QwenLM/qwen-code",
    folders,
    files: |folder| chat_files(folder, &["jsonl"]),
    read,
};

const FIELDS: Keep = Keep::Fields(&[
    ("uuid", Keep::All),
    ("sessionId", Keep::All),
    ("timestamp", Keep::All),
    ("type", Keep::All),
    ("cwd", Keep::All),
    ("model", Keep::All),
    ("usageMetadata", Keep::All),
]);

fn folders(env: &PathEnv) -> Vec<PathBuf> {
    let home = env.var("QWEN_HOME").map_or_else(|| env.home.join(".qwen"), |dir| expand_tilde(env, dir));
    let runtime = env.var("QWEN_RUNTIME_DIR").map(|dir| expand_tilde(env, dir));
    runtime.into_iter().chain([home]).flat_map(|root| [root.join("projects"), root.join("tmp")]).collect()
}

fn read(path: &Path, _: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let mut calls = Vec::new();
    read_jsonl_since(path, None, |line| {
        let record = std::str::from_utf8(line).ok().and_then(|line| parse_kept(line, FIELDS).ok());
        calls.extend(record.as_ref().and_then(call));
    })?;
    Ok(calls)
}

fn call(record: &Value) -> Option<Call> {
    if text(record, "type") != Some("assistant") {
        return None;
    }
    let model = text(record, "model").unwrap_or(UNKNOWN);
    Some(Call {
        key: text(record, "uuid")?.into(),
        provider_id: maker(model).into(),
        model_id: model.into(),
        session_id: text(record, "sessionId").unwrap_or(UNKNOWN).into(),
        folder: text(record, "cwd").map(str::to_string),
        timestamp: normalize_ts(text(record, "timestamp")?)?,
        tokens: tokens(record.get("usageMetadata")?),
        ..Default::default()
    })
}

fn tokens(usage: &Value) -> TokenCounts {
    let prompt = count(usage, "promptTokenCount");
    let total = count(usage, "totalTokenCount");
    let cached = count(usage, "cachedContentTokenCount").min(prompt);
    let thoughts = count(usage, "thoughtsTokenCount");
    let output = if prompt > 0 && total > prompt {
        total - prompt
    } else {
        count(usage, "candidatesTokenCount").max(thoughts)
    };
    TokenCounts {
        input: prompt - cached,
        output,
        cache_read: cached,
        cache_write: 0,
        reasoning: thoughts.min(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;
    use serde_json::json;

    #[test]
    fn answers_become_requests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s1.jsonl");
        let line = |kind: &str, id: &str, model: &str| {
            json!({
                "uuid": id, "parentUuid": null, "sessionId": "s1", "timestamp": "2026-12-28T10:00:05.123Z",
                "type": kind, "cwd": "C:\\code\\shop", "model": model, "message": {"parts": [{"text": "secret"}]},
                "usageMetadata": {"promptTokenCount": 1000, "candidatesTokenCount": 70, "thoughtsTokenCount": 20,
                    "cachedContentTokenCount": 600, "totalTokenCount": 1070},
            })
            .to_string()
        };
        let lines = [line("user", "u", "x"), "not json".into(), line("assistant", "a", "coder-model")];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let expected = Call {
            key: "a".into(),
            provider_id: "alibaba".into(),
            model_id: "coder-model".into(),
            session_id: "s1".into(),
            folder: Some("C:\\code\\shop".into()),
            timestamp: "2026-12-28T10:00:05Z".into(),
            tokens: TokenCounts { input: 400, output: 70, cache_read: 600, cache_write: 0, reasoning: 20 },
            ..Default::default()
        };
        assert_eq!(read(&file, None).unwrap(), [expected]);
    }

    #[test]
    fn output_always_includes_the_thoughts() {
        let output = |usage: Value| tokens(&usage).output;
        assert_eq!(output(json!({"promptTokenCount": 10, "candidatesTokenCount": 5, "thoughtsTokenCount": 3, "totalTokenCount": 18})), 8);
        assert_eq!(output(json!({"promptTokenCount": 10, "candidatesTokenCount": 8, "thoughtsTokenCount": 3, "totalTokenCount": 18})), 8);
        assert_eq!(output(json!({"promptTokenCount": 10, "candidatesTokenCount": 8})), 8, "no total");
    }

    #[test]
    fn all_places_are_searched() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Windows, dir.path().to_str().unwrap());
        let home = dir.path().join(".qwen");
        assert_eq!(folders(&env), [home.join("projects"), home.join("tmp")]);
        let env = env.with_var("QWEN_RUNTIME_DIR", "~/run");
        assert_eq!(folders(&env)[0], dir.path().join("run").join("projects"));

        let chats = home.join("projects").join("shop").join("chats");
        std::fs::create_dir_all(chats.join("archive")).unwrap();
        let wanted = [chats.join("a.jsonl"), chats.join("archive").join("b.jsonl")];
        for file in &wanted {
            std::fs::write(file, "").unwrap();
        }
        let mut found = (TOOL.files)(&home.join("projects"));
        found.sort();
        assert_eq!(found, wanted);
    }
}
