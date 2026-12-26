//! Rebuild Markdown when a transcript selection is copied.
//!
//! Painted elements only know their flat text: a table cell is one string, a
//! list marker is a separate glyph, a code fence is not text at all. Each
//! element therefore carries a [`CopyMeta`] snapshot (block role, list/quote
//! prefix, inline marks). [`format_spans`] turns the selected slices back
//! into Markdown. Spans with no metadata stay a plain newline join, which is
//! what user bubbles and the pre-existing selection tests copy.

use std::cell::RefCell;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

/// One inline marker over a painted element's flat text, in that text's
/// byte coordinates (the same coordinates selection ranges use).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlineMark {
    pub range: Range<usize>,
    pub kind: MarkKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MarkKind {
    Code,
    Bold,
    Italic,
    Strike,
    Link(String),
    Image(String),
}

impl MarkKind {
    fn rank(&self) -> u8 {
        match self {
            MarkKind::Code => 0,
            MarkKind::Bold => 1,
            MarkKind::Italic => 2,
            MarkKind::Strike => 3,
            MarkKind::Link(_) => 4,
            MarkKind::Image(_) => 5,
        }
    }
}

/// A uniform run recorded while flattening, in copy-text coordinates.
#[derive(Clone, Debug)]
pub(crate) struct StylePiece {
    pub range: Range<usize>,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
    pub image: Option<String>,
}

pub(crate) fn marks_from_pieces(pieces: &[StylePiece]) -> Vec<InlineMark> {
    let mut marks = Vec::new();
    merge_flag(&mut marks, pieces, |piece| piece.bold, MarkKind::Bold);
    merge_flag(&mut marks, pieces, |piece| piece.italic, MarkKind::Italic);
    merge_flag(&mut marks, pieces, |piece| piece.code, MarkKind::Code);
    merge_flag(&mut marks, pieces, |piece| piece.strike, MarkKind::Strike);
    merge_labeled(
        &mut marks,
        pieces,
        |piece| piece.link.clone(),
        MarkKind::Link,
    );
    merge_labeled(
        &mut marks,
        pieces,
        |piece| piece.image.clone(),
        MarkKind::Image,
    );
    marks
}

fn merge_flag(
    marks: &mut Vec<InlineMark>,
    pieces: &[StylePiece],
    flag: impl Fn(&StylePiece) -> bool,
    kind: MarkKind,
) {
    let mut current: Option<Range<usize>> = None;
    for piece in pieces {
        if flag(piece) {
            if let Some(range) = current.as_mut()
                && range.end == piece.range.start
            {
                range.end = piece.range.end;
                continue;
            }
            if let Some(range) = current.take() {
                marks.push(InlineMark {
                    range,
                    kind: kind.clone(),
                });
            }
            current = Some(piece.range.clone());
        } else if let Some(range) = current.take() {
            marks.push(InlineMark {
                range,
                kind: kind.clone(),
            });
        }
    }
    if let Some(range) = current {
        marks.push(InlineMark { range, kind });
    }
}

fn merge_labeled(
    marks: &mut Vec<InlineMark>,
    pieces: &[StylePiece],
    label: impl Fn(&StylePiece) -> Option<String>,
    kind: fn(String) -> MarkKind,
) {
    let mut current: Option<(Range<usize>, String)> = None;
    let flush = |marks: &mut Vec<InlineMark>, current: &mut Option<(Range<usize>, String)>| {
        if let Some((range, label)) = current.take() {
            marks.push(InlineMark {
                range,
                kind: kind(label),
            });
        }
    };
    for piece in pieces {
        match (current.as_mut(), label(piece)) {
            (Some((range, previous)), Some(next))
                if range.end == piece.range.start && *previous == next =>
            {
                range.end = piece.range.end;
            }
            (_, Some(next)) => {
                flush(marks, &mut current);
                current = Some((piece.range.clone(), next));
            }
            (_, None) => flush(marks, &mut current),
        }
    }
    flush(marks, &mut current);
}

/// How a painted element participates in a copied selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CopyKind {
    /// Paragraph, heading, list item, or quote. Structure lives in
    /// [`CopyMeta::prefix`] and [`CopyMeta::marker`].
    Flow,
    TableCell {
        table: u64,
        row: u32,
        col: u32,
        header: bool,
    },
    CodeLine {
        fence: u64,
        language: Option<String>,
    },
}

