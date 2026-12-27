//! Streaming rollout-line reader for Codex session logs.
//!
//! Codex writes session rollouts either as plain `.jsonl` or as zstd-compressed
//! `.jsonl.zst` files (which may contain several concatenated zstd frames, e.g.
//! when a writer flushes as the session grows). This reader:
//! * streams lines from the underlying reader, never loading the whole file
//!   (compressed or decompressed) into memory at once,
//! * decodes all zstd frames in a `.jsonl.zst` file sequentially, skipping
//!   skippable frames, and never panics on malformed input,
//! * pre-filters lines on raw bytes for the few markers the Codex collector
//!   cares about (`session_meta`, `turn_context`, `token_count`) before
//!   allocating a `String`,
//! * skips lines longer than `jsonl::MAX_LINE_BYTES` instead of buffering them,
//! * caps total decompressed bytes read per file at `MAX_DECOMPRESSED_BYTES`,
//! * ignores an unterminated trailing line in a plain `.jsonl` file (the writer
//!   may still be appending) but accepts one in a `.jsonl.zst` file (a complete
//!   compressed frame marks a finished write).

use crate::error::{AimError, Result};
use crate::providers::common::jsonl::MAX_LINE_BYTES;
use ruzstd::decoding::StreamingDecoder;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// Hard cap on the total number of decompressed bytes read from one file.
pub const MAX_DECOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;

const READ_CHUNK_BYTES: usize = 64 * 1024;
const RELEVANT_MARKERS: [&[u8]; 3] = [b"session_meta", b"turn_context", b"token_count"];

/// Outcome of reading one rollout file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RolloutReadStats {
    /// Lines longer than `jsonl::MAX_LINE_BYTES` that were skipped.
    pub skipped_too_long: usize,
    /// True when reading stopped early because `MAX_DECOMPRESSED_BYTES` was reached.
    pub hit_byte_cap: bool,
}

/// Streams a Codex rollout file (`.jsonl` or `.jsonl.zst`), calling `on_line`
/// only for complete, non-empty lines that contain a marker the collector uses.
///
/// Plain `.jsonl`: an unterminated trailing line is ignored because the writer
/// may still be appending to it. `.jsonl.zst`: a trailing line without a
/// newline is accepted because a complete compressed frame marks a finished
/// write.
pub fn read_rollout_lines<F>(path: &Path, mut on_line: F) -> Result<RolloutReadStats>
where
    F: FnMut(&str),
{
    let is_zstd = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("zst"))
        .unwrap_or(false);
    let file = File::open(path).map_err(|e| AimError::io(path.to_path_buf(), e))?;
    let mut reader = BufReader::new(file);
    let mut lines = LineAssembler::new(&mut on_line);

    let mut bytes_seen: u64 = 0;
    let mut hit_cap = false;

    if is_zstd {
        loop {
            // Peek at the next frame's magic number without consuming it.
            let magic = {
                let buf = reader
                    .fill_buf()
                    .map_err(|e| AimError::io(path.to_path_buf(), e))?;
                if buf.is_empty() {
                    break;
                }
                if buf.len() >= 4 {
                    Some(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
                } else {
                    None
                }
            };
            // Skippable frames (magic 0x184D2A50..=0x184D2A5F): 4-byte magic,
            // 4-byte little-endian payload size, then that many payload bytes.
            if let Some(magic_number) = magic {
                if (0x184D_2A50..=0x184D_2A5F).contains(&magic_number) {
                    let mut header = [0u8; 8];
                    reader.read_exact(&mut header).map_err(|e| {
                        AimError::InvalidData(format!(
                            "truncated zstd skippable frame in {}: {e}",
                            path.display()
                        ))
                    })?;
                    let length =
                        u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
                    skip_exact(&mut reader, u64::from(length), path)?;
                    continue;
                }
            }

            let mut decoder = match StreamingDecoder::new(&mut reader) {
                Ok(decoder) => decoder,
                Err(e) => {
                    return Err(AimError::InvalidData(format!(
                        "invalid zstd frame in {}: {e}",
                        path.display()
                    )));
                }
            };
            let mut chunk = [0u8; READ_CHUNK_BYTES];
            loop {
                let remaining = MAX_DECOMPRESSED_BYTES.saturating_sub(bytes_seen);
                if remaining == 0 {
                    hit_cap = true;
                    break;
                }
                let want = chunk.len().min(remaining as usize);
                let n = decoder.read(&mut chunk[..want]).map_err(|e| {
                    AimError::InvalidData(format!(
                        "cannot decompress zstd rollout {}: {e}",
                        path.display()
                    ))
                })?;
                if n == 0 {
                    break;
                }
                bytes_seen += n as u64;
                lines.push_bytes(&chunk[..n]);
            }
            if hit_cap {
                break;
            }
        }
    } else {
        loop {
            let (take, has_more) = {
                let available = reader
                    .fill_buf()
                    .map_err(|e| AimError::io(path.to_path_buf(), e))?;
                if available.is_empty() {
                    break;
                }
                if bytes_seen >= MAX_DECOMPRESSED_BYTES {
                    hit_cap = true;
                    break;
                }
                let take = available
                    .len()
                    .min((MAX_DECOMPRESSED_BYTES - bytes_seen) as usize);
                lines.push_bytes(&available[..take]);
                (take, available.len() > take)
            };
            reader.consume(take);
            bytes_seen += take as u64;
            if has_more {
                hit_cap = true;
                break;
            }
        }
    }

    let skipped_too_long = lines.finish(is_zstd && !hit_cap);
    if hit_cap {
        tracing::debug!(
            path = %path.display(),
            limit_bytes = MAX_DECOMPRESSED_BYTES,
            "codex rollout exceeded the decompressed byte cap; stopped reading"
        );
    }
    Ok(RolloutReadStats { skipped_too_long, hit_byte_cap: hit_cap })
}

