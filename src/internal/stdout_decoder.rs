//! NDJSON framing for the CLI's stdout, as TS `nU.readMessages` reads it.
//!
//! The `JM` transform splits the raw bytes on `\n`: a line longer than its
//! limit is dropped, and so is an unterminated tail at EOF. `readline` then
//! decodes each line as UTF-8 (invalid bytes become U+FFFD) and splits it
//! again on `\r\n`, a bare `\r`, U+2028 and U+2029. A line that is blank after JS `trim` is
//! skipped; any other line is a frame when `JSON.parse` accepts it, and is
//! skipped (a debug log, not an error) when it does not.

use std::collections::VecDeque;

/// TS `ddt`, the `JM` line limit in bytes (the `\n` counts).
pub(crate) const MAX_LINE_BYTES: usize = 524_288_000;

#[derive(Debug)]
pub(crate) struct StdoutDecoder {
    /// Bytes of the current line held so far (cleared once it is over the
    /// limit; TS `held`).
    line: Vec<u8>,
    /// Bytes the current line has had, kept or not (TS `lineBytes`).
    line_bytes: usize,
    pending: VecDeque<Vec<u8>>,
    max_line_bytes: usize,
}

impl StdoutDecoder {
    pub(crate) fn new(max_line_bytes: usize) -> Self {
        Self {
            line: Vec::new(),
            line_bytes: 0,
            pending: VecDeque::new(),
            max_line_bytes,
        }
    }

    /// Feed a raw chunk of stdout; chunk boundaries may fall anywhere,
    /// including inside a multi-byte UTF-8 character (TS `JM._transform`).
    pub(crate) fn push_bytes(&mut self, chunk: &[u8]) {
        let mut rest = chunk;
        while let Some(newline) = rest.iter().position(|byte| *byte == b'\n') {
            self.hold(&rest[..=newline]);
            rest = &rest[newline + 1..];
            if self.line_bytes > self.max_line_bytes {
                tracing::debug!(
                    "[ProcessTransport] Dropped a message from Claude Code because its {} bytes are over the limit of {}",
                    self.line_bytes,
                    self.max_line_bytes
                );
            }
            let line = std::mem::take(&mut self.line);
            self.line_bytes = 0;
            self.read_line(&line);
        }
        self.hold(rest);
    }

    /// TS `JM.hold`.
    fn hold(&mut self, bytes: &[u8]) {
        self.line_bytes += bytes.len();
        if self.line_bytes > self.max_line_bytes {
            self.line.clear();
        } else {
            self.line.extend_from_slice(bytes);
        }
    }

    /// `readline` and the `readMessages` loop over one `\n`-terminated line
    /// (empty when it was dropped).
    fn read_line(&mut self, line: &[u8]) {
        let Some(content) = line.strip_suffix(b"\n") else {
            return;
        };
        let text = String::from_utf8_lossy(content);
        // A `\r` right before the `\n` is part of a `\r\n` terminator.
        let text = text.strip_suffix('\r').unwrap_or(&text);
        for line in text.split(['\r', '\u{2028}', '\u{2029}']) {
            if crate::sessions::prompt::js_trim(line).is_empty() {
                continue;
            }
            // The router parses the frame again, the same way.
            if crate::sessions::js::json_parse(line).is_some() {
                self.pending.push_back(line.as_bytes().to_vec());
            } else {
                tracing::debug!("Non-JSON stdout: {line}");
            }
        }
    }

    /// The next decoded frame.
    pub(crate) fn next_item(&mut self) -> Option<Vec<u8>> {
        self.pending.pop_front()
    }

    /// End of stdout: an unterminated tail is dropped (TS `JM._flush`).
    pub(crate) fn finish(&mut self) {
        if self.line_bytes > 0 {
            tracing::debug!(
                "[ProcessTransport] Dropped the last {} bytes of Claude Code's output because they didn't end with a newline",
                self.line_bytes
            );
        }
        self.line.clear();
        self.line_bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::StdoutDecoder;

    /// Every frame a run of chunks yields, then EOF.
    fn frames(limit: usize, chunks: &[&[u8]]) -> Vec<String> {
        let mut decoder = StdoutDecoder::new(limit);
        let mut out = Vec::new();
        for chunk in chunks {
            decoder.push_bytes(chunk);
            while let Some(frame) = decoder.next_item() {
                out.push(String::from_utf8(frame).unwrap());
            }
        }
        decoder.finish();
        assert!(decoder.next_item().is_none());
        out
    }

    /// Expectations from TS `JM`, `readline` and `readMessages`.
    #[test]
    fn frames_lines_as_ts_read_messages() {
        let emoji = "{\"t\":\"héllo 🎉\"}\n".as_bytes();
        let cut = emoji.len() - 4; // inside the emoji
        type Case<'a> = (usize, Vec<&'a [u8]>, Vec<&'a str>);
        let cases: Vec<Case> = vec![
            // Blank and non-JSON lines are skipped; a bad line is not fatal.
            (
                1024,
                vec![b"[SandboxDebug] x\n  \n{\"a\":\n{\"b\":1}garbage\n{\"c\":2}\n"],
                vec!["{\"c\":2}"],
            ),
            // Any JSON value is a frame, not only objects.
            (
                1024,
                vec![b"[1]\n42\n\"s\"\nnull\n"],
                vec!["[1]", "42", "\"s\"", "null"],
            ),
            // `\r\n` ends a line; a bare `\r`, U+2028 and U+2029 split one.
            (
                1024,
                vec!["{\"a\":1}\r\n{\"b\":2}\r{\"c\":3}\u{2028}4\u{2029}5\n".as_bytes()],
                vec!["{\"a\":1}", "{\"b\":2}", "{\"c\":3}", "4", "5"],
            ),
            // Whitespace JSON.parse accepts around the value is kept.
            (1024, vec![b" {\"a\":1}\t\n"], vec![" {\"a\":1}\t"]),
            // An unterminated tail is dropped at EOF, even a complete value.
            (1024, vec![b"{\"a\":1}\n{\"b\":2}"], vec!["{\"a\":1}"]),
            // A line over the limit (the `\n` counts) is dropped; the
            // next one is not.
            (8, vec![b"{\"a\":12}\n{\"b\":1}\n"], vec!["{\"b\":1}"]),
            (9, vec![b"{\"a\":12}\n"], vec!["{\"a\":12}"]),
            (8, vec![b"{\"a\":", b"12}\n[]\n"], vec!["[]"]),
            // Chunks split anywhere, inside a character too.
            (
                1024,
                vec![&emoji[..cut], &emoji[cut..]],
                vec!["{\"t\":\"héllo 🎉\"}"],
            ),
            // Invalid UTF-8 becomes U+FFFD inside the string.
            (
                1024,
                vec![b"{\"t\":\"a\xffb\"}\n"],
                vec!["{\"t\":\"a\u{fffd}b\"}"],
            ),
        ];
        for (limit, chunks, expected) in cases {
            assert_eq!(frames(limit, &chunks), expected, "{chunks:?}");
        }
        // Lines JSON.parse takes and serde_json does not are frames too: a
        // lone surrogate escape, a number past the double range, nesting
        // past 128 levels.
        let deep = format!("{}{}", "[".repeat(130), "]".repeat(130));
        let lines = format!("{{\"a\":\"\\ud800\"}}\n1e400\n{deep}\n");
        assert_eq!(
            frames(1024, &[lines.as_bytes()]),
            ["{\"a\":\"\\ud800\"}", "1e400", deep.as_str()]
        );
    }
}
