//! A run's output as the Sandbox pane lays it out: whole lines with colour
//! and cursor codes stripped, a progress bar's carriage returns folded to
//! what it shows last, and at most [`MAX_LINES`] kept, so a 5 MB log never
//! freezes the pane. Pure.

use std::collections::VecDeque;

use gpui::SharedString;

/// Lines kept per run. Older ones go first; the pane says how many.
pub const MAX_LINES: usize = 20_000;

/// Characters kept per line: lines clip rather than wrap, and a minified
/// megabyte on one line must not be shaped whole.
pub const MAX_LINE_CHARS: usize = 4 * 1024;

/// Bytes of a finished run's output read per page, from its end.
pub const PAGE_BYTES: u64 = 256 * 1024;

/// Bytes a live run's watch starts back from its end.
pub const LIVE_BACKLOG_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default)]
pub struct OutputBuffer {
    lines: VecDeque<SharedString>,
    /// The line still being written (no newline yet), raw.
    partial: String,
    /// Lines dropped off the top to stay under [`MAX_LINES`].
    pub dropped: usize,
    /// Whether the first line kept may be cut (the read started mid-line).
    pub starts_mid_line: bool,
    /// The fragment a mid-line read began with was dropped: an earlier page
    /// ends with the start of a line that is gone.
    cut_first: bool,
}

impl OutputBuffer {
    /// A buffer that starts at byte `offset` of the output: when that isn't
    /// the start, its first line is a fragment and is dropped.
    pub fn from_offset(offset: u64) -> Self {
        Self {
            starts_mid_line: offset > 0,
            ..Self::default()
        }
    }

    /// Lines to lay out, the partial one included.
    pub fn len(&self) -> usize {
        self.lines.len() + usize::from(!self.partial.is_empty())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn line(&self, ix: usize) -> Option<SharedString> {
        if ix < self.lines.len() {
            return self.lines.get(ix).cloned();
        }
        (ix == self.lines.len() && !self.partial.is_empty()).then(|| clean_line(&self.partial))
    }

    /// Append output as it arrives.
    pub fn push(&mut self, data: &str) {
        let mut rest = data;
        while let Some(newline) = rest.find('\n') {
            self.partial.push_str(&rest[..newline]);
            rest = &rest[newline + 1..];
            let line = std::mem::take(&mut self.partial);
            if std::mem::take(&mut self.starts_mid_line) {
                self.cut_first = true;
                continue;
            }
            self.lines.push_back(clean_line(&line));
            if self.lines.len() > MAX_LINES {
                self.lines.pop_front();
                self.dropped += 1;
            }
        }
        self.partial.push_str(rest);
        // A stream that never ends a line still stays bounded.
        if self.partial.len() > MAX_LINE_CHARS * 4 {
            let cut = floor_char_boundary(&self.partial, self.partial.len() - MAX_LINE_CHARS);
            self.partial.drain(..cut);
        }
    }

    /// Put earlier output in front (a page read further back). `text` ends
    /// where this buffer's output starts, so a fragment this buffer began
    /// with is joined back to its line.
    pub fn prepend(&mut self, text: &str, from_start: bool) {
        let mut earlier = OutputBuffer::from_offset(u64::from(!from_start));
        earlier.push(text);
        let joined_tail = std::mem::take(&mut earlier.partial);
        let mut lines = earlier.lines;
        if std::mem::take(&mut self.cut_first) {
            // The fragment that was dropped belongs to `joined_tail`; it is
            // gone, so the tail stands as its own line.
            if !joined_tail.is_empty() {
                lines.push_back(clean_line(&joined_tail));
            }
        } else if self.starts_mid_line {
            // Nothing complete yet: what is held is the rest of the tail's
            // line.
            self.partial.insert_str(0, &joined_tail);
        } else if !joined_tail.is_empty() {
            match self.lines.front_mut() {
                Some(first) => *first = clean_line(&format!("{joined_tail}{first}")),
                None => self.partial.insert_str(0, &joined_tail),
            }
        }
        self.starts_mid_line = !from_start;
        let room = MAX_LINES.saturating_sub(self.lines.len());
        let skip = lines.len().saturating_sub(room);
        self.dropped += skip;
        for line in lines.into_iter().skip(skip).rev() {
            self.lines.push_front(line);
        }
    }

    /// Everything kept, as text (Copy).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (ix, line) in self.lines.iter().enumerate() {
            if ix > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        if !self.partial.is_empty() {
            if !self.lines.is_empty() {
                out.push('\n');
            }
            out.push_str(&clean_line(&self.partial));
        }
        out
    }
}

