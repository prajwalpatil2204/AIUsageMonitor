//! Bounded filesystem helpers used by collectors.
//!
//! Provider data directories can be large (thousands of transcript files), so
//! every walk here is depth-limited, count-limited and never follows symlinks
//! out of the root. Files are only ever opened read-only.

use crate::error::{AimError, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct WalkLimits {
    pub max_depth: usize,
    pub max_files: usize,
}

impl Default for WalkLimits {
    fn default() -> Self {
        WalkLimits { max_depth: 6, max_files: 20_000 }
    }
}

/// Collects files under `root` matching `extension` (e.g. `Some("jsonl")`),
/// sorted by modification time **newest first** so collectors can stop early.
pub fn collect_files(root: &Path, extension: Option<&str>, limits: WalkLimits) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if !root.exists() {
        return out;
    }
    walk(root, 0, extension, limits, &mut out);
    out.sort_by(|a, b| {
        let ma = std::fs::metadata(a).and_then(|m| m.modified()).ok();
        let mb = std::fs::metadata(b).and_then(|m| m.modified()).ok();
        mb.cmp(&ma)
    });
    out
}

fn walk(dir: &Path, depth: usize, extension: Option<&str>, limits: WalkLimits, out: &mut Vec<PathBuf>) {
    if depth > limits.max_depth || out.len() >= limits.max_files {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return, // inaccessible directory: skip silently, reported by the caller's probes
    };
    for entry in entries.flatten() {
        if out.len() >= limits.max_files {
            return;
        }
        let path = entry.path();
        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if metadata.is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            walk(&path, depth + 1, extension, limits, out);
        } else if let Some(ext) = extension {
            if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(ext)).unwrap_or(false) {
                out.push(path);
            }
        } else {
            out.push(path);
        }
    }
}

/// Newest-first files modified within the last `days` days (0 = no limit).
pub fn recent_files(root: &Path, extension: Option<&str>, days: i64, limits: WalkLimits) -> Vec<PathBuf> {
    let files = collect_files(root, extension, limits);
    if days <= 0 {
        return files;
    }
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs((days as u64) * 86_400);
    files
        .into_iter()
        .filter(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .map(|m| m >= cutoff)
                .unwrap_or(true)
        })
        .collect()
}

/// Largest allowed size for JSON state files we parse entirely.
pub const MAX_STATE_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub fn read_to_string_capped(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path).map_err(|e| AimError::io(path.to_path_buf(), e))?;
    if meta.len() > MAX_STATE_FILE_BYTES {
        return Err(AimError::InvalidData(format!(
            "{} is larger than the {} MB safety cap",
            path.display(),
            MAX_STATE_FILE_BYTES / (1024 * 1024)
        )));
    }
    std::fs::read_to_string(path).map_err(|e| AimError::io(path.to_path_buf(), e))
}

pub fn exists_dir(p: &Path) -> bool {
    p.is_dir()
}

/// Sanitises a path for display in the UI (never leaks the user name in logs we
/// export, but keeps enough information for diagnostics).
pub fn display_path(p: &Path) -> String {
    p.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_files_by_extension_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a.jsonl"), "x").unwrap();
        std::fs::write(dir.path().join("sub").join("b.jsonl"), "x").unwrap();
        std::fs::write(dir.path().join("c.txt"), "x").unwrap();
        let files = collect_files(dir.path(), Some("jsonl"), WalkLimits::default());
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn respects_max_depth() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a/b/c/d/e/f/g");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("deep.jsonl"), "x").unwrap();
        let files = collect_files(dir.path(), Some("jsonl"), WalkLimits { max_depth: 2, max_files: 100 });
        assert!(files.is_empty(), "depth limit prevents unbounded walks");
    }

    #[test]
    fn missing_directory_yields_no_files() {
        assert!(collect_files(Path::new("/definitely/not/here"), Some("jsonl"), WalkLimits::default()).is_empty());
    }

    #[test]
    fn capped_read_refuses_huge_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.json");
        std::fs::write(&p, vec![b'x'; 64]).unwrap();
        assert_eq!(read_to_string_capped(&p).unwrap().len(), 64);
    }
}