/// Snapshot stored on a selection span. Plain (non-markdown) text leaves
/// [`Self::markdown_block`] false so copy stays a newline join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CopyMeta {
    pub markdown_block: bool,
    pub kind: CopyKind,
    pub prefix: String,
    pub marker: Option<String>,
    pub marks: Vec<InlineMark>,
}

impl CopyMeta {
    fn bare_plain() -> Self {
        Self {
            markdown_block: false,
            kind: CopyKind::Flow,
            prefix: String::new(),
            marker: None,
            marks: Vec::new(),
        }
    }

    /// Shared plain metadata. Paint clones this per element; one `Arc` keeps
    /// that off the allocator.
    pub(crate) fn plain() -> Arc<Self> {
        static PLAIN: OnceLock<Arc<CopyMeta>> = OnceLock::new();
        PLAIN.get_or_init(|| Arc::new(Self::bare_plain())).clone()
    }

    pub(crate) fn is_structurally_plain(&self) -> bool {
        !self.markdown_block
            && self.marks.is_empty()
            && self.prefix.is_empty()
            && self.marker.is_none()
            && matches!(self.kind, CopyKind::Flow)
    }

    pub(crate) fn code_fence(&self) -> Option<u64> {
        match self.kind {
            CopyKind::CodeLine { fence, .. } => Some(fence),
            _ => None,
        }
    }

    pub(crate) fn table_id(&self) -> Option<u64> {
        match self.kind {
            CopyKind::TableCell { table, .. } => Some(table),
            _ => None,
        }
    }

    fn table_row(&self) -> Option<u32> {
        match self.kind {
            CopyKind::TableCell { row, .. } => Some(row),
            _ => None,
        }
    }

    fn table_col(&self) -> Option<u32> {
        match self.kind {
            CopyKind::TableCell { col, .. } => Some(col),
            _ => None,
        }
    }

    fn is_header(&self) -> bool {
        matches!(self.kind, CopyKind::TableCell { header: true, .. })
    }
}

impl Default for CopyMeta {
    fn default() -> Self {
        Self::bare_plain()
    }
}

/// Stable id for one table or fence inside a transcript row.
pub(crate) fn block_id(row_key: &str, discriminant: usize) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in row_key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^ discriminant as u64
}

#[derive(Clone, Debug)]
struct Frame {
    prefix: String,
    marker: Option<String>,
    kind: CopyKind,
}

impl Frame {
    fn plain() -> Self {
        Self {
            prefix: String::new(),
            marker: None,
            kind: CopyKind::Flow,
        }
    }
}

thread_local! {
    static FRAME: RefCell<Frame> = RefCell::new(Frame::plain());
}

/// Restores the previous copy frame when dropped, including on unwind.
/// Callers keep the guard beside the element they are building so the
/// inherited render code does not have to move into a closure.
#[must_use = "the copy frame is restored when this guard drops"]
pub(crate) struct FrameGuard(Option<Frame>);

impl Drop for FrameGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            FRAME.with(|frame| *frame.borrow_mut() = previous);
        }
    }
}

/// Install `kind` as the copy frame for the current element. The previous
/// frame returns when the guard drops.
pub(crate) fn enter_frame(prefix: String, marker: Option<String>, kind: CopyKind) -> FrameGuard {
    let previous = FRAME.with(|frame| {
        frame.replace(Frame {
            prefix,
            marker,
            kind,
        })
    });
    FrameGuard(Some(previous))
}

pub(crate) fn prefix() -> String {
    FRAME.with(|frame| frame.borrow().prefix.clone())
}

pub(crate) fn marker() -> Option<String> {
    FRAME.with(|frame| frame.borrow().marker.clone())
}

/// Markdown copy metadata for the element currently being built. The list or
/// heading marker is taken so a later sibling in the same frame does not
/// repeat it.
pub(crate) fn current_meta(marks: Vec<InlineMark>) -> Arc<CopyMeta> {
    FRAME.with(|frame| {
        let mut frame = frame.borrow_mut();
        Arc::new(CopyMeta {
            markdown_block: true,
            kind: frame.kind.clone(),
            prefix: frame.prefix.clone(),
            marker: frame.marker.take(),
            marks,
        })
    })
}