fn floor_char_boundary(text: &str, mut ix: usize) -> usize {
    while ix > 0 && !text.is_char_boundary(ix) {
        ix -= 1;
    }
    ix
}

/// One line as it shows: what a carriage return left last, escape codes
/// gone, tabs as spaces, cut to [`MAX_LINE_CHARS`].
pub fn clean_line(raw: &str) -> SharedString {
    let raw = raw.strip_suffix('\r').unwrap_or(raw);
    let shown = raw.rsplit('\r').next().unwrap_or(raw);
    let stripped = if shown.contains('\u{1b}') {
        halterio_harness::redact::strip_ansi(shown)
    } else {
        shown.to_string()
    };
    let mut line: String = stripped
        .chars()
        .filter(|c| *c == '\t' || !c.is_control())
        .take(MAX_LINE_CHARS)
        .collect();
    if line.contains('\t') {
        line = line.replace('\t', "    ");
    }
    SharedString::from(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_codes_and_progress_returns_are_folded() {
        let mut out = OutputBuffer::default();
        out.push("\u{1b}[1;32m   Compiling\u{1b}[0m halterio\n");
        out.push("10%\r50%\r100%\n");
        out.push("tab\there\r\n");
        assert_eq!(out.line(0).unwrap().as_ref(), "   Compiling halterio");
        assert_eq!(out.line(1).unwrap().as_ref(), "100%");
        assert_eq!(out.line(2).unwrap().as_ref(), "tab    here");
    }

    #[test]
    fn chunks_split_mid_line_join_and_the_last_line_shows_while_written() {
        let mut out = OutputBuffer::default();
        out.push("hel");
        assert_eq!(out.len(), 1);
        assert_eq!(out.line(0).unwrap().as_ref(), "hel");
        out.push("lo\nwor");
        assert_eq!(out.len(), 2);
        assert_eq!(out.line(0).unwrap().as_ref(), "hello");
        assert_eq!(out.text(), "hello\nwor");
    }

    #[test]
    fn a_read_from_mid_output_drops_its_first_fragment_and_earlier_pages_join() {
        let mut out = OutputBuffer::from_offset(10);
        out.push("ment\nline two\n");
        assert_eq!(out.len(), 1);
        assert_eq!(out.line(0).unwrap().as_ref(), "line two");
        // The page before it, from the start: "frag" + "ment" was dropped.
        out.prepend("line one\nfrag", true);
        assert_eq!(out.text(), "line one\nfrag\nline two");
        assert!(!out.starts_mid_line);
        let mut whole = OutputBuffer::default();
        whole.push("b\nc\n");
        whole.prepend("a\nst", true);
        assert_eq!(whole.text(), "a\nstb\nc");
    }

    #[test]
    fn a_huge_log_keeps_only_its_last_lines() {
        let mut out = OutputBuffer::default();
        let chunk: String = (0..MAX_LINES + 500)
            .map(|i| format!("line {i}\n"))
            .collect();
        out.push(&chunk);
        assert_eq!(out.len(), MAX_LINES);
        assert_eq!(out.dropped, 500);
        assert_eq!(out.line(0).unwrap().as_ref(), "line 500");
        let mut long = OutputBuffer::default();
        long.push(&"x".repeat(MAX_LINE_CHARS * 10));
        long.push("\n");
        assert_eq!(long.line(0).unwrap().len(), MAX_LINE_CHARS);
    }
}
