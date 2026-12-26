//! A program's output as plain text, for its agent (DAN-113,
//! docs/design/agent-terminals.md): PTY bytes with escape sequences removed
//! (CSI, OSC including the 7501 reports, DCS, charset and other ESC
//! sequences, by the `vte` parser, so a sequence cut across two reads is
//! still removed), `\r\n` read as a newline, a lone `\r` rewriting the
//! current line (a progress bar keeps only its last state), backspace
//! moving back, invalid UTF-8 replaced.
//!
//! Finished lines are kept, the last [`KEEP_BYTES`] of them, at absolute
//! byte offsets that only grow; the line being written is shown after them
//! until it ends.

use std::collections::VecDeque;

/// How much finished text a program keeps.
pub(crate) const KEEP_BYTES: usize = 1024 * 1024;
/// A line this long without a newline is finished anyway.
const MAX_LINE_CHARS: usize = 16 * 1024;

/// One read of the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Slice {
    pub text: String,
    pub next_offset: u64,
    /// The read asked for text that was already dropped.
    pub truncated: bool,
}

pub(crate) struct TextLog {
    parser: vte::Parser,
    screen: Line,
    /// Finished text; `kept[0]` is at absolute offset `start`.
    kept: VecDeque<u8>,
    start: u64,
}

impl Default for TextLog {
    fn default() -> Self {
        Self {
            parser: vte::Parser::new(),
            screen: Line::default(),
            kept: VecDeque::new(),
            start: 0,
        }
    }
}

/// The line being written, as a terminal would show it.
#[derive(Default)]
struct Line {
    chars: Vec<char>,
    cursor: usize,
    /// Lines finished since the last drain.
    done: Vec<String>,
}

impl Line {
    fn finish(&mut self) {
        let line: String = self.chars.drain(..).collect();
        self.done.push(line.trim_end().to_owned());
        self.cursor = 0;
    }

    fn put(&mut self, c: char) {
        if self.cursor < self.chars.len() {
            self.chars[self.cursor] = c;
        } else {
            while self.chars.len() < self.cursor {
                self.chars.push(' ');
            }
            self.chars.push(c);
        }
        self.cursor += 1;
        if self.chars.len() >= MAX_LINE_CHARS {
            self.finish();
        }
    }

    fn current(&self) -> String {
        let line: String = self.chars.iter().collect();
        line.trim_end().to_owned()
    }
}

/// The first number of a CSI sequence, `default` when absent or zero.
fn first_param(params: &vte::Params, default: usize) -> usize {
    params
        .iter()
        .next()
        .and_then(|values| values.first().copied())
        .filter(|value| *value != 0)
        .map(usize::from)
        .unwrap_or(default)
}

impl vte::Perform for Line {
    fn print(&mut self, c: char) {
        self.put(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | 0x0b | 0x0c => self.finish(),
            b'\r' => self.cursor = 0,
            0x08 => self.cursor = self.cursor.saturating_sub(1),
            b'\t' => {
                let next = (self.cursor / 8 + 1) * 8;
                while self.cursor < next {
                    self.put(' ');
                }
            }
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        _intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if ignore {
            return;
        }
        match action {
            // Erase in line: to the end, to the start, or all of it.
            'K' => match first_param(params, 0) {
                0 => self.chars.truncate(self.cursor),
                1 => {
                    for c in self.chars.iter_mut().take(self.cursor + 1) {
                        *c = ' ';
                    }
                }
                _ => self.chars.clear(),
            },
            // Cursor to a column, forward, back.
            'G' | '`' => self.cursor = (first_param(params, 1) - 1).min(MAX_LINE_CHARS - 1),
            'C' => self.cursor = (self.cursor + first_param(params, 1)).min(MAX_LINE_CHARS - 1),
            'D' => self.cursor = self.cursor.saturating_sub(first_param(params, 1)),
            _ => {}
        }
    }
}

impl TextLog {
    /// Take more of the program's output, cut anywhere.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.screen, bytes);
        self.commit();
    }