/// One selected slice plus the metadata captured when it was painted.
pub(crate) struct CopiedSpan<'a> {
    pub text: &'a str,
    pub range: Range<usize>,
    pub copy: &'a CopyMeta,
}

pub(crate) fn format_spans(spans: &[CopiedSpan<'_>]) -> String {
    // A nested block carries its ancestor's indent (`     ```bash`,
    // `      - leaf`). At the root of a paste, four or more spaces are an
    // indented code block. The minimum indent of the whole selection is the
    // wrong cut: a drag that starts in the nested block and ends in a later
    // top-level paragraph includes a prefix of `""`, so nothing is stripped
    // and the fence stays literal. Dedent each chunk by the indent its first
    // span does not share with a selected list opener. Quote markers stay.
    let mut emitted: Vec<Option<String>> = vec![None; spans.len()];
    let mut chunks = Vec::new();
    let mut index = 0;
    while index < spans.len() {
        if let Some(fence) = spans[index].copy.code_fence() {
            let start = index;
            index += 1;
            while spans.get(index).and_then(|span| span.copy.code_fence()) == Some(fence) {
                index += 1;
            }
            let leaves_block = start > 0 || index < spans.len();
            let prefix = emitted_prefix(spans, start, &mut emitted);
            push_chunk(
                &mut chunks,
                format_code(&spans[start..index], &prefix, leaves_block),
            );
            continue;
        }
        if let Some(table) = spans[index].copy.table_id() {
            let start = index;
            index += 1;
            while spans.get(index).and_then(|span| span.copy.table_id()) == Some(table) {
                index += 1;
            }
            let prefix = emitted_prefix(spans, start, &mut emitted);
            push_chunk(&mut chunks, format_table(&spans[start..index], &prefix));
            continue;
        }
        if is_list_item(&spans[index]) {
            let start = index;
            index += 1;
            while spans.get(index).is_some_and(is_list_item) {
                index += 1;
            }
            // One list chunk shares the first item's dedent, so a deeper
            // sibling keeps the indent it had relative to that item.
            let origin = spans[start].copy.prefix.as_str();
            let origin_emitted = emitted_prefix(spans, start, &mut emitted);
            let lines: Vec<String> = spans[start..index]
                .iter()
                .enumerate()
                .map(|(offset, span)| {
                    let prefix = relative_prefix(origin, &origin_emitted, &span.copy.prefix);
                    emitted[start + offset] = Some(prefix.clone());
                    format_flow(span, &prefix)
                })
                .collect();
            push_chunk(&mut chunks, lines.join("\n"));
            continue;
        }
        let prefix = emitted_prefix(spans, index, &mut emitted);
        push_chunk(&mut chunks, format_flow(&spans[index], &prefix));
        index += 1;
    }
    join_chunks(&chunks)
}

/// Blank line between two chunks. Inside a blockquote the blank line keeps a
/// `>` (the shared quote depth), so the paragraphs stay one quote. Anywhere
/// else the chunks are separated by an empty line.
fn join_chunks(chunks: &[String]) -> String {
    let mut out = String::new();
    for (index, chunk) in chunks.iter().enumerate() {
        if index > 0 {
            out.push_str(&chunk_separator(&chunks[index - 1], chunk));
        }
        out.push_str(chunk);
    }
    out
}

fn chunk_separator(prev: &str, next: &str) -> String {
    let prev_line = prev.lines().last().unwrap_or("");
    let next_line = next.lines().next().unwrap_or("");
    match (quote_line(prev_line), quote_line(next_line)) {
        (Some((indent_a, depth_a)), Some((indent_b, depth_b))) if depth_a > 0 && depth_b > 0 => {
            let mut blank = " ".repeat(indent_a.min(indent_b));
            let depth = depth_a.min(depth_b);
            for n in 0..depth {
                if n > 0 {
                    blank.push(' ');
                }
                blank.push('>');
            }
            format!("\n{blank}\n")
        }
        _ => "\n\n".to_string(),
    }
}

/// Leading quote markers on an already-formatted line: indent spaces, then
/// one or more `>` tokens. `None` when the line is not a quote line.
fn quote_line(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index] == b' ' {
        index += 1;
    }
    let indent = index;
    if index >= bytes.len() || bytes[index] != b'>' {
        return None;
    }
    let mut depth = 0;
    loop {
        if index >= bytes.len() || bytes[index] != b'>' {
            break;
        }
        depth += 1;
        index += 1;
        if index < bytes.len() && bytes[index] == b' ' {
            index += 1;
        }
    }
    Some((indent, depth))
}

