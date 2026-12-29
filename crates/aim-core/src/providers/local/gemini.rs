//! Gemini CLI: the conversations under `~/.gemini/tmp/<project>/chats`.
//!
//! Checked against the source of the CLI
//! (<https://github.com/google-gemini/gemini-cli>, `chatRecordingService.ts`).
//! Older versions save a conversation as one JSON text, newer ones as lines: the
//! answers, and changes such as `$set`. An answer is written again when more of
//! it is known, always with the same id. Answers the user took back stay in the
//! file, and they did use tokens.
//!
//! `input` includes the cached tokens. `thoughts` and `tool` (what tools of
//! Google itself added to the prompt) are not part of the other counts.

use super::{count, Call, LocalTool, MAX_JSON_BYTES, UNKNOWN};
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::jsonl::{read_jsonl_since, read_text_bounded};
use crate::types::TokenCounts;
use crate::util_time::normalize_ts;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub static TOOL: LocalTool = LocalTool {
    id: "gemini-cli",
    name: "Gemini CLI",
    description: "Reads the tokens of each request from the conversations Gemini CLI saves on this PC.",
    docs_url: "https://github.com/google-gemini/gemini-cli",
    folders: |env| vec![tmp_folder(env)],
    files: |folder| chat_files(folder, &["json", "jsonl"]),
    read,
};

fn tmp_folder(env: &PathEnv) -> PathBuf {
    let home = env.var("GEMINI_CLI_HOME").map_or_else(|| env.home.clone(), |dir| expand_tilde(env, dir));
    home.join(".gemini").join("tmp")
}

/// The conversations of every project in this folder. The rest of a project's
/// folder, such as the output of tools, is not looked at. Qwen Code, which began
/// as a copy of Gemini CLI, uses the same folders.
pub fn chat_files(folder: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let projects = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let chats: Vec<PathBuf> = projects.map(|project| project.path().join("chats")).collect();
    // One level below are the subagents of a conversation, or older conversations.
    let limits = WalkLimits { max_depth: 1, ..Default::default() };
    let files_in = |chats: &PathBuf| {
        let of_kind = |extension: &&str| collect_files(chats, Some(extension), limits);
        extensions.iter().flat_map(of_kind).collect::<Vec<_>>()
    };
    chats.iter().flat_map(files_in).collect()
}

/// A conversation, one of its messages, or a change to it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Record {
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    id: Option<String>,
    timestamp: Option<String>,
    model: Option<String>,
    tokens: Option<Value>,
    messages: Option<Vec<Record>>,
    #[serde(rename = "$set")]
    set: Option<Box<Record>>,
}

fn read(path: &Path, _: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    let name = path.file_stem().map(|name| name.to_string_lossy().into_owned());
    let mut conversation = Conversation {
        session_id: name.unwrap_or_else(|| UNKNOWN.into()),
        folder: project_folder(path),
        calls: Vec::new(),
    };
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json")) {
        conversation.add(serde_json::from_str(&read_text_bounded(path, MAX_JSON_BYTES)?)?);
    } else {
        read_jsonl_since(path, None, |line| {
            if let Ok(record) = serde_json::from_slice(line) {
                conversation.add(record);
            }
        })?;
    }
    Ok(conversation.calls)
}

/// Next to "chats" the CLI saves which folder the project is.
fn project_folder(path: &Path) -> Option<String> {
    let chats = path.ancestors().find(|folder| folder.ends_with("chats"))?;
    let root = std::fs::read_to_string(chats.with_file_name(".project_root")).ok()?;
    Some(root.trim().to_string()).filter(|root| !root.is_empty())
}

struct Conversation {
    session_id: String,
    folder: Option<String>,
    calls: Vec<Call>,
}

impl Conversation {
    fn add(&mut self, record: Record) {
        if let Some(id) = &record.session_id {
            self.session_id = id.clone();
        }
        self.calls.extend(self.call(&record));
        let changed = record.set.and_then(|set| set.messages);
        for message in record.messages.into_iter().chain(changed).flatten() {
            self.add(message);
        }
    }

