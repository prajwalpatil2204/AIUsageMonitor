//! Incremental, crash-tolerant JSONL reading.
//!
//! Provider tools append to log files while we read them, so this reader:
//! * resumes from the byte offset recorded on the previous run,
//! * never processes a partially written trailing line (it is left for the next
//!   run, cursor stops before it),
//! * detects truncation/rotation (file shrank or mtime changed backwards) and
//!   restarts from 0,
//! * tolerates malformed lines by skipping them instead of failing the whole
//!   collection run.

use crate::error::{AimError, Result};
use crate::types::FileCursor;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Hard cap for a single line; larger lines are skipped rather than buffered.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap for how much of one file we read per collection pass, keeping
/// memory bounded even on huge transcripts.
pub const MAX_BYTES_PER_PASS: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct JsonlLine {
    pub line: String,
    /// 1-based line number within the file (for diagnostics).
    pub number: u64,
}

#[derive(Debug, Default)]
pub struct JsonlReadResult {
    pub lines: Vec<JsonlLine>,
    pub cursor: Option<FileCursor>,
    pub skipped_malformed: usize,
    pub bytes_read: u64,
}

/// Reads complete lines from `path` starting at the stored cursor (if any).
pub fn read_jsonl_since(path: &Path, previous: Option<&FileCursor>) -> Result<JsonlReadResult> {
    let meta = std::fs::metadata(path).map_err(|e| AimError::io(path.to_path_buf(), e))?;
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);

    let mut start = previous.map(|c| c.offset).unwrap_or(0);
    // Rotation / truncation: start over.
    if start > size {
        start = 0;
    }
    if let Some(prev) = previous {
        if let (Some(old_m), Some(new_m)) = (prev.mtime_ms, mtime_ms) {
            if new_m < old_m {
                start = 0;
            }
        }
    }
    if start == size {
        return Ok(JsonlReadResult {
            lines: Vec::new(),
            cursor: Some(FileCursor {
                path: path.display().to_string(),
                offset: size,
                size,
                mtime_ms,
            }),
            skipped_malformed: 0,
            bytes_read: 0,
        });
    }

    let mut file = std::fs::File::open(path).map_err(|e| AimError::io(path.to_path_buf(), e))?;
    file.seek(SeekFrom::Start(start)).map_err(|e| AimError::io(path.to_path_buf(), e))?;

    let to_read = (size - start).min(MAX_BYTES_PER_PASS);
    let mut buf = vec![0u8; to_read as usize];
    let mut read_total = 0usize;
    while read_total < buf.len() {
        let n = file.read(&mut buf[read_total..]).map_err(|e| AimError::io(path.to_path_buf(), e))?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);

    // Keep only complete lines: everything up to the last '\n'.
    let last_newline = buf.iter().rposition(|b| *b == b'\n');
    let (complete, consumed) = match last_newline {
        Some(idx) => (&buf[..idx], idx as u64 + 1),
        None => (&buf[..0], 0u64),
    };

    let text = String::from_utf8_lossy(complete);
    let mut lines = Vec::new();
    let mut skipped = 0usize;
    let base_line = count_lines_before(path, start);
    for (i, raw) in text.split('\n').enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        if line.len() > MAX_LINE_BYTES {
            skipped += 1;
            continue;
        }
        lines.push(JsonlLine { line: line.to_string(), number: base_line + i as u64 + 1 });
    }

    Ok(JsonlReadResult {
        lines,
        cursor: Some(FileCursor {
            path: path.display().to_string(),
            offset: start + consumed,
            size,
            mtime_ms,
        }),
        skipped_malformed: skipped,
        bytes_read: consumed,
    })
}

/// Reads a whole file (bounded), used for small state files such as
/// `~/.claude.json`.
pub fn read_text_bounded(path: &Path, max_bytes: u64) -> Result<String> {
    let meta = std::fs::metadata(path).map_err(|e| AimError::io(path.to_path_buf(), e))?;
    let size = meta.len().min(max_bytes);
    let mut file = std::fs::File::open(path).map_err(|e| AimError::io(path.to_path_buf(), e))?;
    let mut buf = vec![0u8; size as usize];
    let mut read_total = 0usize;
    while read_total < buf.len() {
        let n = file.read(&mut buf[read_total..]).map_err(|e| AimError::io(path.to_path_buf(), e))?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn count_lines_before(path: &Path, offset: u64) -> u64 {
    if offset == 0 {
        return 0;
    }
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return 0,
    };
    let mut buf = vec![0u8; offset.min(MAX_BYTES_PER_PASS) as usize];
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => break,
        }
    }
    buf[..total].iter().filter(|b| **b == b'\n').count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_all_complete_lines_and_advances_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n{\"a\":2}\n").unwrap();
        let r = read_jsonl_since(&p, None).unwrap();
        assert_eq!(r.lines.len(), 2);
        assert_eq!(r.lines[0].line, "{\"a\":1}");
        assert_eq!(r.cursor.unwrap().offset, 16);
    }

    #[test]
    fn resumes_from_cursor_without_reprocessing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n").unwrap();
        let r1 = read_jsonl_since(&p, None).unwrap();
        let c = r1.cursor.unwrap();
        let r2 = read_jsonl_since(&p, Some(&c)).unwrap();
        assert_eq!(r2.lines.len(), 0);
        // append one more line
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "{{\"a\":2}}").unwrap();
        let r3 = read_jsonl_since(&p, Some(&c)).unwrap();
        assert_eq!(r3.lines.len(), 1);
        assert_eq!(r3.lines[0].line, "{\"a\":2}");
    }

    #[test]
    fn partial_trailing_line_is_not_consumed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n{\"a\":").unwrap();
        let r = read_jsonl_since(&p, None).unwrap();
        assert_eq!(r.lines.len(), 1, "only complete lines are returned");
        assert_eq!(r.cursor.as_ref().unwrap().offset, 8, "cursor stops before the partial line");
        // the writer finishes the line
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "2}}").unwrap();
        let r2 = read_jsonl_since(&p, Some(&r.cursor.unwrap())).unwrap();
        assert_eq!(r2.lines.len(), 1);
        assert_eq!(r2.lines[0].line, "{\"a\":2}");
    }

    #[test]
    fn truncation_restarts_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n").unwrap();
        let r1 = read_jsonl_since(&p, None).unwrap();
        let cursor = r1.cursor.unwrap();
        std::fs::write(&p, "{\"b\":9}\n").unwrap();
        let r2 = read_jsonl_since(&p, Some(&cursor)).unwrap();
        assert_eq!(r2.lines.len(), 1);
        assert_eq!(r2.lines[0].line, "{\"b\":9}");
    }

    #[test]
    fn malformed_lines_are_returned_for_caller_to_skip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "not json\n{\"a\":1}\n\n").unwrap();
        let r = read_jsonl_since(&p, None).unwrap();
        assert_eq!(r.lines.len(), 2);
    }

    #[test]
    fn missing_file_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = read_jsonl_since(&dir.path().join("nope.jsonl"), None).unwrap_err();
        assert!(matches!(err, AimError::Io { .. }));
    }
}
