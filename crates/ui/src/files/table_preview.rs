//! IM43: a read-only table view of a CSV or TSV file.
//!
//! The Files editor opens `.csv` and `.tsv` files as a table, with a toggle
//! back to the raw text (the same toolbar button Markdown uses). The table
//! reads the same text the editor holds, so unsaved edits show up when you
//! switch back. It never edits: editing stays in the raw view.
//!
//! The parser follows RFC 4180 and is forgiving the way spreadsheets are:
//! quoted fields with `""` escapes and line breaks, CRLF or LF rows, a UTF-8
//! byte order mark, ragged rows (missing cells show empty), blank lines
//! skipped, and a stray quote inside an unquoted field kept as text. TSV uses
//! the same rules with a tab between fields.
//!
//! Rows are virtualized (`uniform_list`), the first row is the header and
//! stays put while the body scrolls, and the whole grid scrolls sideways
//! together. Parsing runs on the background executor; the file's text is
//! already capped by the engine's read limit.

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, Context, FocusHandle, Render, ScrollHandle, SharedString, Task,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::theme::Theme;

/// Characters a cell shows before it is cut; the raw view has the rest.
const MAX_CELL_CHARS: usize = 240;
/// Rows sampled to size the columns.
const WIDTH_SAMPLE_ROWS: usize = 2_000;
const MIN_COLUMN_CHARS: usize = 4;
const MAX_COLUMN_CHARS: usize = 40;
const CELL_PADDING_X: f32 = 8.0;
/// Monospace advance as a share of the font size, until the font is measured.
const MONO_ADVANCE: f32 = 0.6;
/// Room for rounding, so a value exactly as wide as its column isn't cut.
const COLUMN_SLACK: f32 = 2.0;
/// Columns the grid draws. Rows are virtualized but columns aren't, so every
/// drawn row costs a few elements per column; a matrix with thousands of
/// columns would freeze the window. The raw view has the rest.
pub(super) const MAX_COLUMNS: usize = 100;

/// The field separator for a file, or `None` when it isn't a table.
pub(super) fn delimiter_for(path: &str) -> Option<char> {
    let (_, ext) = path.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "csv" => Some(','),
        "tsv" | "tab" => Some('\t'),
        _ => None,
    }
}

pub(super) fn is_table(path: &str) -> bool {
    delimiter_for(path).is_some()
}

/// Splits delimited text into rows of fields (RFC 4180, leniently).
pub(super) fn parse(source: &str, delimiter: char) -> Vec<Vec<String>> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    // Whether the current row has seen any field content or separator, so a
    // blank line is skipped while `a,` still yields two fields.
    let mut row_started = false;
    let mut in_quotes = false;
    // The field opened with a quote (only then do quotes have meaning).
    let mut quoted_field = false;
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        if c == '"' && field.is_empty() && !quoted_field {
            in_quotes = true;
            quoted_field = true;
            row_started = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
            quoted_field = false;
            row_started = true;
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if row_started || !field.is_empty() {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            quoted_field = false;
            row_started = false;
        } else {
            field.push(c);
            row_started = true;
        }
    }
    if row_started || !field.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// What the grid draws: display-ready cells and column sizes in characters.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TableView {
    pub header: Vec<SharedString>,
    pub rows: Vec<Vec<SharedString>>,
    /// Columns drawn, at most `MAX_COLUMNS`.
    pub columns: usize,
    /// Columns in the widest row of the file, drawn or not.
    pub total_columns: usize,
    /// Width of each column, in monospace characters.
    pub column_chars: Vec<usize>,
    /// Columns whose sampled values are all numbers, drawn right-aligned.
    pub numeric: Vec<bool>,
}

fn display_cell(cell: &str) -> SharedString {
    let mut out = String::with_capacity(cell.len().min(MAX_CELL_CHARS * 4));
    let mut count = 0;
    let mut chars = cell.chars().peekable();
    while let Some(c) = chars.next() {
        if count == MAX_CELL_CHARS {
            out.push('…');
            break;
        }
        match c {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\r' | '\n' => out.push('↵'),
            '\t' => out.push(' '),
            c => out.push(c),
        }
        count += 1;
    }
    out.into()
}

fn is_number(cell: &str) -> bool {
    let cell = cell.trim();
    !cell.is_empty()
        && cell
            .trim_end_matches('%')
            .replace([',', '_'], "")
            .parse::<f64>()
            .is_ok_and(f64::is_finite)
}