/// The prefix to write for `index`. A selected list item whose continuation
/// indent covers this span is its opener: keep the indent relative to that
/// item (after the item's own dedent). Otherwise the list indent is an
/// ancestor that was not copied, so only quote markers remain.
fn emitted_prefix(spans: &[CopiedSpan<'_>], index: usize, memo: &mut [Option<String>]) -> String {
    if let Some(done) = &memo[index] {
        return done.clone();
    }
    let prefix = spans[index].copy.prefix.as_str();
    let emitted = if let Some(opener) = list_opener(spans, index) {
        let base = emitted_prefix(spans, opener, memo);
        let opener_prefix = spans[opener].copy.prefix.as_str();
        match prefix.strip_prefix(opener_prefix) {
            Some(relative) => format!("{base}{relative}"),
            None => structural_prefix(prefix),
        }
    } else {
        structural_prefix(prefix)
    };
    memo[index] = Some(emitted.clone());
    emitted
}

/// Earlier selected list item that opened `index`'s indent: the nearest one
/// whose continuation column is a prefix of this span. A later sibling is not
/// an ancestor, so only spans before `index` qualify.
fn list_opener(spans: &[CopiedSpan<'_>], index: usize) -> Option<usize> {
    let prefix = spans[index].copy.prefix.as_str();
    if prefix.is_empty() {
        return None;
    }
    spans
        .iter()
        .enumerate()
        .take(index)
        .filter_map(|(other, span)| {
            let marker = span.copy.marker.as_deref()?;
            if !is_list_marker(marker) {
                return None;
            }
            let continuation = format!("{}{}", span.copy.prefix, " ".repeat(marker.len() + 1));
            prefix
                .starts_with(&continuation)
                .then_some((other, continuation.len()))
        })
        .max_by_key(|(other, length)| (*length, *other))
        .map(|(other, _)| other)
}

fn relative_prefix(origin: &str, origin_emitted: &str, prefix: &str) -> String {
    match prefix.strip_prefix(origin) {
        Some(relative) => format!("{origin_emitted}{relative}"),
        None => structural_prefix(prefix),
    }
}

/// Quote markers (`> `) are part of the copied block. List-indent spaces are
/// not, once the list item that opened them is outside the selection.
fn structural_prefix(prefix: &str) -> String {
    let mut out = String::new();
    let bytes = prefix.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'>' {
            out.push('>');
            index += 1;
            if index < bytes.len() && bytes[index] == b' ' {
                out.push(' ');
                index += 1;
            }
            continue;
        }
        if bytes[index] == b' ' {
            while index < bytes.len() && bytes[index] == b' ' {
                index += 1;
            }
            continue;
        }
        out.push_str(&prefix[index..]);
        break;
    }
    out
}

fn push_chunk(chunks: &mut Vec<String>, chunk: String) {
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
}

fn is_list_marker(marker: &str) -> bool {
    // A nested list that is the first child of an item absorbs the outer
    // marker (`- -`, `1. -`). Each token is still a list marker.
    marker.split(' ').any(is_list_marker_token) || marker.starts_with("- [")
}

fn is_list_marker_token(marker: &str) -> bool {
    if marker.is_empty() {
        return false;
    }
    if marker == "-" || marker.starts_with("- [") {
        return true;
    }
    let Some((number, rest)) = marker.split_once('.') else {
        return false;
    };
    rest.is_empty() && !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_list_item(span: &CopiedSpan<'_>) -> bool {
    matches!(span.copy.kind, CopyKind::Flow)
        && span.copy.marker.as_deref().is_some_and(is_list_marker)
}

fn format_flow(span: &CopiedSpan<'_>, prefix: &str) -> String {
    let body = apply_marks(span.text, span.range.clone(), &span.copy.marks);
    // A drag that starts inside the element copies that first line as a
    // fragment. Later lines of the same element are whole, so a blockquote
    // hard break keeps its `>` and a list hard break keeps its continuation
    // indent.
    if span.range.start > 0 {
        let Some((first, rest)) = body.split_once('\n') else {
            return body;
        };
        if rest.is_empty() {
            return first.to_string();
        }
        let continuation = match span.copy.marker.as_deref() {
            Some(marker) => format!("{prefix}{}", " ".repeat(marker.len() + 1)),
            None => prefix.to_string(),
        };
        let continued = prefix_block(&continuation, None, rest);
        if continued.is_empty() {
            return first.to_string();
        }
        return format!("{first}\n{continued}");
    }
    prefix_block(prefix, span.copy.marker.as_deref(), &body)
}

fn prefix_block(prefix: &str, marker: Option<&str>, body: &str) -> String {
    let mut lines = body.split('\n');
    let first = lines.next().unwrap_or("");
    let mut out = String::new();
    out.push_str(prefix);
    let continuation = if let Some(marker) = marker {
        out.push_str(marker);
        if !first.is_empty() {
            out.push(' ');
        }
        format!("{prefix}{}", " ".repeat(marker.len() + 1))
    } else {
        prefix.to_string()
    };
    out.push_str(first);
    for line in lines {
        out.push('\n');
        if line.is_empty() {
            if prefix.contains('>') {
                out.push_str(prefix.trim_end());
            }
        } else {
            out.push_str(&continuation);
            out.push_str(line);
        }
    }
    out
}

fn format_code(spans: &[CopiedSpan<'_>], prefix: &str, leaves_block: bool) -> String {
    let body = spans.iter().map(slice_text).collect::<Vec<_>>().join("\n");
    // A selection that stays on one code line is the text itself, so a
    // double-clicked word pastes into a terminal. Fences come back when the
    // selection covers more than one line, or continues outside the block.
    if spans.len() <= 1 && !leaves_block {
        // The selection never left this line, so the paste is the text alone.
        // A list marker here turns a double-clicked word into "- code" and a
        // whole-line drag into a bullet. The marker is written below, on the
        // fence, only once the selection leaves the block.
        return body;
    }
    let marker = marker_at_line_start(spans);
    let body_prefix = match marker {
        Some(marker) => format!("{prefix}{}", " ".repeat(marker.len() + 1)),
        None => prefix.to_string(),
    };
    let language = spans.iter().find_map(|span| match &span.copy.kind {
        CopyKind::CodeLine { language, .. } => language.as_deref().filter(|lang| !lang.is_empty()),
        _ => None,
    });
    let fence = "`".repeat(longest_backtick_run(&body).max(3));
    let mut out = String::new();
    let opening = match (marker, language) {
        (Some(marker), Some(language)) => format!("{marker} {fence}{language}"),
        (Some(marker), None) => format!("{marker} {fence}"),
        (None, Some(language)) => format!("{fence}{language}"),
        (None, None) => fence.clone(),
    };
    write_prefixed_line(&mut out, prefix, &opening);
    if body.is_empty() {
        write_prefixed_line(&mut out, &body_prefix, "");
    } else {
        for line in body.split('\n') {
            write_prefixed_line(&mut out, &body_prefix, line);
        }
    }
    write_prefixed_line(&mut out, &body_prefix, &fence);
    out
}

/// List marker copied with the first line, and only when that line is copied
/// from its start. A mid-line drag is a fragment and does not repeat it.
fn marker_at_line_start<'a>(spans: &'a [CopiedSpan<'a>]) -> Option<&'a str> {
    let first = spans.first()?;
    if first.range.start != 0 {
        return None;
    }
    first
        .copy
        .marker
        .as_deref()
        .filter(|marker| is_list_marker(marker))
}

fn write_prefixed_line(out: &mut String, prefix: &str, line: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    if line.is_empty() {
        return;
    }
    out.push_str(prefix);
    out.push_str(line);
}

fn format_table(spans: &[CopiedSpan<'_>], prefix: &str) -> String {
    let mut rows: Vec<Vec<&CopiedSpan<'_>>> = Vec::new();
    for span in spans {
        let row = span.copy.table_row();
        if rows
            .last()
            .and_then(|cells| cells.first())
            .and_then(|cell| cell.copy.table_row())
            != row
        {
            rows.push(Vec::new());
        }
        rows.last_mut().unwrap().push(span);
    }
    for row in &mut rows {
        row.sort_by_key(|cell| cell.copy.table_col().unwrap_or(0));
    }

    let mut lines = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        if row_is_whole(&rows[index]) {
            let start = index;
            index += 1;
            while rows.get(index).is_some_and(|row| row_is_whole(row)) {
                index += 1;
            }
            lines.extend(pipe_rows(&rows[start..index], prefix));
        } else if rows[index].iter().any(|cell| cell.copy.is_header())
            && rows[index + 1..].iter().any(|row| row_is_whole(row))
        {
            // A partial header still heads the table. Dropping it to loose
            // lines makes `pipe_rows` promote the first data row.
            let start = index;
            index += 1;
            while rows.get(index).is_some_and(|row| row_is_whole(row)) {
                index += 1;
            }
            lines.extend(pipe_rows(&rows[start..index], prefix));
        } else {
            for cell in &rows[index] {
                lines.push(apply_marks(cell.text, cell.range.clone(), &cell.copy.marks));
            }
            index += 1;
        }
    }
    lines.join("\n")
}

fn row_is_whole(row: &[&CopiedSpan<'_>]) -> bool {
    !row.is_empty() && row.iter().all(|cell| cell_is_whole(cell))
}

fn cell_is_whole(span: &CopiedSpan<'_>) -> bool {
    span.range.start == 0 && span.range.end == span.text.len()
}

fn pipe_rows(rows: &[Vec<&CopiedSpan<'_>>], prefix: &str) -> Vec<String> {
    let width = rows
        .iter()
        .flat_map(|row| row.iter())
        .filter_map(|cell| cell.copy.table_col())
        .max()
        .map(|col| col as usize + 1)
        .unwrap_or(0);
    let has_header = rows
        .iter()
        .any(|row| row.iter().any(|cell| cell.copy.is_header()));
    let marker = rows.first().and_then(|row| row_marker(row));
    let continuation = match marker {
        Some(marker) => format!("{prefix}{}", " ".repeat(marker.len() + 1)),
        None => prefix.to_string(),
    };
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let line_prefix = if index == 0 {
            prefix
        } else {
            continuation.as_str()
        };
        let line_marker = if index == 0 { marker } else { None };
        lines.push(pipe_line(row, width, line_prefix, line_marker));
        let header_row = row.iter().any(|cell| cell.copy.is_header());
        if (has_header && header_row) || (!has_header && index == 0) {
            lines.push(separator_line(width, continuation.as_str()));
        }
    }
    lines
}

fn row_marker<'a>(row: &[&CopiedSpan<'a>]) -> Option<&'a str> {
    row.iter()
        .find(|cell| cell.copy.table_col() == Some(0) && cell.range.start == 0)
        .and_then(|cell| cell.copy.marker.as_deref())
        .filter(|marker| is_list_marker(marker))
}

fn pipe_line(row: &[&CopiedSpan<'_>], width: usize, prefix: &str, marker: Option<&str>) -> String {
    let mut cells = vec![String::new(); width];
    for cell in row {
        let col = cell.copy.table_col().unwrap_or(0) as usize;
        if col >= width {
            continue;
        }
        cells[col] = escape_cell(&apply_marks(
            cell.text,
            cell.range.clone(),
            &cell.copy.marks,
        ));
    }
    match marker {
        Some(marker) => format!("{prefix}{marker} | {} |", cells.join(" | ")),
        None => format!("{prefix}| {} |", cells.join(" | ")),
    }
}

fn separator_line(width: usize, prefix: &str) -> String {
    let cells = vec!["---"; width.max(1)];
    format!("{prefix}| {} |", cells.join(" | "))
}

fn escape_cell(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', " ")
}

fn slice_text<'a>(span: &CopiedSpan<'a>) -> &'a str {
    let end = span.range.end.min(span.text.len());
    let start = span.range.start.min(end);
    let start = floor_char(span.text, start);
    let end = floor_char(span.text, end);
    &span.text[start..end]
}

struct OpenMark {
    open: String,
    close: String,
    end: usize,
}

fn apply_marks(text: &str, range: Range<usize>, marks: &[InlineMark]) -> String {
    if range.start >= range.end || text.is_empty() {
        return String::new();
    }
    let end = floor_char(text, range.end.min(text.len()));
    let start = floor_char(text, range.start.min(end));
    if start >= end {
        return String::new();
    }

    struct Clipped {
        range: Range<usize>,
        kind: MarkKind,
    }
    let clipped: Vec<Clipped> = marks
        .iter()
        .filter_map(|mark| {
            let from = floor_char(text, mark.range.start.clamp(start, end));
            let to = floor_char(text, mark.range.end.clamp(start, end));
            if from >= to {
                return None;
            }
            // Whitespace at a mark's edge belongs outside the markers
            // (`**hello** `, not `**hello **`).
            let range = trim_mark_edges(text, from, to);
            (!range.is_empty()).then(|| Clipped {
                range,
                kind: mark.kind.clone(),
            })
        })
        .collect();

    let mut bounds = vec![start, end];
    for mark in &clipped {
        bounds.push(mark.range.start);
        bounds.push(mark.range.end);
    }
    bounds.sort_unstable();
    bounds.dedup();

    let mut active: Vec<OpenMark> = Vec::new();
    let mut out = String::new();
    for (index, &position) in bounds.iter().enumerate() {
        close_ended(&mut active, &mut out, position);
        let mut starting: Vec<&Clipped> = clipped
            .iter()
            .filter(|mark| mark.range.start == position)
            .collect();
        starting.sort_by_key(|mark| std::cmp::Reverse(mark.kind.rank()));
        for mark in starting {
            let (open, close) = delimiters(&mark.kind, &text[mark.range.clone()]);
            out.push_str(&open);
            active.push(OpenMark {
                open,
                close,
                end: mark.range.end,
            });
        }
        if let Some(&next) = bounds.get(index + 1) {
            out.push_str(&text[position..next]);
        }
    }
    for open in active.iter().rev() {
        out.push_str(&open.close);
    }
    out
}

fn close_ended(active: &mut Vec<OpenMark>, out: &mut String, position: usize) {
    while active.iter().any(|mark| mark.end == position) {
        let mut reopen: Vec<OpenMark> = Vec::new();
        loop {
            let Some(end) = active.last().map(|mark| mark.end) else {
                return;
            };
            let top = active.pop().unwrap();
            out.push_str(&top.close);
            if end == position {
                for mark in reopen.into_iter().rev() {
                    out.push_str(&mark.open);
                    active.push(mark);
                }
                break;
            }
            reopen.push(top);
        }
    }
}

fn trim_mark_edges(text: &str, mut start: usize, mut end: usize) -> Range<usize> {
    while start < end {
        let ch = text[start..].chars().next().unwrap();
        if !ch.is_whitespace() {
            break;
        }
        start += ch.len_utf8();
    }
    while end > start {
        let ch = text[..end].chars().next_back().unwrap();
        if !ch.is_whitespace() {
            break;
        }
        end -= ch.len_utf8();
    }
    start..end
}

fn delimiters(kind: &MarkKind, content: &str) -> (String, String) {
    match kind {
        MarkKind::Bold => ("**".to_string(), "**".to_string()),
        MarkKind::Italic => ("*".to_string(), "*".to_string()),
        MarkKind::Strike => ("~~".to_string(), "~~".to_string()),
        // A link whose label is the destination is an autolink. `[url](url)`
        // pastes as a labeled link and doubles the address.
        MarkKind::Link(url) if url == content => (String::new(), String::new()),
        MarkKind::Link(url) => ("[".to_string(), format!("]({url})")),
        MarkKind::Image(source) => ("![".to_string(), format!("]({source})")),
        MarkKind::Code => code_delimiters(content),
    }
}

fn code_delimiters(content: &str) -> (String, String) {
    if !content.contains('`') {
        return ("`".to_string(), "`".to_string());
    }
    let fence = "`".repeat(longest_backtick_run(content) + 1);
    if content.starts_with('`') || content.ends_with('`') {
        (format!("{fence} "), format!(" {fence}"))
    } else {
        (fence.clone(), fence)
    }
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for byte in text.bytes() {
        if byte == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

fn floor_char(text: &str, mut index: usize) -> usize {
    if index > text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
