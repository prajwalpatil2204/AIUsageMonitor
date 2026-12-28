//! Discovery of provider data locations.
//!
//! Every lookup honours the environment variables the tools themselves use
//! (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `OPENCODE_DATA_DIR`, `OPENCODE_DB`,
//! `XDG_DATA_HOME`, ...) and falls back to the documented default locations for
//! the current operating system. Nothing here writes to provider files: the
//! application only ever *reads* them.
//!
//! All functions are pure with respect to an injected [`PathEnv`], so the whole
//! discovery layer is unit-tested against fake Windows/macOS/Linux layouts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Snapshot of the environment used for path resolution. Injectable so tests
/// can simulate any operating system.
#[derive(Debug, Clone, Default)]
pub struct PathEnv {
    pub vars: HashMap<String, String>,
    pub home: PathBuf,
    pub os: HostOs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostOs {
    Windows,
    MacOs,
    #[default]
    Linux,
}

impl PathEnv {
    /// Captures the real process environment.
    pub fn from_process() -> Self {
        let vars = std::env::vars().collect::<HashMap<_, _>>();
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let os = if cfg!(windows) {
            HostOs::Windows
        } else if cfg!(target_os = "macos") {
            HostOs::MacOs
        } else {
            HostOs::Linux
        };
        PathEnv { vars, home, os }
    }

    pub fn var(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(|s| s.as_str()).filter(|s| !s.trim().is_empty())
    }

    /// Deterministic paths for tests, the doctor command and preview runs.
    pub fn for_test(os: HostOs, home: &str) -> Self {
        PathEnv { vars: HashMap::new(), home: PathBuf::from(home), os }
    }

    /// Adds/overrides a single environment variable.
    pub fn with_var(mut self, key: &str, value: &str) -> Self {
        self.vars.insert(key.to_string(), value.to_string());
        self
    }
}

const LEGACY_DB: &str = "ai-usage-monitor.db";

/// A virus scanner, or an app that is just closing, can hold a file for a moment.
fn rename_patiently(from: &Path, to: &Path) -> std::io::Result<()> {
    for _ in 0..10 {
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    std::fs::rename(from, to)
}

/// Moves a folder. If the new one exists, only what it does not have yet moves.
fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    if !to.exists() {
        return rename_patiently(from, to);
    }
    let mut names = std::fs::read_dir(from)?.map(|e| e.map(|e| e.file_name())).collect::<std::io::Result<Vec<_>>>()?;
    // The database goes last, so an interrupted move continues next time.
    names.sort_by_key(|name| name == LEGACY_DB);
    for name in names.iter().filter(|name| !to.join(name).exists()) {
        rename_patiently(&from.join(name), &to.join(name))?;
    }
    Ok(())
}

/// Expand a leading `~` (or `~/`) using the injected home directory.
pub fn expand_tilde(env: &PathEnv, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return env.home.clone();
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return env.home.join(rest);
    }
    PathBuf::from(trimmed)
}

