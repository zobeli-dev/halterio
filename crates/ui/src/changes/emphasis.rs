//! Word-level emphasis for edited lines: when a deletion and the addition
//! that replaced it are mostly the same line, the words that differ get a
//! stronger tint than the row, so a one-word edit reads at a glance instead
//! of asking the reader to compare two lines by eye.
//!
//! Pure, and cheap enough to compute when a hunk first scrolls into view:
//! lines pair the way [`super::split_pairs`] pairs them (each run of
//! deletions against the additions right after it, index for index), each
//! pair is diffed by token, and a pair that shares too little is left alone:
//! two unrelated lines are a replacement, and the row tint already says so.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{Hsla, TextRun};

use super::{DiffLine, Hunk, LineKind};
use crate::theme::{Appearance, Theme};

/// Longer lines are minified bundles and lockfile blobs: not worth the time,
/// and a tint over half of one helps nobody.
const MAX_LINE_BYTES: usize = 1_000;
/// A hunk pairs at most this many lines. A rewrite larger than that is read
/// as blocks, not word by word, and the cap bounds the first-paint cost.
const MAX_PAIRS_PER_HUNK: usize = 400;
/// The share of the shorter line's words two lines must have in common to
/// count as an edit of one line rather than one line replacing another.
const MIN_SHARED: f32 = 0.5;

/// The changed byte ranges of each line in one hunk, indexed like its lines.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct HunkEmphasis {
    lines: Vec<Vec<Range<usize>>>,
}

impl HunkEmphasis {
    /// The changed ranges of line `ix`, sorted and non-overlapping. Empty for
    /// context, for unpaired lines and for pairs that share too little.
    pub(crate) fn line(&self, ix: usize) -> &[Range<usize>] {
        self.lines.get(ix).map(Vec::as_slice).unwrap_or(&[])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Punct,
}

fn class(ch: char) -> Class {
    if ch.is_alphanumeric() || ch == '_' {
        Class::Word
    } else if ch.is_whitespace() {
        Class::Space
    } else {
        Class::Punct
    }
}

/// Split a line into words, runs of whitespace and single punctuation marks.
fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last: Option<Class> = None;
    for (at, ch) in text.char_indices() {
        let kind = class(ch);
        let end = at + ch.len_utf8();
        match out.last_mut() {
            Some(range) if kind != Class::Punct && last == Some(kind) => range.end = end,
            _ => out.push(at..end),
        }
        last = Some(kind);
    }
    out
}

fn is_word(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|ch| class(ch) == Class::Word)
}

fn is_space(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Join token ranges that touch, or that only whitespace separates, so an
/// edit of three adjacent words is one block instead of three. A block that
/// holds words gives up the whitespace at its ends; one that is only
/// whitespace (a re-indent) keeps it, since that is the whole change.
fn merged(text: &str, mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| range.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match out.last_mut() {
            Some(prev) if is_space(&text[prev.end..range.start]) => prev.end = range.end,
            _ => out.push(range),
        }
    }
    for range in &mut out {
        let slice = &text[range.clone()];
        let trimmed = slice.trim();
        if !trimmed.is_empty() {
            let lead = slice.len() - slice.trim_start().len();
            *range = range.start + lead..range.start + lead + trimmed.len();
        }
    }
    out
}

/// The ranges of `old` and of `new` that differ, or `None` when the two are
/// not an edit of one line (too little in common, too long, or equal).
pub(crate) fn pair_emphasis(
    old: &str,
    new: &str,
) -> Option<(Vec<Range<usize>>, Vec<Range<usize>>)> {
    if old == new || old.len() > MAX_LINE_BYTES || new.len() > MAX_LINE_BYTES {
        return None;
    }
    let (old_ranges, new_ranges) = (tokens(old), tokens(new));
    let old_tokens: Vec<&str> = old_ranges.iter().map(|range| &old[range.clone()]).collect();
    let new_tokens: Vec<&str> = new_ranges.iter().map(|range| &new[range.clone()]).collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2);
    let ops = similar::capture_diff_slices_deadline(
        similar::Algorithm::Myers,
        &old_tokens,
        &new_tokens,
        Some(deadline),
    );

    // Similarity counts words when either line has any: punctuation matches
    // between unrelated lines (`a.b()` and `x.y()`) and would speckle them.
    // It counts tokens, not bytes, so renaming one long name in a short call
    // is still an edit of that line.
    let weigh = |tokens: &[&str], words: bool| -> usize {
        tokens
            .iter()
            .filter(|token| {
                if words {
                    is_word(token)
                } else {
                    !is_space(token)
                }
            })
            .count()
    };
    let words = old_tokens
        .iter()
        .chain(&new_tokens)
        .any(|token| is_word(token));
    let smaller = weigh(&old_tokens, words).min(weigh(&new_tokens, words));

    let mut shared = 0usize;
    let (mut old_changed, mut new_changed) = (Vec::new(), Vec::new());
    for op in &ops {
        let (tag, old_span, new_span) = op.as_tag_tuple();
        match tag {
            similar::DiffTag::Equal => shared += weigh(&old_tokens[old_span], words),
            similar::DiffTag::Delete | similar::DiffTag::Insert | similar::DiffTag::Replace => {
                old_changed.extend(old_span.map(|ix| old_ranges[ix].clone()));
                new_changed.extend(new_span.map(|ix| new_ranges[ix].clone()));
            }
        }
    }
    if smaller > 0 && (shared as f32) < MIN_SHARED * smaller as f32 {
        return None;
    }
    if smaller == 0 && words {
        // One side has no words at all (a brace against a statement).
        return None;
    }
    Some((merged(old, old_changed), merged(new, new_changed)))
}