    fn call(&self, record: &Record) -> Option<Call> {
        let tokens = record.tokens.as_ref()?;
        let cached = count(tokens, "cached");
        let thoughts = count(tokens, "thoughts");
        let model = record.model.clone().unwrap_or_else(|| UNKNOWN.into());
        Some(Call {
            key: record.id.clone()?,
            provider_id: "google".into(),
            model_id: model,
            session_id: self.session_id.clone(),
            folder: self.folder.clone(),
            timestamp: normalize_ts(record.timestamp.as_deref()?)?,
            tokens: TokenCounts {
                input: (count(tokens, "input") - cached).max(0) + count(tokens, "tool"),
                output: count(tokens, "output") + thoughts,
                cache_read: cached,
                reasoning: thoughts,
                ..Default::default()
            },
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;

    const ANSWER: &str = r#"{"id":"a1","timestamp":"2026-12-28T10:00:05.123Z","type":"gemini","content":"secret","model":"gemini-3-pro",
        "tokens":{"input":1000,"output":50,"cached":600,"thoughts":20,"tool":5,"total":1075}}"#;

    fn chats(home: &Path) -> PathBuf {
        let chats = home.join(".gemini").join("tmp").join("shop").join("chats");
        std::fs::create_dir_all(&chats).unwrap();
        chats
    }

    #[test]
    fn a_conversation_saved_as_one_text() {
        let dir = tempfile::tempdir().unwrap();
        let chats = chats(dir.path());
        std::fs::write(chats.with_file_name(".project_root"), "C:\\code\\shop\n").unwrap();
        let file = chats.join("session-1.json");
        let user = r#"{"id":"u1","timestamp":"2026-12-28T10:00:00Z","type":"user","content":[{"text":"hello"}]}"#;
        let waiting = r#"{"id":"a2","timestamp":"2026-12-28T10:01:00Z","type":"gemini","content":"","tokens":null}"#;
        let messages = [user, ANSWER, waiting].join(",");
        std::fs::write(&file, format!(r#"{{"sessionId":"s1","projectHash":"x","messages":[{messages}]}}"#)).unwrap();
        let expected = Call {
            key: "a1".into(),
            provider_id: "google".into(),
            model_id: "gemini-3-pro".into(),
            session_id: "s1".into(),
            folder: Some("C:\\code\\shop".into()),
            timestamp: "2026-12-28T10:00:05Z".into(),
            tokens: TokenCounts { input: 405, output: 70, cache_read: 600, cache_write: 0, reasoning: 20 },
            ..Default::default()
        };
        assert_eq!(read(&file, None).unwrap(), [expected]);
    }

    #[test]
    fn a_conversation_saved_as_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = chats(dir.path()).join("session-2.jsonl");
        let answer = ANSWER.replace('\n', "");
        let lines = [
            r#"{"sessionId":"s2","projectHash":"x","startTime":"2026-12-28T10:00:00Z","kind":"main"}"#.to_string(),
            answer.replace("1075", "0").replace(r#""output":50"#, r#""output":1"#),
            answer.clone(),
            "not json".into(),
            r#"{"$rewindTo":"a1"}"#.into(),
            format!(r#"{{"$set":{{"lastUpdated":"2026-12-28T10:02:00Z","messages":[{}]}}}}"#, answer.replace("a1", "a3")),
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let calls = read(&file, None).unwrap();
        let found: Vec<_> = calls.iter().map(|c| (c.key.as_str(), c.session_id.as_str(), c.tokens.output)).collect();
        assert_eq!(found, [("a1", "s2", 21), ("a1", "s2", 70), ("a3", "s2", 70)]);
        assert_eq!(calls[0].folder, None);
    }

    #[test]
    fn only_conversations_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Windows, "C:\\Users\\me");
        assert_eq!(tmp_folder(&env), Path::new("C:\\Users\\me").join(".gemini").join("tmp"));
        let env = env.with_var("GEMINI_CLI_HOME", dir.path().to_str().unwrap());
        let chats = chats(dir.path());
        std::fs::create_dir(chats.join("s1")).unwrap();
        let wanted = [chats.join("session-1.json"), chats.join("s1").join("sub.jsonl")];
        for file in wanted.iter().chain(&[chats.join("notes.txt"), chats.with_file_name("logs.json")]) {
            std::fs::write(file, "{}").unwrap();
        }
        assert_eq!((TOOL.files)(&tmp_folder(&env)), wanted);
    }
}
