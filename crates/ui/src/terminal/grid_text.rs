//! Logical lines of the terminal grid as text (IM19).
//!
//! A long line that the terminal soft-wrapped is several grid rows, joined by
//! the `WRAPLINE` flag on each row's last cell. Scrollback search and link
//! detection both want the line as the program printed it, so a match or a
//! path that crosses a wrap is still found. [`LineText`] keeps, for every
//! character, the cell it was painted in, so a byte range of the text maps
//! back onto grid cells.
//!
//! Wide characters fill a cell plus a spacer: the text carries the character
//! once and the spacer never. Zero-width characters (combining marks) follow
//! their base character and map onto its cell.

use alacritty_terminal::Grid;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};

/// One character of a [`LineText`]: where its bytes start and the cell it
/// starts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharCell {
    pub byte: usize,
    pub point: Point,
    /// A double-width character: it covers `point` and the next column.
    pub wide: bool,
}

/// A logical line's text and the cell behind each character.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LineText {
    pub text: String,
    pub chars: Vec<CharCell>,
}

impl LineText {
    /// The character whose bytes contain `byte`.
    pub fn char_at_byte(&self, byte: usize) -> Option<&CharCell> {
        let ix = self.chars.partition_point(|c| c.byte <= byte);
        self.chars.get(ix.checked_sub(1)?)
    }

    /// The byte offset of the character painted in `point`, if any.
    pub fn byte_at(&self, point: Point) -> Option<usize> {
        self.chars
            .iter()
            .rev()
            .find(|c| {
                c.point.line == point.line
                    && (c.point.column == point.column
                        || (c.wide && c.point.column + 1 == point.column))
            })
            .map(|c| c.byte)
    }

    /// The cells a byte range of the text covers, as an inclusive
    /// `(first, last)` pair. A wide last character ends on its spacer.
    pub fn cell_range(&self, bytes: std::ops::Range<usize>) -> Option<(Point, Point)> {
        if bytes.is_empty() {
            return None;
        }
        let first = self.char_at_byte(bytes.start)?;
        let last = self.char_at_byte(bytes.end - 1)?;
        let mut end = last.point;
        if last.wide {
            end.column += 1;
        }
        Some((first.point, end))
    }
}

/// Whether grid row `line` continues on the next row.
pub fn wraps(grid: &Grid<Cell>, line: Line) -> bool {
    let cols = grid.columns();
    cols > 0 && grid[line][Column(cols - 1)].flags.contains(Flags::WRAPLINE)
}

/// The first and last grid rows of the logical line through `line`, at most
/// `max_rows` rows each way from it, so a pathological wrap (a minified file
/// printed on one line) costs a bounded walk.
pub fn logical_bounds(grid: &Grid<Cell>, line: Line, max_rows: usize) -> (Line, Line) {
    let top = grid.topmost_line();
    let bottom = grid.bottommost_line();
    let mut first = line;
    let mut steps = 0;
    while first > top && steps < max_rows && wraps(grid, first - 1) {
        first -= 1;
        steps += 1;
    }
    let mut last = line;
    steps = 0;
    while last < bottom && steps < max_rows && wraps(grid, last) {
        last += 1;
        steps += 1;
    }
    (first, last)
}

/// The text of grid rows `first..=last`, read as one line. Trailing blanks of
/// the last row are dropped: they are the unwritten rest of the row.
pub fn line_text(grid: &Grid<Cell>, first: Line, last: Line) -> LineText {
    let cols = grid.columns();
    let mut out = LineText::default();
    let mut line = first;
    while line <= last {
        let row = &grid[line];
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let point = Point::new(line, Column(col));
            let wide = cell.flags.contains(Flags::WIDE_CHAR);
            let ch = if cell.c == '\t' || cell.c == '\0' {
                ' '
            } else {
                cell.c
            };
            out.chars.push(CharCell {
                byte: out.text.len(),
                point,
                wide,
            });
            out.text.push(ch);
            if let Some(extra) = cell.zerowidth() {
                for &mark in extra {
                    out.chars.push(CharCell {
                        byte: out.text.len(),
                        point,
                        wide,
                    });
                    out.text.push(mark);
                }
            }
        }
        line += 1;
    }
    let trimmed = out.text.trim_end_matches(' ').len();
    out.text.truncate(trimmed);
    let keep = out.chars.partition_point(|c| c.byte < trimmed);
    out.chars.truncate(keep);
    out
}

/// Every logical line of the grid, scrollback first, as `(first, last)` row
/// pairs. Walks the `WRAPLINE` flags once.
pub fn logical_lines(grid: &Grid<Cell>) -> Vec<(Line, Line)> {
    let top = grid.topmost_line();
    let bottom = grid.bottommost_line();
    let mut lines = Vec::new();
    let mut first = top;
    let mut line = top;
    while line <= bottom {
        if !wraps(grid, line) || line == bottom {
            lines.push((first, line));
            first = line + 1;
        }
        line += 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::emulator::Emulator;

    #[test]
    fn a_wrapped_line_reads_as_one_with_its_cells() {
        let mut e = Emulator::new(10, 4);
        e.feed(b"abcdefghijKLM\r\nnext");
        let grid = e.grid();
        assert!(wraps(grid, Line(0)));
        assert_eq!(logical_bounds(grid, Line(1), 8), (Line(0), Line(1)));
        let text = line_text(grid, Line(0), Line(1));
        assert_eq!(text.text, "abcdefghijKLM");
        assert_eq!(text.chars[10].point, Point::new(Line(1), Column(0)));
        assert_eq!(
            text.cell_range(8..12),
            Some((
                Point::new(Line(0), Column(8)),
                Point::new(Line(1), Column(1))
            ))
        );
        assert_eq!(
            logical_lines(grid)[..2],
            [(Line(0), Line(1)), (Line(2), Line(2))]
        );
    }

    #[test]
    fn wide_characters_map_both_cells_to_one_char() {
        let mut e = Emulator::new(10, 2);
        e.feed("a宽b".as_bytes());
        let text = line_text(e.grid(), Line(0), Line(0));
        assert_eq!(text.text, "a宽b");
        // The spacer column (2) maps back onto the wide char's bytes.
        assert_eq!(text.byte_at(Point::new(Line(0), Column(2))), Some(1));
        assert_eq!(text.byte_at(Point::new(Line(0), Column(3))), Some(4));
        // A range ending on the wide char ends on its spacer.
        assert_eq!(
            text.cell_range(0..4),
            Some((
                Point::new(Line(0), Column(0)),
                Point::new(Line(0), Column(2))
            ))
        );
    }

    #[test]
    fn the_wrap_walk_is_bounded() {
        let mut e = Emulator::new(4, 30);
        e.feed(&[b'x'; 100]);
        let (first, last) = logical_bounds(e.grid(), Line(10), 3);
        assert_eq!((first, last), (Line(7), Line(13)));
    }
}
