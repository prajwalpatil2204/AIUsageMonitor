//! Kilo Code: `kilo.db` under `~/.local/share/kilo`, on every system.
//!
//! Kilo is based on OpenCode and saves its answers in the same way (table
//! `message`, checked against <https://github.com/Kilo-Org/kilocode>), so they are
//! read by the same function. Only these rows are used: the totals of a session
//! would count every request again.

use super::{Call, LocalTool};
use crate::db::Database;
use crate::error::Result;
use crate::paths::{expand_tilde, PathEnv};
use crate::providers::common::fsutil::{collect_files, WalkLimits};
use crate::providers::common::json::parse_kept;
use crate::providers::opencode::{parse_message_data, MESSAGE_FIELDS};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub static TOOL: LocalTool = LocalTool {
    id: "kilo-code",
    name: "Kilo Code",
    description: "Reads the tokens of each request from the database Kilo Code keeps on this PC.",
    docs_url: "https://kilo.ai/docs",
    folders,
    files: database_files,
    read,
};

/// `KILO_DB` is the database itself, by its full path or by its name.
fn folders(env: &PathEnv) -> Vec<PathBuf> {
    let data = env.var("XDG_DATA_HOME").map_or_else(|| env.home.join(".local").join("share"), PathBuf::from);
    let default = data.join("kilo");
    let chosen = env.var("KILO_DB").map(|file| default.join(expand_tilde(env, file)));
    chosen.into_iter().chain([default, env.local_data_dir().join("kilo")]).collect()
}

/// Test versions of Kilo have their own database, such as "kilo-dev.db".
fn database_files(folder: &Path) -> Vec<PathBuf> {
    if folder.is_file() {
        return vec![folder.to_path_buf()];
    }
    let mut files = collect_files(folder, Some("db"), WalkLimits { max_depth: 0, ..Default::default() });
    files.retain(|file| file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("kilo")));
    files
}

fn read(path: &Path, since: Option<DateTime<Utc>>) -> Result<Vec<Call>> {
    // An answer that was being written the last time is read again.
    let since_ms = since.map_or(0, |at| at.timestamp_millis() - 5 * 60 * 1000);
    let db = Database::open_read_only(path)?;
    let mut rows = db.connection().prepare(
        "SELECT m.id, m.session_id, m.time_created, m.data, s.directory, s.title, s.time_created
         FROM message m LEFT JOIN session s ON s.id = m.session_id
         WHERE m.time_updated >= ?1",
    )?;
    let calls = rows.query_map([since_ms], |row| {
        let (id, session_id): (String, String) = (row.get(0)?, row.get(1)?);
        let (created, data): (i64, String) = (row.get(2)?, row.get(3)?);
        let session_created: Option<i64> = row.get(6)?;
        let Ok(data) = parse_kept(&data, MESSAGE_FIELDS) else { return Ok(None) };
        // A copied session has copies of the older answers, with new ids.
        let answered = data.pointer("/time/created").and_then(Value::as_i64).unwrap_or(created);
        if session_created.is_some_and(|session| answered < session) {
            return Ok(None);
        }
        let Some(message) = parse_message_data(&data, &id, &session_id, Some(created)) else { return Ok(None) };
        Ok(Some(Call {
            key: id,
            provider_id: message.provider_id,
            model_id: message.model_id,
            session_id,
            title: row.get(5)?,
            folder: row.get(4)?,
            timestamp: message.timestamp,
            tokens: message.tokens,
            cost_usd: message.reported_cost_usd,
        }))
    })?;
    Ok(calls.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HostOs;
    use crate::types::TokenCounts;
    use serde_json::json;

    const START: i64 = 1_798_452_000_000; // 2026-12-28T10:00:00Z

    fn database(path: &Path) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE session (id TEXT, directory TEXT, title TEXT, time_created INTEGER);
             CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
             INSERT INTO session VALUES ('s1', 'C:\\code\\shop', 'Fix it', {START}), ('copy', 'C:\\code\\shop', 'Fix it', {});",
            START + 60_000
        ))
        .unwrap();
        let answer = json!({
            "role": "assistant", "modelID": "claude-sonnet-4.5", "providerID": "kilo", "cost": 0.25,
            "time": {"created": START + 1_000, "completed": START + 5_000},
            "tokens": {"input": 400, "output": 50, "reasoning": 20, "cache": {"read": 600, "write": 10}},
        });
        let question = json!({"role": "user", "time": {"created": START}});
        for (id, session, data) in [("m1", "s1", &question), ("m2", "s1", &answer), ("m3", "copy", &answer)] {
            let row = rusqlite::params![id, session, START + 1_000, START + 5_000, data.to_string()];
            conn.execute("INSERT INTO message VALUES (?1, ?2, ?3, ?4, ?5)", row).unwrap();
        }
    }

    #[test]
    fn answers_become_requests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("kilo.db");
        database(&file);
        let expected = Call {
            key: "m2".into(),
            provider_id: "kilo".into(),
            model_id: "claude-sonnet-4.5".into(),
            session_id: "s1".into(),
            title: Some("Fix it".into()),
            folder: Some("C:\\code\\shop".into()),
            timestamp: "2026-12-28T10:00:05Z".into(),
            tokens: TokenCounts { input: 400, output: 70, cache_read: 600, cache_write: 10, reasoning: 20 },
            cost_usd: Some(0.25),
        };
        assert_eq!(read(&file, None).unwrap(), [expected]);
        let after = DateTime::from_timestamp_millis(START + 60 * 60 * 1000);
        assert!(read(&file, after).unwrap().is_empty(), "only rows changed since then");
    }

    #[test]
    fn the_database_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Windows, dir.path().to_str().unwrap());
        let folder = dir.path().join(".local").join("share").join("kilo");
        assert_eq!(folders(&env)[0], folder);
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["kilo.db", "kilo.db-wal", "other.db"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        assert_eq!(database_files(&folder), [folder.join("kilo.db")]);

        let other = env.with_var("KILO_DB", "other.db");
        assert_eq!(folders(&other)[0], folder.join("other.db"));
        assert_eq!(database_files(&folders(&other)[0]), [folder.join("other.db")]);
    }
}