    /// The program ended: what it was writing is a finished line.
    pub fn finish(&mut self) {
        if !self.screen.chars.is_empty() {
            self.screen.finish();
        }
        self.commit();
    }

    fn commit(&mut self) {
        for line in self.screen.done.drain(..) {
            self.kept.extend(line.as_bytes());
            self.kept.push_back(b'\n');
        }
        if self.kept.len() > KEEP_BYTES {
            let mut drop = self.kept.len() - KEEP_BYTES;
            // Never start inside a character.
            while self.kept.get(drop).is_some_and(|b| (b & 0xC0) == 0x80) {
                drop += 1;
            }
            self.kept.drain(..drop);
            self.start += drop as u64;
        }
    }

    /// Offset after the last finished line.
    pub fn end(&self) -> u64 {
        self.start + self.kept.len() as u64
    }

    /// The line being written (no newline yet), as it shows now.
    pub fn current_line(&self) -> String {
        self.screen.current()
    }

    /// Up to `max` bytes of finished text from `offset`, then the line being
    /// written when the read reaches the end.
    pub fn read(&self, offset: u64, max: usize) -> Slice {
        let truncated = offset < self.start;
        let from = offset.clamp(self.start, self.end());
        let mut begin = (from - self.start) as usize;
        while self.kept.get(begin).is_some_and(|b| (b & 0xC0) == 0x80) {
            begin += 1;
        }
        let mut stop = (begin + max).min(self.kept.len());
        while stop > begin && self.kept.get(stop).is_some_and(|b| (b & 0xC0) == 0x80) {
            stop -= 1;
        }
        let bytes: Vec<u8> = self.kept.range(begin..stop).copied().collect();
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if stop == self.kept.len() {
            text.push_str(&self.current_line());
        }
        Slice {
            text,
            next_offset: self.start + stop as u64,
            truncated,
        }
    }

    /// The last `max` bytes, starting at a line when one starts in them.
    pub fn tail(&self, max: usize) -> Slice {
        let len = self.kept.len();
        let mut begin = len.saturating_sub(max);
        if begin > 0 {
            if let Some(newline) = (begin..len).find(|i| self.kept[*i] == b'\n')
                && newline + 1 < len
            {
                begin = newline + 1;
            }
        }
        let mut slice = self.read(self.start + begin as u64, max);
        slice.truncated = false;
        slice
    }