impl TableView {
    /// `truncated` text was cut by the read limit, so its last row may be
    /// partial and is dropped.
    pub(super) fn build(source: &str, delimiter: char, truncated: bool) -> Self {
        let mut rows = parse(source, delimiter);
        if truncated && rows.len() > 1 {
            rows.pop();
        }
        let total_columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let columns = total_columns.min(MAX_COLUMNS);
        for row in &mut rows {
            row.truncate(columns);
        }
        let mut column_chars = vec![MIN_COLUMN_CHARS; columns];
        let mut numeric = vec![true; columns];
        let mut seen_value = vec![false; columns];
        for (index, row) in rows.iter().take(WIDTH_SAMPLE_ROWS).enumerate() {
            for (column, cell) in row.iter().enumerate() {
                let chars = cell.chars().count().min(MAX_COLUMN_CHARS);
                column_chars[column] = column_chars[column].max(chars);
                if index > 0 && !cell.trim().is_empty() {
                    seen_value[column] = true;
                    numeric[column] &= is_number(cell);
                }
            }
        }
        for (numeric, seen) in numeric.iter_mut().zip(seen_value) {
            *numeric &= seen;
        }
        let mut rows = rows.into_iter();
        let header = rows
            .next()
            .unwrap_or_default()
            .iter()
            .map(|cell| display_cell(cell))
            .collect();
        let rows = rows
            .map(|row| row.iter().map(|cell| display_cell(cell)).collect())
            .collect();
        Self {
            header,
            rows,
            columns,
            total_columns,
            column_chars,
            numeric,
        }
    }
}

/// The version of the text a view was built from, as the Markdown preview
/// keys it: document generation, edit revision and loaded hash.
pub(super) type SourceVersion = (u64, u64, Option<String>);

pub(super) struct TablePreview {
    pub focus: FocusHandle,
    pub version: Option<SourceVersion>,
    delimiter: char,
    view: Option<Arc<TableView>>,
    truncated: bool,
    text_size: f32,
    /// The mono font's measured advance at `text_size` (the wider of regular
    /// and the header's semibold), set while drawing.
    char_width: Option<f32>,
    parse_task: Option<Task<()>>,
    rows_scroll: UniformListScrollHandle,
    horizontal: ScrollHandle,
}

