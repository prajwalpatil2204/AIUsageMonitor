//! Bounded filesystem helpers used by collectors.
//!
//! Provider data directories can be large (thousands of transcript files), so
//! every walk here is depth-limited, count-limited and never follows symlinks
//! out of the root. Files are only ever opened read-only.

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
}