/// Emphasis for every line of a hunk.
pub(crate) fn hunk_emphasis(lines: &[DiffLine]) -> HunkEmphasis {
    let mut out = vec![Vec::new(); lines.len()];
    let mut pairs = 0usize;
    let mut at = 0usize;
    while at < lines.len() && pairs < MAX_PAIRS_PER_HUNK {
        if lines[at].kind != LineKind::Del {
            at += 1;
            continue;
        }
        // A change block: deletions, then the additions that replaced them.
        // `\ No newline at end of file` may sit after either run.
        let mut dels = Vec::new();
        while at < lines.len() && matches!(lines[at].kind, LineKind::Del | LineKind::Meta) {
            if lines[at].kind == LineKind::Del {
                dels.push(at);
            }
            at += 1;
        }
        let mut adds = Vec::new();
        while at < lines.len() && matches!(lines[at].kind, LineKind::Add | LineKind::Meta) {
            if lines[at].kind == LineKind::Add {
                adds.push(at);
            }
            at += 1;
        }
        for (&del, &add) in dels.iter().zip(&adds) {
            if pairs == MAX_PAIRS_PER_HUNK {
                break;
            }
            pairs += 1;
            if let Some((old, new)) = pair_emphasis(&lines[del].text, &lines[add].text) {
                out[del] = old;
                out[add] = new;
            }
        }
    }
    HunkEmphasis { lines: out }
}

/// Emphasis per hunk of the listed files, computed when a hunk is first
/// drawn. Keys are view indices, so the pane clears it whenever the listed
/// files change.
#[derive(Default)]
pub(super) struct EmphasisCache {
    hunks: HashMap<(usize, usize), Arc<HunkEmphasis>>,
}

impl EmphasisCache {
    pub(super) fn clear(&mut self) {
        self.hunks.clear();
    }

    pub(super) fn hunk(
        &mut self,
        file_ix: usize,
        hunk_ix: usize,
        hunk: &Hunk,
    ) -> Arc<HunkEmphasis> {
        self.hunks
            .entry((file_ix, hunk_ix))
            .or_insert_with(|| Arc::new(hunk_emphasis(&hunk.lines)))
            .clone()
    }
}

/// The tint behind the changed words of an added or deleted line. Stronger
/// than the row wash, still calm enough to read syntax colours through.
pub(crate) fn emphasis_bg(kind: LineKind, theme: &Theme) -> Option<Hsla> {
    let alpha = match theme.appearance {
        Appearance::Dark => 0.24,
        Appearance::Light => 0.20,
    };
    match kind {
        LineKind::Add => Some(theme.diff_add.opacity(alpha)),
        LineKind::Del => Some(theme.diff_del.opacity(alpha)),
        LineKind::Context | LineKind::Meta => None,
    }
}