/// Discards exactly `remaining` bytes from `reader`; a short read is reported
/// as invalid data because the skippable frame is truncated.
fn skip_exact(reader: &mut impl Read, mut remaining: u64, path: &Path) -> Result<()> {
    let mut sink = [0u8; 8 * 1024];
    while remaining > 0 {
        let want = remaining.min(sink.len() as u64) as usize;
        let n = reader
            .read(&mut sink[..want])
            .map_err(|e| AimError::io(path.to_path_buf(), e))?;
        if n == 0 {
            return Err(AimError::InvalidData(format!(
                "truncated zstd skippable frame in {}",
                path.display()
            )));
        }
        remaining -= n as u64;
    }
    Ok(())
}

fn has_relevant_marker(line: &[u8]) -> bool {
    RELEVANT_MARKERS
        .iter()
        .any(|marker| line.windows(marker.len()).any(|window| window == *marker))
}

/// Accumulates raw bytes into bounded lines and forwards relevant ones.
struct LineAssembler<'a, F: FnMut(&str)> {
    on_line: &'a mut F,
    line: Vec<u8>,
    overlong: bool,
    pending: bool,
    skipped_too_long: usize,
}

impl<'a, F: FnMut(&str)> LineAssembler<'a, F> {
    fn new(on_line: &'a mut F) -> Self {
        Self {
            on_line,
            line: Vec::new(),
            overlong: false,
            pending: false,
            skipped_too_long: 0,
        }
    }

