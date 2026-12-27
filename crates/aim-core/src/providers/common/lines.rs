//! Cuts a stream of bytes into lines, keeping only an unfinished line in memory.

use memchr::memchr;

/// Longer lines are skipped instead of buffered.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Gives every complete line to `on_line`, without its line break.
pub struct LineSplitter<F: FnMut(&[u8])> {
    on_line: F,
    held: Vec<u8>,
    overlong: bool,
    skipped_too_long: usize,
}

impl<F: FnMut(&[u8])> LineSplitter<F> {
    pub fn new(on_line: F) -> Self {
        Self { on_line, held: Vec::new(), overlong: false, skipped_too_long: 0 }
    }

    pub fn push(&mut self, mut bytes: &[u8]) {
        while let Some(end) = memchr(b'\n', bytes) {
            let part = &bytes[..end];
            if self.held.is_empty() && !self.overlong && part.len() <= MAX_LINE_BYTES {
                (self.on_line)(part);
            } else {
                self.hold(part);
                self.end_line();
            }
            bytes = &bytes[end + 1..];
        }
        self.hold(bytes);
    }

    /// Ends the stream and returns how many lines were too long. The last line
    /// only counts without a line break when `accept_unterminated` is set.
    pub fn finish(mut self, accept_unterminated: bool) -> usize {
        if accept_unterminated && (self.overlong || !self.held.is_empty()) {
            self.end_line();
        }
        self.skipped_too_long
    }

    fn hold(&mut self, part: &[u8]) {
        if self.overlong {
            return;
        }
        if self.held.len() + part.len() > MAX_LINE_BYTES {
            self.overlong = true;
            self.held = Vec::new();
            return;
        }
        self.held.extend_from_slice(part);
    }

    fn end_line(&mut self) {
        if self.overlong {
            self.skipped_too_long += 1;
        } else {
            (self.on_line)(&self.held);
        }
        self.overlong = false;
        self.held.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(chunks: &[&[u8]], accept_unterminated: bool) -> (Vec<String>, usize) {
        let mut lines = Vec::new();
        let mut splitter = LineSplitter::new(|l| lines.push(String::from_utf8_lossy(l).into_owned()));
        for chunk in chunks {
            splitter.push(chunk);
        }
        let skipped = splitter.finish(accept_unterminated);
        (lines, skipped)
    }

    #[test]
    fn lines_are_joined_across_chunks() {
        let chunks: [&[u8]; 4] = [b"one\ntw", b"o", b"\n\nthr", b"ee"];
        assert_eq!(split(&chunks, false).0, ["one", "two", ""]);
        assert_eq!(split(&chunks, true).0, ["one", "two", "", "three"]);
    }

    #[test]
    fn overlong_lines_are_skipped_however_they_arrive() {
        let long = vec![b'x'; MAX_LINE_BYTES + 1];
        let mut whole = long.clone();
        whole.extend_from_slice(b"\nnext\n");
        assert_eq!(split(&[&whole], false), (vec!["next".to_string()], 1));
        assert_eq!(split(&[&long, b"more\nnext\n"], false), (vec!["next".to_string()], 1));
        assert_eq!(split(&[&long], true), (vec![], 1));
        assert_eq!(split(&[&long], false), (vec![], 0));
    }
}
