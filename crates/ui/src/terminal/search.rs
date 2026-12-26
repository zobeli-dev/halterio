//! Scrollback search (IM19): find a string in everything the terminal still
//! holds — the 10,000 lines of scrollback plus the screen — not only in what
//! is visible.
//!
//! Matching is Find in chat's ([`crate::transcript::find`]): case-insensitive,
//! the same folding, the same 10,000-match cap with a counter that counts on.
//! The text is read per logical line ([`super::grid_text`]), so a match that
//! the terminal soft-wrapped across rows is found, and wide characters count
//! once. A match is kept as grid cells, which the paint element turns into
//! washes for the rows on screen ([`row_spans`]).

use std::ops::Range;

use alacritty_terminal::Grid;
use alacritty_terminal::index::{Line, Point};
use alacritty_terminal::term::cell::Cell;

use super::grid_text;
use crate::transcript::find::{MATCH_CAP, match_ranges};

/// One match, as the inclusive range of cells it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermMatch {
    pub start: Point,
    pub end: Point,
}

/// Matches in grid order (top of the scrollback first), at most
/// [`MATCH_CAP`] of them; `total` counts past the cap.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SearchResults {
    pub matches: Vec<TermMatch>,
    pub total: usize,
}

/// Search the whole grid for `needle` (already folded with
/// [`crate::transcript::find::needle`]).
pub fn search_grid(grid: &Grid<Cell>, needle: &str) -> SearchResults {
    let mut results = SearchResults::default();
    if needle.is_empty() {
        return results;
    }
    for (first, last) in grid_text::logical_lines(grid) {
        let text = grid_text::line_text(grid, first, last);
        if text.text.len() < needle.len() / 4 {
            // A folded needle is never more than 4x the bytes of what it
            // matches, so this line cannot hold it.
            continue;
        }
        for range in match_ranges(&text.text, needle) {
            results.total += 1;
            if results.matches.len() >= MATCH_CAP {
                continue;
            }
            if let Some((start, end)) = text.cell_range(range) {
                results.matches.push(TermMatch { start, end });
            }
        }
    }
    results
}

/// The match to start at when a query changes: the last one at or above the
/// bottom row on screen (the newest output the person can see), else the
/// first one below it.
pub fn start_index(matches: &[TermMatch], bottom_visible: Line) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let after = matches.partition_point(|m| m.start.line <= bottom_visible);
    Some(after.saturating_sub(1))
}

/// The display offset that brings `line` into view, or `None` when it is on
/// screen already. A match off screen lands a third of the way down, so the
/// output that follows it shows too.
pub fn reveal_offset(
    line: Line,
    display_offset: usize,
    rows: usize,
    history: usize,
) -> Option<usize> {
    let top = -(display_offset as i32);
    let bottom = top + rows as i32 - 1;
    if line.0 >= top && line.0 <= bottom {
        return None;
    }
    let row = (rows / 3) as i32;
    Some((row - line.0).clamp(0, history as i32) as usize)
}

/// "3 of 12", "No results", "1 of 10,000+": Find in chat's counter.
pub fn count_label(active: Option<usize>, results: &SearchResults, query_empty: bool) -> String {
    if query_empty {
        return String::new();
    }
    if results.total == 0 {
        return "No results".into();
    }
    let total = if results.total > results.matches.len() {
        format!("{}+", group_thousands(results.matches.len()))
    } else {
        group_thousands(results.total)
    };
    match active {
        Some(ix) => format!("{} of {total}", group_thousands(ix + 1)),
        None => total,
    }
}

fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, ch) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// One washed span on a viewport row: columns `cols` (end exclusive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSpan {
    pub row: usize,
    pub cols: Range<usize>,
    pub active: bool,
}

