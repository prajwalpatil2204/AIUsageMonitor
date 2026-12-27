//! SQLite persistence layer.
//!
//! * WAL journalling, foreign keys on, bounded busy timeout.
//! * Versioned, transaction-safe migrations embedded into the binary
//!   (`src/db/migrations/*.sql`) and recorded in `schema_migrations`.
//! * Online backup + integrity check + restore helpers.
//!
//! The database only ever stores collected *numbers* — never prompts, code or
//! credentials.

pub mod repo;

use crate::error::{AimError, Result};
use crate::util_time::now_utc;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};

/// Embedded migrations, applied in ascending order exactly once.
pub const MIGRATIONS: &[(i64, &str, &str)] = &[
    (1, "init", include_str!("migrations/0001_init.sql")),
    (2, "indexes_rollups", include_str!("migrations/0002_indexes_rollups.sql")),
    (3, "overlay_compact", include_str!("migrations/0003_overlay_compact.sql")),
    (4, "via_tool", include_str!("migrations/0004_via_tool.sql")),
];

pub const LATEST_SCHEMA_VERSION: i64 = 4;

pub struct Database {
    conn: Connection,
    path: Option<PathBuf>,
}

impl Database {
    /// Opens (creating if necessary) the database at `path` and migrates it.
    pub fn open(path: &Path) -> Result<Database> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AimError::io(parent.to_path_buf(), e))?;
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_URI,
        )?;
        let db = Database { conn, path: Some(path.to_path_buf()) };
        db.configure()?;
        db.migrate()?;
        Ok(db)
    }

    /// In-memory database (tests, previews).
    pub fn open_in_memory() -> Result<Database> {
        let conn = Connection::open_in_memory()?;
        let db = Database { conn, path: None };
        db.configure()?;
        db.migrate()?;
        Ok(db)
    }

    /// Opens an existing database read-only. Used by the OpenCode collector for
    /// foreign databases; also handy for diagnostics.
    pub fn open_read_only(path: &Path) -> Result<Database> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(1500))?;
        Ok(Database { conn, path: Some(path.to_path_buf()) })
    }

    fn configure(&self) -> Result<()> {
        // `PRAGMA journal_mode` returns a row, hence the query variant.
        let _mode: String = self.conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        self.conn.execute_batch(
            "PRAGMA foreign_keys=ON;
             PRAGMA synchronous=NORMAL;
             PRAGMA temp_store=MEMORY;
             PRAGMA busy_timeout=5000;
             PRAGMA cache_size=-8000;",
        )?;
        Ok(())
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Applies pending migrations inside a transaction each.
    pub fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 name       TEXT NOT NULL,
                 applied_at TEXT NOT NULL
             );",
        )?;
        let current = self.schema_version()?;
        for (version, name, sql) in MIGRATIONS {
            if *version <= current {
                continue;
            }
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(sql)
                .map_err(|e| AimError::Migration(format!("migration {version} ({name}) failed: {e}")))?;
            tx.execute(
                "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![version, name, now_utc()],
            )?;
            tx.commit()?;
            tracing::info!(version, name, "applied database migration");
        }
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64> {
        let v: Option<i64> = self
            .conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten();
        Ok(v.unwrap_or(0))
    }

    /// Quick integrity check used by diagnostics and before restore.
    pub fn integrity_check(&self) -> Result<String> {
        let res: String = self.conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        Ok(res)
    }

    /// Key/value application settings.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare("SELECT value FROM application_settings WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        if let Some(row) = rows.next()? {
            return Ok(Some(row.get(0)?));
        }
        Ok(None)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO application_settings(key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value, now_utc()],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn.execute("DELETE FROM application_settings WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Consistent online backup to `dest`. Uses SQLite's backup API so the copy
    /// is valid even while the application is running.
    pub fn backup_to(&self, dest: &Path) -> Result<u64> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AimError::io(parent.to_path_buf(), e))?;
        }
        let mut target = Connection::open(dest)?;
        {
            let backup = rusqlite::backup::Backup::new(&self.conn, &mut target)?;
            backup.run_to_completion(256, std::time::Duration::from_millis(5), None)?;
        }
        drop(target);
        let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        self.conn.execute(
            "INSERT INTO backup_log(path, created_at, size_bytes, kind) VALUES (?1, ?2, ?3, 'manual')",
            rusqlite::params![dest.display().to_string(), now_utc(), size as i64],
        )?;
        Ok(size)
    }

    /// Restores the database from a backup file: the backup is validated first,
    /// then copied over the live database atomically via the backup API in the
    /// opposite direction.
    pub fn restore_from(&mut self, backup_path: &Path) -> Result<()> {
        if !backup_path.exists() {
            return Err(AimError::NotFound(format!("backup {}", backup_path.display())));
        }
        let src = Connection::open_with_flags(
            backup_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;
        let check: String = src.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(AimError::InvalidData(format!("backup failed integrity check: {check}")));
        }
        {
            let backup = rusqlite::backup::Backup::new(&src, &mut self.conn)?;
            backup.run_to_completion(256, std::time::Duration::from_millis(5), None)?;
        }
        self.migrate()?;
        Ok(())
    }

    /// Total number of rows in the main data tables (diagnostics).
    pub fn table_counts(&self) -> Result<Vec<(String, i64)>> {
        let tables = [
            "providers",
            "accounts",
            "ai_tools",
            "models",
            "usage_sessions",
            "usage_records",
            "quota_windows",
            "quota_snapshots",
            "reset_history",
            "pricing_history",
            "alert_configurations",
            "notification_history",
            "integration_configurations",
            "sync_history",
            "application_settings",
            "daily_rollups",
        ];
        let mut out = Vec::new();
        for t in tables {
            let c: i64 = self
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap_or(0);
            out.push((t.to_string(), c));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_migrates_to_latest() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
        assert_eq!(db.integrity_check().unwrap(), "ok");
        // every table exists
        for (table, _) in db.table_counts().unwrap() {
            let c: i64 = db
                .connection()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(c, 0);
        }
    }

    #[test]
    fn migrations_are_idempotent() {
        let db = Database::open_in_memory().unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        let applied: i64 = db
            .connection()
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(applied as i64, LATEST_SCHEMA_VERSION);
    }

    #[test]
    fn settings_round_trip() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.get_setting("nope").unwrap(), None);
        db.set_setting("k", "v1").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v1"));
        db.set_setting("k", "v2").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v2"));
        db.delete_setting("k").unwrap();
        assert_eq!(db.get_setting("k").unwrap(), None);
    }

    #[test]
    fn file_database_backs_up_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("aim.db");
        let mut db = Database::open(&db_path).unwrap();
        db.set_setting("marker", "before-backup").unwrap();
        let backup_path = dir.path().join("backup.db");
        let size = db.backup_to(&backup_path).unwrap();
        assert!(size > 0);
        assert!(backup_path.exists());

        db.set_setting("marker", "after-backup").unwrap();
        assert_eq!(db.get_setting("marker").unwrap().as_deref(), Some("after-backup"));

        db.restore_from(&backup_path).unwrap();
        assert_eq!(db.get_setting("marker").unwrap().as_deref(), Some("before-backup"));
        assert_eq!(db.integrity_check().unwrap(), "ok");
    }

    #[test]
    fn opening_a_file_database_twice_preserves_data() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("aim.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.set_setting("persisted", "yes").unwrap();
        }
        let db = Database::open(&db_path).unwrap();
        assert_eq!(db.get_setting("persisted").unwrap().as_deref(), Some("yes"));
        assert_eq!(db.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
    }

    #[test]
    fn migration_3_enables_compact_overlay_and_leaves_other_settings_alone() {
        let sql = include_str!("migrations/0003_overlay_compact.sql");
        let db = Database::open_in_memory().unwrap();
        db.set_setting(
            "app.settings.v1",
            r#"{"overlay":{"compact":false,"showResetTimes":true},"theme":"light"}"#,
        )
        .unwrap();
        db.set_setting("other.key", "keep-me").unwrap();
        db.connection().execute_batch(sql).unwrap();
        let updated = db.get_setting("app.settings.v1").unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_str(&updated).unwrap();
        assert_eq!(v["overlay"]["compact"], serde_json::Value::Bool(true));
        assert_eq!(v["overlay"]["showResetTimes"], serde_json::Value::Bool(true));
        assert_eq!(v["theme"], "light");
        assert_eq!(db.get_setting("other.key").unwrap().as_deref(), Some("keep-me"));

        let invalid = Database::open_in_memory().unwrap();
        invalid.set_setting("app.settings.v1", "{ not json").unwrap();
        invalid.connection().execute_batch(sql).unwrap();
        assert_eq!(invalid.get_setting("app.settings.v1").unwrap().as_deref(), Some("{ not json"));
    }
}