    fn push_bytes(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            match bytes.iter().position(|&b| b == b'\n') {
                Some(idx) => {
                    self.append(&bytes[..idx]);
                    self.end_line(true);
                    bytes = &bytes[idx + 1..];
                }
                None => {
                    self.append(bytes);
                    bytes = &[];
                }
            }
        }
    }

    fn append(&mut self, part: &[u8]) {
        if part.is_empty() {
            return;
        }
        self.pending = true;
        if self.overlong {
            return;
        }
        if self.line.len() + part.len() > MAX_LINE_BYTES {
            self.overlong = true;
            self.line.clear();
            return;
        }
        self.line.extend_from_slice(part);
    }

    fn end_line(&mut self, accept: bool) {
        let was_pending = self.pending;
        let was_overlong = self.overlong;
        self.pending = false;
        self.overlong = false;
        if !was_pending || !accept {
            self.line.clear();
            return;
        }
        if was_overlong {
            self.skipped_too_long += 1;
            self.line.clear();
            return;
        }
        if has_relevant_marker(&self.line) {
            let raw = String::from_utf8_lossy(&self.line).into_owned();
            let trimmed = raw.trim_end_matches('\r').trim();
            if !trimmed.is_empty() {
                (self.on_line)(trimmed);
            }
        }
        self.line.clear();
    }

    fn finish(&mut self, accept_unterminated: bool) -> usize {
        if self.pending {
            self.end_line(accept_unterminated);
        } else {
            self.line.clear();
            self.overlong = false;
        }
        self.skipped_too_long
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_lines(path: &Path) -> (Vec<String>, RolloutReadStats) {
        let mut lines = Vec::new();
        let stats = read_rollout_lines(path, |line| lines.push(line.to_string())).unwrap();
        (lines, stats)
    }

    /// Builds a single-frame zstd stream containing one raw (uncompressed)
    /// block. Payloads must be shorter than 256 bytes so the single-segment
    /// frame content size fits in the one-byte field.
    fn raw_frame(payload: &[u8]) -> Vec<u8> {
        assert!(payload.len() < 256);
        let mut out = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, payload.len() as u8];
        let header: u32 = ((payload.len() as u32) << 3) | 1;
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn plain_jsonl_streams_relevant_lines_and_ignores_incomplete_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let content = concat!(
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"s1\"}}\n",
            "{\"type\":\"response_item\",\"payload\":{\"text\":\"ignored\"}}\n",
            "{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5-codex\"}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\"}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\"",
        );
        std::fs::write(&path, content).unwrap();
        let (lines, stats) = collect_lines(&path);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("session_meta"));
        assert!(lines[1].contains("turn_context"));
        assert!(lines[2].contains("token_count"));
        assert_eq!(stats.skipped_too_long, 0);
    }

    #[test]
    fn zstd_rollout_decodes_concatenated_frames_and_skippable_frames() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl.zst");
        let first = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"s1\"}}\n";
        // No trailing newline on the last line of the compressed stream.
        let second = b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\"}}";
        let mut bytes = raw_frame(first);
        bytes.extend_from_slice(&0x184D_2A50u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(b"skip");
        bytes.extend_from_slice(&raw_frame(second));
        std::fs::write(&path, bytes).unwrap();

        let (lines, stats) = collect_lines(&path);
        assert_eq!(lines.len(), 2, "both frames decoded incl. unterminated last line");
        assert!(lines[0].contains("session_meta"));
        assert!(lines[1].contains("token_count"));
        assert_eq!(stats.skipped_too_long, 0);
    }

    #[test]
    fn overlong_lines_are_skipped_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let mut content = Vec::new();
        content.extend_from_slice(b"{\"type\":\"token_count\",\"pad\":\"");
        content.resize(content.len() + MAX_LINE_BYTES + 16, b'x');
        content.extend_from_slice(b"\"}\n");
        content.extend_from_slice(b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"s1\"}}\n");
        std::fs::write(&path, content).unwrap();
        let (lines, stats) = collect_lines(&path);
        assert_eq!(stats.skipped_too_long, 1);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("session_meta"));
    }

    #[test]
    fn corrupt_zstd_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.jsonl.zst");
        std::fs::write(&path, b"this is not a zstd stream").unwrap();
        let err = read_rollout_lines(&path, |_| {}).unwrap_err();
        assert!(matches!(err, AimError::InvalidData(_)));
    }

    #[test]
    fn missing_rollout_is_a_typed_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = read_rollout_lines(&dir.path().join("nope.jsonl"), |_| {}).unwrap_err();
        assert!(matches!(err, AimError::Io { .. }));
    }
}