/// The spans of `matches` on the viewport rows, where `top` is the grid line
/// in the top row (`-display_offset`, moved by the lines output scrolled
/// since the search ran). Binary-searches to the first match on screen, so
/// the cost is the matches on screen, not all of them.
pub fn row_spans(
    matches: &[TermMatch],
    active: Option<usize>,
    top: Line,
    rows: usize,
    cols: usize,
) -> Vec<RowSpan> {
    let bottom = top + rows.saturating_sub(1);
    let mut spans = Vec::new();
    let first = matches.partition_point(|m| m.end.line < top);
    for (ix, m) in matches.iter().enumerate().skip(first) {
        if m.start.line > bottom {
            break;
        }
        let mut line = m.start.line.max(top);
        let last = m.end.line.min(bottom);
        while line <= last {
            let start = if line == m.start.line {
                m.start.column.0
            } else {
                0
            };
            let end = if line == m.end.line {
                m.end.column.0 + 1
            } else {
                cols
            };
            spans.push(RowSpan {
                row: (line.0 - top.0) as usize,
                cols: start..end.min(cols),
                active: active == Some(ix),
            });
            line += 1;
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::emulator::Emulator;
    use crate::transcript::find::needle;
    use alacritty_terminal::index::Column;

    fn at(line: i32, col: usize) -> Point {
        Point::new(Line(line), Column(col))
    }

    #[test]
    fn finds_matches_in_scrollback_not_only_on_screen() {
        let mut e = Emulator::new(20, 3);
        for i in 0..50 {
            e.feed(format!("row {i}\r\n").as_bytes());
        }
        e.feed(b"needle here");
        let results = search_grid(e.grid(), &needle("ROW 1"));
        // row 1, row 10..19: eleven, mostly far above the screen.
        assert_eq!(results.total, 11);
        assert_eq!(results.matches[0].start.line, Line(-47));
        let here = search_grid(e.grid(), &needle("needle"));
        assert_eq!(
            here.matches,
            vec![TermMatch {
                start: at(2, 0),
                end: at(2, 5)
            }]
        );
    }

    #[test]
    fn a_match_across_a_soft_wrap_is_found_and_spans_both_rows() {
        let mut e = Emulator::new(10, 4);
        e.feed(b"0123456789abcdef");
        let results = search_grid(e.grid(), &needle("89ab"));
        assert_eq!(
            results.matches,
            vec![TermMatch {
                start: at(0, 8),
                end: at(1, 1)
            }]
        );
        let spans = row_spans(&results.matches, Some(0), Line(0), 4, 10);
        assert_eq!(
            spans,
            vec![
                RowSpan {
                    row: 0,
                    cols: 8..10,
                    active: true
                },
                RowSpan {
                    row: 1,
                    cols: 0..2,
                    active: true
                },
            ]
        );
    }

    #[test]
    fn a_hard_line_break_is_not_joined() {
        let mut e = Emulator::new(10, 4);
        e.feed(b"0123456789\r\nabcdef");
        // Exactly full rows are not soft-wrapped until a character overflows.
        assert!(search_grid(e.grid(), &needle("89ab")).matches.is_empty());
    }

    #[test]
    fn wide_characters_cover_both_cells() {
        let mut e = Emulator::new(12, 2);
        e.feed("ab宽字cd".as_bytes());
        let results = search_grid(e.grid(), &needle("宽字c"));
        // 宽 at 2-3, 字 at 4-5, c at 6.
        assert_eq!(
            results.matches,
            vec![TermMatch {
                start: at(0, 2),
                end: at(0, 6)
            }]
        );
        let ends_wide = search_grid(e.grid(), &needle("b宽"));
        assert_eq!(ends_wide.matches[0].end, at(0, 3));
    }

    #[test]
    fn search_is_case_insensitive_and_counts_past_the_cap() {
        let mut e = Emulator::new(40, 2);
        e.feed(b"Error error ERROR");
        assert_eq!(search_grid(e.grid(), &needle("error")).total, 3);
        assert_eq!(search_grid(e.grid(), "").total, 0);
    }

    #[test]
    fn start_and_reveal_follow_the_viewport() {
        let matches = [
            TermMatch {
                start: at(-40, 0),
                end: at(-40, 1),
            },
            TermMatch {
                start: at(-5, 0),
                end: at(-5, 1),
            },
            TermMatch {
                start: at(3, 0),
                end: at(3, 1),
            },
        ];
        // Bottom row on screen is line 2: the newest match at or above it.
        assert_eq!(start_index(&matches, Line(2)), Some(1));
        assert_eq!(start_index(&matches, Line(-50)), Some(0));
        assert_eq!(start_index(&[], Line(0)), None);
        // On screen: no scroll. Above: scroll so it lands a third down.
        assert_eq!(reveal_offset(Line(3), 0, 10, 100), None);
        assert_eq!(reveal_offset(Line(-40), 0, 9, 100), Some(43));
        assert_eq!(reveal_offset(Line(-40), 43, 9, 100), None);
        // Below the view (scrolled back): back toward the live bottom.
        assert_eq!(reveal_offset(Line(3), 43, 9, 100), Some(0));
    }

    #[test]
    fn the_counter_reads_like_find_in_chat() {
        let one = TermMatch {
            start: at(0, 0),
            end: at(0, 0),
        };
        let results = SearchResults {
            matches: vec![one; 12],
            total: 12,
        };
        assert_eq!(count_label(Some(2), &results, false), "3 of 12");
        assert_eq!(
            count_label(None, &SearchResults::default(), false),
            "No results"
        );
        assert_eq!(count_label(None, &SearchResults::default(), true), "");
        let capped = SearchResults {
            matches: vec![one; MATCH_CAP],
            total: 12_345,
        };
        assert_eq!(count_label(Some(0), &capped, false), "1 of 10,000+");
    }

    #[test]
    fn row_spans_only_cover_rows_on_screen() {
        let matches = [
            TermMatch {
                start: at(-40, 0),
                end: at(-40, 1),
            },
            TermMatch {
                start: at(1, 2),
                end: at(1, 4),
            },
        ];
        let spans = row_spans(&matches, Some(1), Line(0), 5, 10);
        assert_eq!(
            spans,
            vec![RowSpan {
                row: 1,
                cols: 2..5,
                active: true
            }]
        );
        let scrolled = row_spans(&matches, None, Line(-41), 5, 10);
        assert_eq!(
            scrolled,
            vec![RowSpan {
                row: 1,
                cols: 0..2,
                active: false
            }]
        );
    }
}