impl TablePreview {
    pub fn new(path: &str, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            version: None,
            delimiter: delimiter_for(path).unwrap_or(','),
            view: None,
            truncated: false,
            text_size: 11.5,
            char_width: None,
            parse_task: None,
            rows_scroll: UniformListScrollHandle::new(),
            horizontal: ScrollHandle::new(),
        }
    }

    /// A rename between `.csv` and `.tsv` changes the separator.
    pub fn set_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let delimiter = delimiter_for(path).unwrap_or(',');
        if delimiter != self.delimiter {
            self.delimiter = delimiter;
            self.version = None;
            cx.notify();
        }
    }

    pub fn set_text_size(&mut self, size: f32) {
        if size != self.text_size {
            self.text_size = size;
            self.char_width = None;
        }
    }

    /// Re-parses on the background executor; the previous table stays on
    /// screen until the new one is ready.
    pub fn set_source(&mut self, source: String, truncated: bool, cx: &mut Context<Self>) {
        let delimiter = self.delimiter;
        let parse = cx
            .background_executor()
            .spawn(async move { TableView::build(&source, delimiter, truncated) });
        self.parse_task = Some(cx.spawn(async move |this, cx| {
            let view = parse.await;
            let _ = this.update(cx, |this, cx| {
                this.view = Some(Arc::new(view));
                this.truncated = truncated;
                this.parse_task = None;
                cx.notify();
            });
        }));
    }

    #[cfg(test)]
    pub(super) fn test_view(&self) -> Option<Arc<TableView>> {
        self.view.clone()
    }

    fn char_width(&self) -> f32 {
        self.char_width.unwrap_or(self.text_size * MONO_ADVANCE)
    }

    /// Measures the mono font once per size: a fixed share of the font size
    /// is too narrow for some mono fonts and cuts values that would fit.
    fn measure(&mut self, theme: &Theme, window: &Window) {
        if self.char_width.is_some() {
            return;
        }
        let text = window.text_system();
        let size = px(self.text_size);
        let regular = gpui::font(theme.font_mono.clone());
        let semibold = gpui::Font {
            weight: gpui::FontWeight::SEMIBOLD,
            ..regular.clone()
        };
        let width = [regular, semibold]
            .iter()
            .filter_map(|font| text.ch_advance(text.resolve_font(font), size).ok())
            .map(|width| width.as_f32())
            .fold(0.0f32, f32::max);
        self.char_width = Some(if width > 0.0 {
            width
        } else {
            self.text_size * MONO_ADVANCE
        });
    }

    fn column_width(&self, chars: usize) -> f32 {
        (chars as f32 * self.char_width() + CELL_PADDING_X * 2.0 + COLUMN_SLACK).ceil()
    }

    fn number_width(&self, view: &TableView) -> f32 {
        let digits = (view.rows.len().max(1)).to_string().len().max(2);
        self.column_width(digits)
    }

    fn row_height(&self) -> f32 {
        (self.text_size + 10.0).round()
    }

    fn render_row(
        &self,
        view: &TableView,
        number: Option<usize>,
        cells: &[SharedString],
        theme: &Theme,
    ) -> gpui::Div {
        let header = number.is_none();
        let mut row = div()
            .h(px(self.row_height()))
            .flex()
            .flex_none()
            .items_center()
            .border_b_1()
            .border_color(theme.border.opacity(if header { 1.0 } else { 0.45 }))
            .child(
                div()
                    .w(px(self.number_width(view)))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(CELL_PADDING_X))
                    .border_r_1()
                    .border_color(theme.border.opacity(0.6))
                    .text_color(theme.text_faint)
                    .children(number.map(|n| SharedString::from(n.to_string()))),
            );
        for column in 0..view.columns {
            // Headers of number columns line up with their values.
            let numeric = view.numeric[column];
            row = row.child(
                div()
                    .w(px(self.column_width(view.column_chars[column])))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(numeric, |cell| cell.justify_end())
                    .px(px(CELL_PADDING_X))
                    .border_r_1()
                    .border_color(theme.border.opacity(0.35))
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .children(cells.get(column).cloned()),
                    ),
            );
        }
        row
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(view) = self.view.clone() else {
            return Vec::new();
        };
        let theme = Theme::of(cx).clone();
        range
            .filter_map(|index| {
                let cells = view.rows.get(index)?;
                Some(
                    self.render_row(&view, Some(index + 1), cells, &theme)
                        .when(index % 2 == 1, |row| row.bg(crate::theme::wash(0.025)))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for TablePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        self.measure(&theme, window);
        let root = div()
            .id("files-table-preview")
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|view, _, window, cx| window.focus(&view.focus, cx)),
            )
            .font_family(theme.font_mono.clone())
            .text_size(px(self.text_size))
            .text_color(theme.text);
        let Some(view) = self.view.clone() else {
            return root.child(centered(
                if self.parse_task.is_some() {
                    "Loading table…"
                } else {
                    ""
                },
                &theme,
            ));
        };
        if view.columns == 0 {
            return root.child(centered("This file has no rows.", &theme));
        }
        let total_width = self.number_width(&view)
            + view
                .column_chars
                .iter()
                .map(|chars| self.column_width(*chars))
                .sum::<f32>();
        let header = self
            .render_row(&view, None, &view.header, &theme)
            .bg(crate::theme::wash(0.05))
            .font_weight(gpui::FontWeight::SEMIBOLD);
        let rows = uniform_list(
            "files-table-rows",
            view.rows.len(),
            cx.processor(Self::render_rows),
        )
        .flex_1()
        .min_h_0()
        .track_scroll(&self.rows_scroll);
        let mut grid = div()
            .id("files-table-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .overflow_x_scroll()
            .track_scroll(&self.horizontal)
            .child(
                div()
                    .flex_none()
                    .w(px(total_width))
                    .min_w_full()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(rows),
            );
        // As in the plain preview: keep vertical wheel gestures for the rows.
        grid.style().restrict_scroll_to_axis = Some(true);
        root.when(self.truncated, |root| {
            root.child(notice(
                "Large file: the table shows only the first rows.".into(),
                &theme,
            ))
        })
        .when(view.total_columns > view.columns, |root| {
            root.child(notice(
                format!(
                    "Wide file: the table shows the first {} of {} columns. Show the raw text for the rest.",
                    view.columns, view.total_columns
                )
                .into(),
                &theme,
            ))
        })
        .child(grid)
    }
}

fn notice(message: SharedString, theme: &Theme) -> gpui::Div {
    div()
        .h(px(28.0))
        .flex_none()
        .px(px(10.0))
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.warning.opacity(0.045))
        .flex()
        .items_center()
        .font_family(theme.font_sans.clone())
        .text_size(px(10.0))
        .text_color(theme.warning_muted)
        .child(message)
}