impl PathEnv {
    /// `%APPDATA%` on Windows, `~/Library/Application Support` on macOS,
    /// `${XDG_CONFIG_HOME:-~/.config}` elsewhere.
    pub fn config_dir(&self) -> PathBuf {
        match self.os {
            HostOs::Windows => self
                .var("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| self.home.join("AppData").join("Roaming")),
            HostOs::MacOs => self.home.join("Library").join("Application Support"),
            HostOs::Linux => self
                .var("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| self.home.join(".config")),
        }
    }

    /// `%LOCALAPPDATA%` on Windows, XDG state dir elsewhere.
    pub fn local_data_dir(&self) -> PathBuf {
        match self.os {
            HostOs::Windows => self
                .var("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| self.home.join("AppData").join("Local")),
            HostOs::MacOs => self.home.join("Library").join("Application Support"),
            HostOs::Linux => self
                .var("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| self.home.join(".local").join("share")),
        }
    }

    /// The application's own data directory (database, logs, backups).
    pub fn app_data_dir(&self) -> PathBuf {
        if let Some(dir) = self.var("AIM_DATA_DIR") {
            return PathBuf::from(dir);
        }
        match self.os {
            HostOs::Windows => self.local_data_dir().join("TokenPulse"),
            HostOs::MacOs => self.home.join("Library").join("Application Support").join("TokenPulse"),
            HostOs::Linux => self.local_data_dir().join("tokenpulse"),
        }
    }

    /// Folder of the versions before the rename to TokenPulse.
    fn legacy_data_dir(&self) -> Option<PathBuf> {
        let ours = self.os == HostOs::Windows && self.var("AIM_DATA_DIR").is_none() && self.var("AIM_CONFIG_DIR").is_none();
        ours.then(|| self.local_data_dir().join("AIUsageMonitor"))
    }

    /// Moves the data of versions before the rename to the current names.
    /// Returns true if there was any. After an error the app must not start: it
    /// would create an empty database, and the old data would stay behind.
    pub fn migrate_legacy_dirs(&self) -> std::io::Result<bool> {
        let Some(old_data) = self.legacy_data_dir() else { return Ok(false) };
        let data = self.app_data_dir();
        let (old_db, new_db) = (data.join(LEGACY_DB), data.join("tokenpulse.db"));
        if new_db.exists() {
            return Ok(false);
        }
        if !old_db.exists() && old_data.join(LEGACY_DB).exists() {
            move_dir(&old_data, &data)?;
        }
        let (old_config, config) = (self.config_dir().join("AIUsageMonitor"), self.app_config_dir());
        if old_config.exists() && !config.exists() {
            let _ = std::fs::rename(old_config, config);
        }
        if !old_db.exists() {
            return Ok(false);
        }
        // The newest data is in the "-wal" file, which SQLite finds by its name.
        // The database goes last, so an interrupted move continues next time.
        for suffix in ["-wal", "-shm", ""] {
            let old = data.join(format!("{LEGACY_DB}{suffix}"));
            if old.exists() {
                rename_patiently(&old, &data.join(format!("tokenpulse.db{suffix}")))?;
            }
        }
        Ok(true)
    }
    /// The application's own config directory.
    pub fn app_config_dir(&self) -> PathBuf {
        if let Some(dir) = self.var("AIM_CONFIG_DIR") {
            return PathBuf::from(dir);
        }
        match self.os {
            HostOs::Windows => self.config_dir().join("TokenPulse"),
            HostOs::MacOs => self.home.join("Library").join("Application Support").join("TokenPulse"),
            HostOs::Linux => self.config_dir().join("tokenpulse"),
        }
    }

    // ---------------------------------------------------------------------
    // Provider locations (read-only for us)
    // ---------------------------------------------------------------------

    /// Claude Code configuration directory: `$CLAUDE_CONFIG_DIR` or `~/.claude`.
    pub fn claude_dir(&self) -> PathBuf {
        match self.var("CLAUDE_CONFIG_DIR") {
            Some(dir) => expand_tilde(self, dir),
            None => self.home.join(".claude"),
        }
    }

    pub fn claude_projects_dir(&self) -> PathBuf {
        self.claude_dir().join("projects")
    }

    /// `~/.claude.json` — Claude Code's own state file (plan/account metadata).
    pub fn claude_state_file(&self) -> PathBuf {
        match self.var("CLAUDE_CONFIG_DIR") {
            Some(dir) => expand_tilde(self, dir).join(".claude.json"),
            None => self.home.join(".claude.json"),
        }
    }

    /// Directory where our optional statusline bridge writes quota readings.
    /// Lives inside *our* data dir — we never write into `~/.claude`.
    pub fn claude_bridge_dir(&self) -> PathBuf {
        self.app_data_dir().join("bridge")
    }

    /// Where a status line set up before the rename still writes its readings.
    pub fn legacy_claude_bridge_dir(&self) -> Option<PathBuf> {
        Some(self.legacy_data_dir()?.join("bridge"))
    }

    /// Codex home: `$CODEX_HOME` or `~/.codex`.
    pub fn codex_dir(&self) -> PathBuf {
        match self.var("CODEX_HOME") {
            Some(dir) => expand_tilde(self, dir),
            None => self.home.join(".codex"),
        }
    }

    pub fn codex_sessions_dir(&self) -> PathBuf {
        self.codex_dir().join("sessions")
    }

    /// OpenCode data directory. The documented default is
    /// `${XDG_DATA_HOME:-~/.local/share}/opencode`, and current builds on
    /// Windows use `%USERPROFILE%\.local\share\opencode`; older builds used
    /// `%APPDATA%\opencode`. All candidates are returned, in priority order.
    pub fn opencode_dirs(&self) -> Vec<PathBuf> {
        let mut dirs_out: Vec<PathBuf> = Vec::new();
        if let Some(dir) = self.var("OPENCODE_DATA_DIR") {
            dirs_out.push(expand_tilde(self, dir));
        }
        dirs_out.push(self.local_data_dir().join("opencode"));
        if self.os == HostOs::Windows {
            dirs_out.push(self.home.join(".local").join("share").join("opencode"));
            dirs_out.push(self.config_dir().join("opencode"));
        } else if self.os == HostOs::MacOs {
            dirs_out.push(self.home.join(".local").join("share").join("opencode"));
        }
        dirs_out.dedup();
        dirs_out
    }

    /// Explicit OpenCode database override (`OPENCODE_DB`), absolute or relative
    /// to the data directory.
    pub fn opencode_db_override(&self, data_dir: &Path) -> Option<PathBuf> {
        let raw = self.var("OPENCODE_DB")?;
        let p = PathBuf::from(raw);
        Some(if p.is_absolute() { p } else { data_dir.join(p) })
    }

    /// Cursor editor data directory.
    pub fn cursor_dirs(&self) -> Vec<PathBuf> {
        let mut out = vec![self.config_dir().join("Cursor")];
        if self.os == HostOs::Windows {
            out.push(self.home.join("AppData").join("Roaming").join("Cursor"));
        } else if self.os == HostOs::MacOs {
            out.push(self.home.join("Library").join("Application Support").join("Cursor"));
        }
        out.dedup();
        out
    }

    /// Windsurf editor + Codeium data directories.
    pub fn windsurf_dirs(&self) -> Vec<PathBuf> {
        let mut out = vec![self.config_dir().join("Windsurf")];
        out.push(self.home.join(".codeium").join("windsurf"));
        if self.os == HostOs::Windows {
            out.push(self.home.join("AppData").join("Roaming").join("Windsurf"));
        }
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_dir_honours_env_override() {
        let env = PathEnv::for_test(HostOs::Linux, "/home/dev");
        assert_eq!(env.claude_dir(), PathBuf::from("/home/dev/.claude"));
        let env = env.with_var("CLAUDE_CONFIG_DIR", "/opt/claude");
        assert_eq!(env.claude_dir(), PathBuf::from("/opt/claude"));
        assert_eq!(env.claude_projects_dir(), PathBuf::from("/opt/claude/projects"));
    }

    #[test]
    fn codex_dir_honours_codex_home() {
        let env = PathEnv::for_test(HostOs::Windows, "C:\\Users\\dev");
        let env2 = env.with_var("CODEX_HOME", "D:\\codex");
        assert_eq!(env2.codex_sessions_dir(), PathBuf::from("D:\\codex").join("sessions"));
    }

    #[test]
    fn opencode_candidates_on_windows() {
        let env = PathEnv::for_test(HostOs::Windows, "C:\\Users\\dev")
            .with_var("APPDATA", "C:\\Users\\dev\\AppData\\Roaming")
            .with_var("LOCALAPPDATA", "C:\\Users\\dev\\AppData\\Local");
        let dirs = env.opencode_dirs();
        assert!(dirs.contains(&PathBuf::from("C:\\Users\\dev\\AppData\\Local").join("opencode")));
        assert!(dirs.contains(&PathBuf::from("C:\\Users\\dev\\AppData\\Roaming").join("opencode")));
    }

    #[test]
    fn opencode_override_wins() {
        let env = PathEnv::for_test(HostOs::Linux, "/home/dev").with_var("OPENCODE_DATA_DIR", "/data/oc");
        assert_eq!(env.opencode_dirs()[0], PathBuf::from("/data/oc"));
        let db_env = env.with_var("OPENCODE_DB", "custom.db");
        assert_eq!(
            db_env.opencode_db_override(Path::new("/data/oc")).unwrap(),
            PathBuf::from("/data/oc").join("custom.db")
        );
    }

    #[test]
    fn app_dirs_are_per_os() {
        let win = PathEnv::for_test(HostOs::Windows, "C:\\Users\\dev")
            .with_var("LOCALAPPDATA", "C:\\Users\\dev\\AppData\\Local");
        assert!(win.app_data_dir().ends_with("TokenPulse"));
        let linux = PathEnv::for_test(HostOs::Linux, "/home/dev");
        assert!(linux.app_data_dir().ends_with("tokenpulse"));
    }

    /// A PC with data in the old folder.
    fn upgraded_pc(root: &Path) -> (PathEnv, PathBuf, PathBuf) {
        let env = PathEnv::for_test(HostOs::Windows, root.to_str().unwrap());
        let (old, new) = (env.local_data_dir().join("AIUsageMonitor"), env.app_data_dir());
        std::fs::create_dir_all(old.join("backups")).unwrap();
        for name in [LEGACY_DB, "ai-usage-monitor.db-wal", "secrets.dpapi"] {
            std::fs::write(old.join(name), name).unwrap();
        }
        (env, old, new)
    }

    fn assert_moved(new: &Path) {
        for (name, content) in [
            ("tokenpulse.db", LEGACY_DB),
            ("tokenpulse.db-wal", "ai-usage-monitor.db-wal"),
            ("secrets.dpapi", "secrets.dpapi"),
        ] {
            assert_eq!(std::fs::read_to_string(new.join(name)).unwrap(), content, "{name}");
        }
        assert!(new.join("backups").is_dir());
        assert!(!new.join(LEGACY_DB).exists());
    }

    #[test]
    fn data_of_the_old_name_moves_once() {
        let dir = tempfile::tempdir().unwrap();
        let (env, old, new) = upgraded_pc(dir.path());
        assert!(env.migrate_legacy_dirs().unwrap());
        assert_moved(&new);
        assert!(!old.exists());

        // An old status line creates its folder again. That is not old data.
        std::fs::create_dir_all(old.join("bridge")).unwrap();
        assert!(!env.migrate_legacy_dirs().unwrap());
        assert_moved(&new);
    }

    #[test]
    fn data_moves_into_an_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (env, _, new) = upgraded_pc(dir.path());
        std::fs::create_dir_all(new.join("bridge")).unwrap();
        assert!(env.migrate_legacy_dirs().unwrap());
        assert_moved(&new);
    }

    #[test]
    fn current_data_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (env, old, new) = upgraded_pc(dir.path());
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("tokenpulse.db"), "current").unwrap();
        assert!(!env.migrate_legacy_dirs().unwrap());
        assert_eq!(std::fs::read_to_string(new.join("tokenpulse.db")).unwrap(), "current");
        assert!(old.join(LEGACY_DB).exists());
    }

    #[test]
    fn new_installs_and_test_folders_have_nothing_to_move() {
        let dir = tempfile::tempdir().unwrap();
        let env = PathEnv::for_test(HostOs::Windows, dir.path().to_str().unwrap());
        assert!(!env.migrate_legacy_dirs().unwrap());
        let (env, old, _) = upgraded_pc(dir.path());
        let env = env.with_var("AIM_DATA_DIR", dir.path().join("test").to_str().unwrap());
        assert!(!env.migrate_legacy_dirs().unwrap());
        assert!(old.join(LEGACY_DB).exists());
    }

    #[test]
    fn tilde_expansion() {
        let env = PathEnv::for_test(HostOs::Linux, "/home/dev");
        assert_eq!(expand_tilde(&env, "~/x/y"), PathBuf::from("/home/dev/x/y"));
        assert_eq!(expand_tilde(&env, "~"), PathBuf::from("/home/dev"));
        assert_eq!(expand_tilde(&env, "/abs"), PathBuf::from("/abs"));
    }
}
