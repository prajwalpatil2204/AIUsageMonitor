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
use crate::providers::common::lines::LineSplitter;
use crate::types::FileCursor;
use memchr::memrchr;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const READ_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub struct JsonlReadResult {
    pub cursor: FileCursor,
    /// Lines that were too long to read.
    pub skipped_too_long: usize,
}

/// Gives each complete, non-empty line of `path` after the stored cursor (if
/// any) to `on_line`, without loading the file into memory.
pub fn read_jsonl_since(path: &Path, previous: Option<&FileCursor>, mut on_line: impl FnMut(&[u8])) -> Result<JsonlReadResult> {
    let io_error = |e| AimError::io(path.to_path_buf(), e);
    let meta = std::fs::metadata(path).map_err(io_error)?;
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);

    let mut offset = previous.map(|c| c.offset).unwrap_or(0);
    // Rotation / truncation: start over.
    if offset > size {
        offset = 0;
    }
    if let Some(prev) = previous {
        if let (Some(old_m), Some(new_m)) = (prev.mtime_ms, mtime_ms) {
            if new_m < old_m {
                offset = 0;
            }
        }
    }

    let mut skipped_too_long = 0;
    if offset < size {
        let mut file = std::fs::File::open(path).map_err(io_error)?;
        file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        // What is appended while this runs is left for the next run.
        let mut unread = file.take(size - offset);
        let mut read_to = offset;
        let mut splitter = LineSplitter::new(|line| {
            let line = line.trim_ascii();
            if !line.is_empty() {
                on_line(line);
            }
        });
        let mut chunk = vec![0u8; READ_CHUNK_BYTES];
        loop {
            let n = unread.read(&mut chunk).map_err(io_error)?;
            if n == 0 {
                break;
            }
            splitter.push(&chunk[..n]);
            if let Some(last) = memrchr(b'\n', &chunk[..n]) {
                offset = read_to + last as u64 + 1;
            }
            read_to += n as u64;
        }
        skipped_too_long = splitter.finish(false);
    }

    Ok(JsonlReadResult {
        cursor: FileCursor { path: path.display().to_string(), offset, size, mtime_ms },
        skipped_too_long,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn read(path: &Path, previous: Option<&FileCursor>) -> (Vec<String>, FileCursor) {
        let mut lines = Vec::new();
        let result = read_jsonl_since(path, previous, |l| lines.push(String::from_utf8_lossy(l).into_owned())).unwrap();
        (lines, result.cursor)
    }

    #[test]
    fn reads_all_complete_lines_and_advances_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n{\"a\":2}\n").unwrap();
        let (r, r_cursor) = read(&p, None);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], "{\"a\":1}");
        assert_eq!(r_cursor.offset, 16);
    }

    #[test]
    fn resumes_from_cursor_without_reprocessing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n").unwrap();
        let (_, c) = read(&p, None);
        let (r2, _) = read(&p, Some(&c));
        assert_eq!(r2.len(), 0);
        // append one more line
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "{{\"a\":2}}").unwrap();
        let (r3, _) = read(&p, Some(&c));
        assert_eq!(r3.len(), 1);
        assert_eq!(r3[0], "{\"a\":2}");
    }

    #[test]
    fn partial_trailing_line_is_not_consumed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n{\"a\":").unwrap();
        let (r, r_cursor) = read(&p, None);
        assert_eq!(r.len(), 1, "only complete lines are returned");
        assert_eq!(r_cursor.offset, 8, "cursor stops before the partial line");
        // the writer finishes the line
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "2}}").unwrap();
        let (r2, _) = read(&p, Some(&r_cursor));
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0], "{\"a\":2}");
    }

    #[test]
    fn truncation_restarts_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n").unwrap();
        let (_, cursor) = read(&p, None);
        std::fs::write(&p, "{\"b\":9}\n").unwrap();
        let (r2, _) = read(&p, Some(&cursor));
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0], "{\"b\":9}");
    }

    #[test]
    fn malformed_lines_are_returned_for_caller_to_skip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        std::fs::write(&p, "not json\n{\"a\":1}\n\n").unwrap();
        let (r, _) = read(&p, None);
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn a_file_larger_than_one_chunk_is_read_in_one_go() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        let line = format!("{{\"a\":\"{}\"}}", "x".repeat(READ_CHUNK_BYTES / 3));
        let text = format!("{line}\n").repeat(10);
        std::fs::write(&p, format!("{text}{{\"a\":")).unwrap();
        let (r, r_cursor) = read(&p, None);
        assert_eq!(r, vec![line; 10]);
        assert_eq!(r_cursor.offset, text.len() as u64);
    }

    #[test]
    fn missing_file_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = read_jsonl_since(&dir.path().join("nope.jsonl"), None, |_| {}).unwrap_err();
        assert!(matches!(err, AimError::Io { .. }));
    }
}