fn centered(message: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme.font_sans.clone())
        .text_size(px(11.5))
        .text_color(theme.text_muted)
        .child(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(source: &str) -> Vec<Vec<String>> {
        parse(source, ',')
    }

    #[test]
    fn csv_and_tsv_paths_pick_their_delimiter() {
        assert_eq!(delimiter_for("data/Report.CSV"), Some(','));
        assert_eq!(delimiter_for("out.tsv"), Some('\t'));
        assert_eq!(delimiter_for("notes.md"), None);
        assert_eq!(delimiter_for("csv"), None);
    }

    #[test]
    fn quoted_fields_keep_delimiters_quotes_and_line_breaks() {
        assert_eq!(
            rows("name,note\n\"Smith, J\",\"said \"\"hi\"\"\"\n\"a\nb\",x\n"),
            vec![
                vec!["name", "note"],
                vec!["Smith, J", "said \"hi\""],
                vec!["a\nb", "x"],
            ]
        );
    }

    #[test]
    fn crlf_and_a_byte_order_mark_are_not_data() {
        assert_eq!(
            rows("\u{feff}a,b\r\n1,2\r\n\"x\r\ny\",3\r\n"),
            vec![vec!["a", "b"], vec!["1", "2"], vec!["x\r\ny", "3"]]
        );
    }

    #[test]
    fn ragged_rows_and_empty_fields_survive_and_blank_lines_are_skipped() {
        assert_eq!(
            rows("a,b,c\n1\n\n2,,\n,\n3,4,5,6"),
            vec![
                vec!["a", "b", "c"],
                vec!["1"],
                vec!["2", "", ""],
                vec!["", ""],
                vec!["3", "4", "5", "6"],
            ]
        );
    }

    #[test]
    fn stray_quotes_in_unquoted_fields_are_text() {
        assert_eq!(
            rows("5\" screen,ok\n\"closed\"tail,x"),
            vec![vec!["5\" screen", "ok"], vec!["closedtail", "x"]]
        );
    }

    #[test]
    fn an_unterminated_quote_keeps_the_rest_of_the_file_in_one_field() {
        assert_eq!(rows("a,\"open\nb,c"), vec![vec!["a", "open\nb,c"]]);
    }

    #[test]
    fn tsv_splits_on_tabs_only() {
        assert_eq!(
            parse("a\tb, c\n1\t\"2\t3\"\n", '\t'),
            vec![vec!["a", "b, c"], vec!["1", "2\t3"]]
        );
    }

    #[test]
    fn the_view_pads_ragged_rows_sizes_columns_and_finds_numbers() {
        let view = TableView::build(
            "id,name,price\n1,Widget,9.99\n2,A much longer product name here\n10,Gadget,\"1,200\"\n",
            ',',
            false,
        );
        assert_eq!(view.columns, 3);
        assert_eq!(view.header, vec!["id", "name", "price"]);
        assert_eq!(view.rows.len(), 3);
        assert_eq!(
            view.rows[1].len(),
            2,
            "a short row is drawn with empty cells"
        );
        assert_eq!(view.column_chars[0], MIN_COLUMN_CHARS);
        assert_eq!(view.column_chars[1], 31);
        assert_eq!(view.numeric, vec![true, false, true]);
    }

    #[test]
    fn cells_show_line_breaks_and_are_cut_when_long() {
        let long = "x".repeat(MAX_CELL_CHARS + 20);
        let view = TableView::build(&format!("h,i\n\"a\r\nb\",{long}\n"), ',', false);
        assert_eq!(view.rows[0][0], "a↵b");
        assert_eq!(view.rows[0][1].chars().count(), MAX_CELL_CHARS + 1);
        assert!(view.rows[0][1].ends_with('…'));
        assert_eq!(view.column_chars[1], MAX_COLUMN_CHARS);
    }

    #[test]
    fn a_truncated_read_drops_its_partial_last_row() {
        let view = TableView::build("a,b\n1,2\n3,\"cut", ',', true);
        assert_eq!(view.rows.len(), 1);
        let whole = TableView::build("a,b\n1,2\n3,4", ',', false);
        assert_eq!(whole.rows.len(), 2);
    }

    #[test]
    fn a_wide_file_draws_only_the_first_columns() {
        let wide = MAX_COLUMNS * 3;
        let header: Vec<String> = (0..wide).map(|i| format!("c{i}")).collect();
        let values: Vec<String> = (0..wide).map(|i| i.to_string()).collect();
        let source = format!("{}\n{}\nshort\n", header.join(","), values.join(","));
        let view = TableView::build(&source, ',', false);
        assert_eq!(view.total_columns, wide);
        assert_eq!(view.columns, MAX_COLUMNS);
        assert_eq!(view.column_chars.len(), MAX_COLUMNS);
        assert_eq!(view.numeric.len(), MAX_COLUMNS);
        assert_eq!(view.header.len(), MAX_COLUMNS);
        assert!(view.rows.iter().all(|row| row.len() <= MAX_COLUMNS));
        assert_eq!(view.header[MAX_COLUMNS - 1], format!("c{}", MAX_COLUMNS - 1));
        let narrow = TableView::build("a,b\n1,2\n", ',', false);
        assert_eq!((narrow.columns, narrow.total_columns), (2, 2));
    }

    #[test]
    fn an_empty_file_has_no_columns() {
        let view = TableView::build("\u{feff}\n\n", ',', false);
        assert_eq!(view.columns, 0);
        assert!(view.rows.is_empty());
    }
}