/// Paint `bg` behind `ranges` of a line's runs, splitting runs at the range
/// edges. Layout never changes: every run keeps its font and its length sum.
pub(crate) fn tint_runs(runs: Vec<TextRun>, ranges: &[Range<usize>], bg: Hsla) -> Vec<TextRun> {
    if ranges.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + ranges.len() * 2);
    let mut start = 0usize;
    let mut next = 0usize;
    for run in runs {
        let end = start + run.len;
        let mut at = start;
        while at < end {
            while next < ranges.len() && ranges[next].end <= at {
                next += 1;
            }
            let (stop, tinted) = match ranges.get(next) {
                Some(range) if range.start <= at => (range.end.min(end), true),
                Some(range) => (range.start.min(end), false),
                None => (end, false),
            };
            let mut piece = run.clone();
            piece.len = stop - at;
            if tinted {
                piece.background_color = Some(bg);
            }
            out.push(piece);
            at = stop;
        }
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: LineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: None,
            new_no: None,
            text: text.into(),
        }
    }

    fn marked(text: &str, ranges: &[Range<usize>]) -> String {
        let mut out = String::new();
        let mut at = 0;
        for range in ranges {
            out.push_str(&text[at..range.start]);
            out.push('[');
            out.push_str(&text[range.clone()]);
            out.push(']');
            at = range.end;
        }
        out.push_str(&text[at..]);
        out
    }

    fn pair(old: &str, new: &str) -> Option<(String, String)> {
        pair_emphasis(old, new).map(|(a, b)| (marked(old, &a), marked(new, &b)))
    }

    #[test]
    fn a_small_edit_marks_only_the_words_that_changed() {
        assert_eq!(
            pair("similar = \"2.5\"", "similar = \"2\""),
            Some(("similar = \"2[.5]\"".into(), "similar = \"2\"".into()))
        );
        assert_eq!(
            pair(
                "import { filter } from './diff'",
                "import { filter, viewed } from './diff'"
            ),
            Some((
                "import { filter } from './diff'".into(),
                "import { filter[, viewed] } from './diff'".into()
            ))
        );
        assert_eq!(
            pair("  return true", "  return !path.endsWith('.lock')"),
            Some((
                "  return [true]".into(),
                "  return [!path.endsWith('.lock')]".into()
            ))
        );
    }

    #[test]
    fn adjacent_changed_words_join_into_one_block() {
        assert_eq!(
            pair("let old name = 1;", "let new title = 1;"),
            Some(("let [old name] = 1;".into(), "let [new title] = 1;".into()))
        );
    }

    #[test]
    fn a_reindent_marks_the_leading_whitespace() {
        assert_eq!(
            pair(
                "  let chats = inner.chats();",
                "    let chats = inner.chats();"
            ),
            Some((
                "[  ]let chats = inner.chats();".into(),
                "[    ]let chats = inner.chats();".into()
            ))
        );
    }

    #[test]
    fn unrelated_lines_are_left_to_the_row_tint() {
        assert_eq!(pair("let a = foo();", "return bar(x);"), None);
        // Shared punctuation is not shared meaning.
        assert_eq!(pair("x.y.z()", "a.b.c()"), None);
        assert_eq!(pair("}", "let value = compute();"), None);
        assert_eq!(pair("same", "same"), None);
    }

    #[test]
    fn a_line_with_no_words_still_pairs_on_its_punctuation() {
        assert_eq!(pair("}", "});"), Some(("}".into(), "}[);]".into())));
    }

    #[test]
    fn very_long_lines_are_skipped() {
        let long = "a ".repeat(MAX_LINE_BYTES);
        assert_eq!(pair(&long, &format!("{long}b")), None);
    }

    #[test]
    fn hunks_pair_each_deletion_run_with_the_additions_after_it() {
        let lines = vec![
            line(LineKind::Context, "fn main() {"),
            line(LineKind::Del, "    let files = source.to_vec();"),
            line(LineKind::Add, "    let files = source"),
            line(LineKind::Add, "        .iter()"),
            line(LineKind::Context, "}"),
            line(LineKind::Del, "    call(old_one);"),
            line(LineKind::Meta, "\\ No newline at end of file"),
            line(LineKind::Add, "    call(new_one);"),
        ];
        let emphasis = hunk_emphasis(&lines);
        assert_eq!(
            marked(&lines[1].text, emphasis.line(1)),
            "    let files = source[.to_vec();]"
        );
        // The paired addition only lost text, so nothing in it is marked,
        // and the unpaired addition after it is not marked either.
        assert!(emphasis.line(2).is_empty());
        assert!(emphasis.line(3).is_empty());
        assert!(emphasis.line(0).is_empty());
        assert_eq!(
            marked(&lines[5].text, emphasis.line(5)),
            "    call([old_one]);"
        );
        assert_eq!(
            marked(&lines[7].text, emphasis.line(7)),
            "    call([new_one]);"
        );
        // Out of range is empty, not a panic.
        assert!(emphasis.line(99).is_empty());
    }

    #[test]
    fn additions_before_deletions_are_not_paired() {
        let lines = vec![
            line(LineKind::Add, "let value = 1;"),
            line(LineKind::Del, "let value = 2;"),
        ];
        let emphasis = hunk_emphasis(&lines);
        assert!(emphasis.line(0).is_empty());
        assert!(emphasis.line(1).is_empty());
    }

    #[test]
    fn tinting_splits_runs_and_keeps_their_total_length() {
        let run = |len: usize| TextRun {
            len,
            font: gpui::font("mono"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let bg = gpui::red();
        let tinted = tint_runs(vec![run(4), run(6), run(5)], &[2..7, 12..15], bg);
        let shape: Vec<(usize, bool)> = tinted
            .iter()
            .map(|run| (run.len, run.background_color.is_some()))
            .collect();
        assert_eq!(
            shape,
            vec![
                (2, false),
                (2, true),
                (3, true),
                (3, false),
                (2, false),
                (3, true)
            ]
        );
        assert_eq!(tinted.iter().map(|run| run.len).sum::<usize>(), 15);
        // No ranges: the runs come back untouched.
        assert_eq!(tint_runs(vec![run(4)], &[], bg).len(), 1);
    }
}