    /// Whether `needle` shows from `offset` on (in finished text or the line
    /// being written).
    pub fn contains_from(&self, offset: u64, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let from = (offset.max(self.start) - self.start) as usize;
        let (front, back) = self.kept.as_slices();
        let mut haystack = Vec::with_capacity(self.kept.len().saturating_sub(from));
        if from < front.len() {
            haystack.extend_from_slice(&front[from..]);
            haystack.extend_from_slice(back);
        } else {
            haystack.extend_from_slice(&back[(from - front.len()).min(back.len())..]);
        }
        haystack.extend_from_slice(self.current_line().as_bytes());
        find(&haystack, needle.as_bytes())
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(chunks: &[&[u8]]) -> String {
        let mut log = TextLog::default();
        for chunk in chunks {
            log.feed(chunk);
        }
        log.finish();
        log.read(0, usize::MAX).text
    }

    #[test]
    fn colours_and_crlf_become_plain_lines() {
        let out = text(&[b"\x1b[32m\xe2\x9c\x93\x1b[0m built in \x1b[1m1.2s\x1b[22m\r\n  VITE v5  ready in 300 ms\r\n"]);
        assert_eq!(out, "✓ built in 1.2s\n  VITE v5  ready in 300 ms\n");
    }

    #[test]
    fn a_progress_bar_keeps_its_last_state() {
        let out = text(&[
            b"Downloading [##        ] 20%\r",
            b"Downloading [######    ] 60%\r",
            b"Downloading [##########] 100%\r\n",
            b"done\n",
        ]);
        assert_eq!(out, "Downloading [##########] 100%\ndone\n");
        // A shorter redraw that erases the rest of the line.
        let out = text(&[b"waiting for port 4200...\r\x1b[Kready\n"]);
        assert_eq!(out, "ready\n");
        // Cursor to column 1, then erase the line.
        let out = text(&[b"50%\x1b[1G\x1b[2K100%\n"]);
        assert_eq!(out, "100%\n");
    }

    #[test]
    fn osc_links_titles_and_7501_reports_are_removed() {
        let out = text(&[
            b"\x1b]0;my title\x07see \x1b]8;;https://example.com\x1b\\the docs\x1b]8;;\x1b\\ now\n",
            b"\x1b]7501;state=working:app=demo\x07still here\n",
        ]);
        assert_eq!(out, "see the docs now\nstill here\n");
    }

    #[test]
    fn dcs_charsets_and_cursor_moves_are_removed() {
        let out = text(&[b"\x1bP1$r0m\x1b\\a\x1b(Bb\x1b[2Ac\x1b[?25l\x1b[?1049hd\x1b=\n"]);
        assert_eq!(out, "abcd\n");
    }

    #[test]
    fn a_sequence_split_across_reads_is_still_removed() {
        let out = text(&[
            b"one \x1b[3",
            b"1mred\x1b",
            b"[0m two\x1b]8;;http",
            b"s://x\x07link\x1b]8;;\x07\n",
        ]);
        assert_eq!(out, "one red twolink\n");
        // A character split across reads, and an invalid byte.
        let out = text(&[b"caf\xc3", b"\xa9 ok\n"]);
        assert_eq!(out, "café ok\n");
        assert!(text(&[b"a\xffb\n"]).contains('\u{fffd}'));
    }

    #[test]
    fn backspace_and_tabs() {
        assert_eq!(text(&[b"abc\x08\x08XY\n"]), "aXY\n");
        assert_eq!(text(&[b"a\tb\n"]), "a       b\n");
    }

    #[test]
    fn the_line_being_written_shows_until_it_ends() {
        let mut log = TextLog::default();
        log.feed(b"first\nListening on :30");
        assert_eq!(log.read(0, 1000).text, "first\nListening on :30");
        assert_eq!(log.read(0, 1000).next_offset, 6);
        assert!(log.contains_from(0, "on :30"));
        assert!(log.contains_from(6, "Listening"));
        assert!(!log.contains_from(0, "on :3000"));
        log.feed(b"00\n");
        assert!(log.contains_from(0, "on :3000"));
        assert_eq!(log.read(6, 1000).text, "Listening on :3000\n");
        assert_eq!(log.end(), 25);
    }

    #[test]
    fn offsets_only_grow_and_a_dropped_offset_reads_from_the_oldest() {
        let mut log = TextLog::default();
        let line = format!("{}\n", "x".repeat(1023));
        for _ in 0..1100 {
            log.feed(line.as_bytes());
        }
        assert_eq!(log.end(), 1100 * 1024);
        let old = log.read(0, 2048);
        assert!(old.truncated);
        assert_eq!(old.next_offset, log.end() - KEEP_BYTES as u64 + 2048);
        let fresh = log.read(log.end() - 1024, 64 * 1024);
        assert!(!fresh.truncated);
        assert_eq!(fresh.text, line);
        let tail = log.tail(16 * 1024);
        // Whole lines only: the 16 KiB window starts mid-line.
        assert_eq!(tail.text.len(), 15 * 1024);
        assert!(tail.text.starts_with('x'));
        assert_eq!(tail.next_offset, log.end());
    }

    #[test]
    fn reads_never_cut_a_character() {
        let mut log = TextLog::default();
        log.feed("ééé\n".as_bytes());
        let first = log.read(0, 3);
        assert_eq!(first.text, "é");
        assert_eq!(first.next_offset, 2);
        assert_eq!(log.read(1, 100).text, "éé\n");
        // A very long line is finished anyway.
        let mut long = TextLog::default();
        long.feed("y".repeat(MAX_LINE_CHARS + 5).as_bytes());
        assert_eq!(long.end(), MAX_LINE_CHARS as u64 + 1);
        assert_eq!(long.current_line(), "yyyyy");
    }
}
