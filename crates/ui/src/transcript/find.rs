//! Find in chat (Q7): `mod-f` opens a find bar over the transcript.
//!
//! The transcript is virtualized, so searching what is on screen would miss
//! almost everything. The search runs over the transcript's row model instead
//! ([`super::Row`], built from the session doc's entries), which holds every
//! message whether or not its row was ever laid out:
//!
//! - **Index.** Each row contributes case-folded text segments: the user
//!   bubble, a Markdown block (prose, table cells and code lines, in render
//!   order), and per tool chip its full invocation and its output or thought.
//!   Segments are cached per row id and version, so a streaming reply only
//!   re-indexes the rows that changed. Compact mode drops a closed work fold's
//!   body rows from the list; they are read back from the row cache.
//! - **Search.** One substring scan per segment on each keystroke, with no
//!   allocation per match until [`MATCH_CAP`]. The counter counts on past it.
//! - **Highlight.** Paint-only, beside the selection wash: every painted text
//!   element of this transcript washes its own occurrences, and the element
//!   that owns the active match paints that one stronger. Segments and painted
//!   elements share their key prefixes (`{row}:` and `{row}-code` for Markdown
//!   and user rows, `{row}#d{chip}-call-` / `-out-` for a chip's lines), so
//!   the active match is the n-th occurrence inside its scope in paint order,
//!   which is the order the index reads it in.
//! - **Reveal.** Going to a match opens the tool fold, chip, compact fold or
//!   long user bubble it is in, scrolls its row into view if it isn't laid
//!   out, then corrects by the painted rectangle so a match deep inside a
//!   tall row lands inside the viewport too.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, Focusable as _, Hsla, ListOffset,
    Pixels, SharedString, Subscription, Window, actions, canvas, div, point, prelude::*, px,
};

use super::{Row, RowKind, ToolDetail, ToolItem, Transcript, is_spawn_link, tool_group_collapses};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::markdown::parser::{Block, InlineRun};
use crate::theme::Theme;

actions!(
    transcript_find,
    [
        /// Open the find bar over the selected chat (or select its query).
        FindInChat,
        /// Go to the next match (`mod-g`, `enter` in the bar).
        FindNext,
        /// Go to the previous match (`mod-shift-g`, `shift-enter`).
        FindPrevious
    ]
);

/// Key context of the find bar.
pub const KEY_CONTEXT: &str = "TranscriptFind";

/// Matches kept for navigation. Past it the bar counts on ("1 of 10,000+").
pub const MATCH_CAP: usize = 10_000;

/// Paint attempts a reveal waits for the active match to show up in.
const REVEAL_ATTEMPTS: u8 = 6;

/// Width of the bar.
pub const BAR_WIDTH: f32 = 360.0;
const BAR_HEIGHT: f32 = 40.0;

// ---------------------------------------------------------------------------
// Case folding and matching
// ---------------------------------------------------------------------------

/// Fold `text` for matching: per-character lowercase, so it agrees with
/// [`match_ranges`] byte for byte (`str::to_lowercase` would treat a final
/// sigma differently).
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        out.extend(ch.to_lowercase());
    }
    out
}

/// The folded needle for a typed query. The bar is one line, but a pasted
/// query can carry line breaks; no painted element spans lines, so they turn
/// into spaces.
pub fn needle(query: &str) -> String {
    fold(&query.replace(['\r', '\n'], " "))
}

/// Byte ranges in `text` of the non-overlapping, case-insensitive matches of
/// `needle` (already [`fold`]ed).
pub fn match_ranges(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    if text.is_ascii() {
        let folded = text.to_ascii_lowercase();
        return folded
            .match_indices(needle)
            .map(|(start, hit)| start..start + hit.len())
            .collect();
    }
    let mut folded = String::with_capacity(text.len());
    // For each folded byte, the start of the character it came from.
    let mut origin: Vec<usize> = Vec::with_capacity(text.len() + 1);
    for (ix, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            let before = folded.len();
            folded.push(lower);
            origin.extend(std::iter::repeat_n(ix, folded.len() - before));
        }
    }
    let end_of = |folded_end: usize| -> usize {
        if folded_end >= folded.len() {
            return text.len();
        }
        let ix = origin[folded_end];
        if folded_end > 0 && origin[folded_end - 1] == ix {
            // The match ends inside one character's expansion: cover it.
            ix + text[ix..].chars().next().map_or(0, char::len_utf8)
        } else {
            ix
        }
    };
    folded
        .match_indices(needle)
        .map(|(start, hit)| origin[start]..end_of(start + hit.len()))
        .collect()
}

/// Matches of `needle` in a folded segment (the same count [`match_ranges`]
/// finds in the original).
fn count_in(folded: &str, needle: &str) -> usize {
    folded.matches(needle).count()
}

// ---------------------------------------------------------------------------
// Index
// ---------------------------------------------------------------------------

/// Which painted text elements a segment's matches show up in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// A Markdown or user row: keys `{row}:…` and `{row}-code…`.
    Row(SharedString),
    /// A tool chip's lines: keys that start with this prefix.
    Prefix(Arc<str>),
}

impl Scope {
    pub fn owns(&self, key: &str) -> bool {
        match self {
            Scope::Row(row) => key
                .strip_prefix(row.as_ref())
                .is_some_and(|rest| rest.starts_with(':') || rest.starts_with("-code")),
            Scope::Prefix(prefix) => key.starts_with(prefix.as_ref()),
        }
    }
}

/// What has to open for a match to be seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reveal {
    /// The tool group's fold (`folds`, keyed by row id).
    pub group: Option<SharedString>,
    /// The chip's own fold (`tool_details`, `{row}#d{chip}`).
    pub detail: Option<SharedString>,
    /// The compact work fold the row sits under.
    pub compact: Option<SharedString>,
    /// A user bubble, which clips past five lines.
    pub user: bool,
}

/// One searchable run of text. A segment never spans two scopes, and its
/// matches are numbered within the scope in paint order.
#[derive(Debug, Clone)]
pub struct Segment {
    pub scope: Scope,
    /// The original text (for match offsets on navigation).
    pub text: Arc<str>,
    folded: Box<str>,
    pub reveal: Reveal,
}

impl Segment {
    fn new(scope: Scope, text: String, reveal: Reveal) -> Option<Self> {
        if text.trim().is_empty() {
            return None;
        }
        Some(Self {
            scope,
            folded: fold(&text).into_boxed_str(),
            text: text.into(),
            reveal,
        })
    }
}

/// One row's segments, in transcript order.
#[derive(Debug, Clone)]
pub struct IndexedRow {
    pub id: SharedString,
    pub segments: Arc<[Segment]>,
}

/// The searchable text of a transcript, cached per row.
#[derive(Default)]
pub struct FindIndex {
    pub rows: Vec<IndexedRow>,
    cache: HashMap<SharedString, (u64, Arc<[Segment]>)>,
}

/// A row to index: the row, the chips' effective details (a fetched full
/// output replaces the doc's summary), and a hash of those details.
pub struct IndexInput<'a> {
    pub row: &'a Row,
    pub details: Vec<Option<Arc<ToolDetail>>>,
    pub detail_key: u64,
    pub compact_mode: bool,
}

impl FindIndex {
    /// Rebuild from rows in transcript order, reusing unchanged rows.
    pub fn rebuild<'a>(&mut self, rows: impl IntoIterator<Item = IndexInput<'a>>) {
        let mut cache = HashMap::with_capacity(self.cache.len());
        self.rows.clear();
        for input in rows {
            let key = input.row.version ^ input.detail_key.rotate_left(17);
            let segments = match self.cache.remove(&input.row.id) {
                Some((cached, segments)) if cached == key => segments,
                _ => Arc::from(row_segments(&input)),
            };
            if !segments.is_empty() {
                self.rows.push(IndexedRow {
                    id: input.row.id.clone(),
                    segments: segments.clone(),
                });
            }
            cache.insert(input.row.id.clone(), (key, segments));
        }
        self.cache = cache;
    }

    pub fn segment(&self, found: FindMatch) -> Option<(&IndexedRow, &Segment)> {
        let row = self.rows.get(found.row as usize)?;
        Some((row, row.segments.get(found.segment as usize)?))
    }
}

/// The segments one row contributes.
pub fn row_segments(input: &IndexInput) -> Vec<Segment> {
    let row = input.row;
    let compact = Reveal {
        compact: row.compact_fold.clone(),
        ..Default::default()
    };
    match &row.kind {
        RowKind::User { text, .. } => Segment::new(
            Scope::Row(row.id.clone()),
            text.to_string(),
            Reveal {
                user: true,
                ..compact
            },
        )
        .into_iter()
        .collect(),
        RowKind::Markdown { tree, block_ix } | RowKind::LiveMarkdown { tree, block_ix } => {
            let Some(top) = tree.blocks.get(*block_ix) else {
                return Vec::new();
            };
            let mut text = String::new();
            block_text(&top.block, &mut text);
            Segment::new(Scope::Row(row.id.clone()), text, compact)
                .into_iter()
                .collect()
        }
        RowKind::ToolGroup {
            tools,
            compact_shell: false,
            ..
        } => {
            let group = (input.compact_mode || tool_group_collapses(tools)).then(|| row.id.clone());
            let mut out = Vec::new();
            for (ix, tool) in tools.iter().enumerate() {
                if is_spawn_link(tool) {
                    continue;
                }
                let key = format!("{}#d{ix}", row.id);
                let reveal = Reveal {
                    group: group.clone(),
                    detail: Some(key.clone().into()),
                    compact: row.compact_fold.clone(),
                    user: false,
                };
                let detail = input.details.get(ix).cloned().flatten();
                for (suffix, detail) in [
                    ("call", tool.invocation.clone()),
                    ("out", detail.or_else(|| tool.detail.clone())),
                ] {
                    let Some(detail) = detail else {
                        continue;
                    };
                    let mut text = String::new();
                    detail_text(&detail, &mut text);
                    out.extend(Segment::new(
                        Scope::Prefix(format!("{key}-{suffix}-").into()),
                        text,
                        reveal.clone(),
                    ));
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn runs_text(runs: &[InlineRun], out: &mut String) {
    for run in runs {
        out.push_str(&run.text);
    }
}

/// A block's text in render (paint) order. Elements are separated by a line
/// break, which no needle contains, so no match spans two elements.
fn block_text(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => {
            runs_text(runs, out);
            out.push('\n');
        }
        Block::CodeBlock { code, .. } => {
            out.push_str(code);
            out.push('\n');
        }
        Block::BlockQuote { children } => {
            for child in children {
                block_text(child, out);
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for child in item {
                    block_text(child, out);
                }
            }
        }
        Block::Table { header, rows, .. } => {
            for cell in header.iter().chain(rows.iter().flatten()) {
                runs_text(cell, out);
                out.push('\n');
            }
        }
        // Display math paints a typeset formula, not its source.
        Block::Math { .. } | Block::Rule => {}
    }
}

/// A chip detail's lines as `detail_body` paints them.
fn detail_text(detail: &ToolDetail, out: &mut String) {
    match detail {
        ToolDetail::Output { lines, .. } => {
            for line in lines {
                out.push_str(line);
                out.push('\n');
            }
        }
        ToolDetail::Thought { lines, .. } => {
            for line in lines {
                runs_text(line, out);
                out.push('\n');
            }
        }
        ToolDetail::Stats { stats } => {
            for stat in stats.iter() {
                out.push_str(&stat.path);
                out.push('\n');
            }
        }
        // Inline diffs paint through the changes pane, outside the find wash.
        ToolDetail::Diff { .. } => {}
    }
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// One match: a segment of the index and the occurrence within it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindMatch {
    pub row: u32,
    pub segment: u32,
    pub nth: u32,
}

#[derive(Debug, Default, Clone)]
pub struct FindResults {
    /// At most [`MATCH_CAP`], in transcript order.
    pub matches: Vec<FindMatch>,
    /// Every match, past the cap too.
    pub total: usize,
}

pub fn search(index: &FindIndex, needle: &str) -> FindResults {
    let mut results = FindResults::default();
    if needle.is_empty() {
        return results;
    }
    for (row_ix, row) in index.rows.iter().enumerate() {
        for (seg_ix, segment) in row.segments.iter().enumerate() {
            if results.matches.len() >= MATCH_CAP {
                results.total += count_in(&segment.folded, needle);
                continue;
            }
            for (nth, _) in segment.folded.match_indices(needle).enumerate() {
                results.total += 1;
                if results.matches.len() < MATCH_CAP {
                    results.matches.push(FindMatch {
                        row: row_ix as u32,
                        segment: seg_ix as u32,
                        nth: nth as u32,
                    });
                }
            }
        }
    }
    results
}

/// "3 of 12", "No results", "1 of 10,000+".
pub fn count_label(active: Option<usize>, results: &FindResults, query_empty: bool) -> String {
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

/// The index of `matches` to start at: the first match in or after
/// `first_row` (the row at the viewport top), wrapping to the first.
pub fn first_from(matches: &[FindMatch], first_row: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(
        matches
            .iter()
            .position(|found| found.row as usize >= first_row)
            .unwrap_or(0),
    )
}

/// Step from `active` by one, wrapping both ways.
pub fn step(active: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match active {
        None if forward => 0,
        None => len - 1,
        Some(ix) if forward => (ix + 1) % len,
        Some(ix) => (ix + len - 1) % len,
    })
}

// ---------------------------------------------------------------------------
// Paint
// ---------------------------------------------------------------------------

struct PaintState {
    surface: u64,
    needle: String,
    active: Option<(Scope, usize)>,
    /// Occurrences of the active scope painted so far this frame.
    seen: usize,
    active_rect: Option<Bounds<Pixels>>,
    wash: Hsla,
    active_wash: Hsla,
    active_border: Hsla,
}

thread_local! {
    static PAINT: RefCell<Option<PaintState>> = const { RefCell::new(None) };
}

/// The wash every match gets, the active one's, and the active one's
/// outline. The outline, not a heavier fill, marks the active match, so faint
/// tool output stays readable under it.
pub fn washes(theme: &Theme) -> (Hsla, Hsla, Hsla) {
    (
        theme.warning.opacity(0.24),
        theme.warning.opacity(0.42),
        theme.warning.opacity(0.95),
    )
}

/// Start this surface's find paint for the frame (`None` turns it off).
type FrameFind = (String, Option<(Scope, usize)>, (Hsla, Hsla, Hsla));

fn begin_frame(surface: u64, find: Option<FrameFind>) {
    PAINT.with(|paint| {
        let mut paint = paint.borrow_mut();
        match find {
            Some((needle, active, (wash, active_wash, active_border))) => {
                *paint = Some(PaintState {
                    surface,
                    needle,
                    active,
                    seen: 0,
                    active_rect: None,
                    wash,
                    active_wash,
                    active_border,
                })
            }
            None => {
                if paint.as_ref().is_some_and(|state| state.surface == surface) {
                    *paint = None;
                }
            }
        }
    });
}

fn take_active_rect(surface: u64) -> Option<Bounds<Pixels>> {
    PAINT.with(|paint| {
        paint
            .borrow_mut()
            .as_mut()
            .filter(|state| state.surface == surface)
            .and_then(|state| state.active_rect.take())
    })
}

/// Paint the find washes for one text element: `text` is what the element's
/// key indexes (the original text when labels replaced some of it) and
/// `displayed` maps its ranges onto the laid-out text. Called from the text
/// underlays in `markdown/render.rs`, before the selection wash.
pub(crate) fn paint_matches(
    window: &mut Window,
    surface: u64,
    key: &str,
    text: &str,
    layout: &gpui::TextLayout,
    displayed: &dyn Fn(Range<usize>) -> Range<usize>,
) {
    PAINT.with(|paint| {
        let mut paint = paint.borrow_mut();
        let Some(state) = paint.as_mut().filter(|state| state.surface == surface) else {
            return;
        };
        let ranges = match_ranges(text, &state.needle);
        if ranges.is_empty() {
            return;
        }
        let active_nth = state
            .active
            .as_ref()
            .filter(|(scope, _)| scope.owns(key))
            .map(|(_, nth)| *nth);
        for (ix, range) in ranges.iter().enumerate() {
            let active = active_nth == Some(state.seen + ix);
            let rects =
                crate::markdown::render::range_rects(layout, &displayed(range.clone()), 1.0, 1.0);
            if active && let Some(first) = rects.first() {
                state.active_rect = Some(*first);
            }
            for rect in rects {
                window.paint_quad(gpui::quad(
                    rect,
                    px(3.0),
                    if active {
                        state.active_wash
                    } else {
                        state.wash
                    },
                    px(if active { 1.0 } else { 0.0 }),
                    if active {
                        state.active_border
                    } else {
                        gpui::transparent_black()
                    },
                    gpui::BorderStyle::default(),
                ));
            }
        }
        if active_nth.is_some() {
            state.seen += ranges.len();
        }
    });
}

/// How far to scroll so `rect` sits inside `band` (window coordinates), or
/// `None` when it already does. A match out of view lands a third of the way
/// down the band.
pub fn reveal_delta(rect: Bounds<Pixels>, band: Bounds<Pixels>) -> Option<f32> {
    let top = f32::from(rect.origin.y);
    let bottom = top + f32::from(rect.size.height);
    let band_top = f32::from(band.origin.y);
    let band_bottom = band_top + f32::from(band.size.height);
    if top >= band_top && bottom <= band_bottom {
        return None;
    }
    let target = band_top + (band_bottom - band_top) / 3.0;
    Some(top - target)
}

// ---------------------------------------------------------------------------
// The bar's state on a transcript
// ---------------------------------------------------------------------------

pub struct FindBar {
    input: Entity<ComposerInput>,
    /// Folded needle of the current query.
    needle: String,
    index: FindIndex,
    results: FindResults,
    active: Option<usize>,
    /// `Transcript::rows_revision` the index was built at.
    indexed_revision: u64,
    /// The chat the bar was opened in; switching chats closes it.
    chat_id: Option<String>,
    /// Paints left to wait for the active match to show up and be placed.
    reveal_attempts: u8,
    /// Last search and index times, for the fixture's measurement.
    pub last_search: Duration,
    pub last_index: Duration,
    return_focus: Option<FocusHandle>,
    _events: Subscription,
}

impl FindBar {
    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).text().to_string()
    }

    pub fn results(&self) -> &FindResults {
        &self.results
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }
}

impl Transcript {
    pub fn find_is_open(&self) -> bool {
        self.find.is_some()
    }

    pub fn find_bar(&self) -> Option<&FindBar> {
        self.find.as_ref()
    }

    /// `mod-f`: open the bar, or select its query when it is open.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat_id.is_none() && self.doc_override.is_none() {
            return;
        }
        if self.find.is_none() {
            let input = cx.new(|cx| {
                // Text-editing keys only: enter and escape bubble to the bar.
                ComposerInput::with_context("Find in session", "PaletteSearch", cx)
                    .with_text_metrics(13.0, 18.0)
            });
            let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                if matches!(event, ComposerInputEvent::Edited) {
                    this.find_query_changed(cx);
                }
            });
            self.find = Some(FindBar {
                input,
                needle: String::new(),
                index: FindIndex::default(),
                results: FindResults::default(),
                active: None,
                indexed_revision: self.rows_revision.wrapping_sub(1),
                chat_id: self.chat_id.clone(),
                reveal_attempts: 0,
                last_search: Duration::ZERO,
                last_index: Duration::ZERO,
                return_focus: window.focused(cx),
                _events: events,
            });
        }
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let input = find.input.clone();
        input.update(cx, |input, cx| input.select_all_text(cx));
        // The bar mounts with this render: focus it once it has a frame.
        let transcript = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            if transcript
                .read_with(cx, |this, _| this.find.is_some())
                .unwrap_or(false)
            {
                let focus = input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
        });
        cx.notify();
    }

    /// `escape`: close the bar and hand focus back.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = self.find.take() else {
            return;
        };
        if let Some(focus) = find.return_focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Set the query (the fixture and tests type through this).
    pub fn set_find_query(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let input = find.input.clone();
        input.update(cx, |input, cx| input.set_text(query.to_string(), cx));
        self.find_query_changed(cx);
    }

    /// `enter` / `mod-g` (forward), `shift-enter` / `mod-shift-g`.
    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.active = step(find.active, find.results.matches.len(), forward);
        self.reveal_find_match(cx);
    }

    fn find_query_changed(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let needle = needle(&find.query(cx));
        self.refresh_find_index(cx);
        let top_row = self.list.logical_scroll_top().item_ix;
        let top_id = self.rows.get(top_row).map(|row| row.id.clone());
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if needle == find.needle {
            return;
        }
        find.needle = needle;
        let started = Instant::now();
        find.results = search(&find.index, &find.needle);
        find.last_search = started.elapsed();
        // Start at the first match from the viewport top down.
        let first_row = top_id
            .and_then(|id| find.index.rows.iter().position(|row| row.id == id))
            .unwrap_or(0);
        find.active = first_from(&find.results.matches, first_row);
        self.reveal_find_match(cx);
        cx.notify();
    }

    /// Re-index after the rows changed (a streamed reply, a fold that
    /// mounted rows) and re-run the search, keeping the active match.
    pub(super) fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        if find.chat_id != self.chat_id {
            self.find = None;
            return;
        }
        if find.indexed_revision == self.rows_revision {
            return;
        }
        let previous = find
            .active
            .and_then(|ix| find.results.matches.get(ix).copied())
            .and_then(|found| {
                let (row, segment) = find.index.segment(found)?;
                Some((row.id.clone(), segment.scope.clone(), found.nth))
            });
        self.refresh_find_index(cx);
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.needle.is_empty() {
            return;
        }
        let started = Instant::now();
        find.results = search(&find.index, &find.needle);
        find.last_search = started.elapsed();
        find.active = previous
            .and_then(|(row_id, scope, nth)| {
                find.results.matches.iter().position(|found| {
                    find.index.segment(*found).is_some_and(|(row, segment)| {
                        row.id == row_id && segment.scope == scope && found.nth == nth
                    })
                })
            })
            .or_else(|| (!find.results.matches.is_empty()).then_some(0));
    }

    fn refresh_find_index(&mut self, _cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        if find.indexed_revision == self.rows_revision {
            return;
        }
        let started = Instant::now();
        let mut index = self
            .find
            .as_mut()
            .map(|find| std::mem::take(&mut find.index))
            .unwrap_or_default();
        index.rebuild(self.find_index_inputs());
        let revision = self.rows_revision;
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.index = index;
        find.indexed_revision = revision;
        find.last_index = started.elapsed();
    }

    /// The rows to index, with a closed compact fold's body read back from
    /// the row cache (the list drops those rows).
    fn find_index_inputs(&self) -> Vec<IndexInput<'_>> {
        let mut inputs = Vec::with_capacity(self.rows.len());
        for (ix, row) in self.rows.iter().enumerate() {
            inputs.push(self.find_index_input(row));
            if let RowKind::ToolGroup {
                compact_shell: true,
                ..
            } = &row.kind
            {
                let mounted = self
                    .rows
                    .get(ix + 1)
                    .is_some_and(|next| next.compact_fold.as_ref() == Some(&row.id));
                if !mounted && let Some(cached) = self.row_cache.get(row.entry_id.as_ref()) {
                    inputs.extend(
                        cached
                            .rows
                            .iter()
                            .filter(|hidden| hidden.compact_fold.as_ref() == Some(&row.id))
                            .map(|hidden| self.find_index_input(hidden)),
                    );
                }
            }
        }
        inputs
    }

    fn find_index_input<'a>(&self, row: &'a Row) -> IndexInput<'a> {
        let details: Vec<Option<Arc<ToolDetail>>> = match &row.kind {
            RowKind::ToolGroup { tools, .. } => {
                tools.iter().map(|tool| self.fetched_detail(tool)).collect()
            }
            _ => Vec::new(),
        };
        let detail_key = details.iter().enumerate().fold(0u64, |key, (ix, detail)| {
            detail.as_ref().map_or(key, |detail| {
                key ^ ((Arc::as_ptr(detail) as u64).wrapping_mul(ix as u64 + 1))
            })
        });
        IndexInput {
            row,
            details,
            detail_key,
            compact_mode: self.compact_mode,
        }
    }

    /// A sidecar blob fetched for this chip, if any (the most recently
    /// requested one wins, as in `render_tool_group`).
    fn fetched_detail(&self, tool: &ToolItem) -> Option<Arc<ToolDetail>> {
        if is_spawn_link(tool) {
            return None;
        }
        let mut best: Option<(u64, Arc<ToolDetail>)> = None;
        for blob_ref in [&tool.diff_ref, &tool.output_ref].into_iter().flatten() {
            if let Some(super::BlobFetch::Ready(detail)) = self.blob_details.get(blob_ref) {
                let order = self.blob_fetch_order.get(blob_ref).copied().unwrap_or(0);
                if best.as_ref().is_none_or(|(o, _)| order > *o) {
                    best = Some((order, detail.clone()));
                }
            }
        }
        best.map(|(_, detail)| detail)
    }

    /// Open what hides the active match and bring its row into view; the
    /// paint pass then places the match itself.
    fn reveal_find_match(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let Some((row_id, segment)) = find
            .active
            .and_then(|ix| find.results.matches.get(ix).copied())
            .and_then(|found| {
                let (row, segment) = find.index.segment(found)?;
                Some((row.id.clone(), (segment.clone(), found.nth)))
            })
        else {
            cx.notify();
            return;
        };
        find.reveal_attempts = REVEAL_ATTEMPTS;
        let (segment, nth) = segment;
        let reveal = segment.reveal.clone();
        let mut resync = false;
        if let Some(group) = &reveal.group {
            let fold = self.folds.entry(group.clone()).or_default();
            if fold.open != Some(true) {
                fold.open = Some(true);
                fold.toggled_at = None;
            }
        }
        if let Some(detail) = &reveal.detail {
            let fold = self.tool_details.entry(detail.clone()).or_default();
            if fold.open != Some(true) {
                fold.open = Some(true);
                fold.toggled_at = None;
            }
        }
        if let Some(compact) = &reveal.compact {
            let fold = self.folds.entry(compact.clone()).or_default();
            if fold.open != Some(true) {
                fold.open = Some(true);
                fold.toggled_at = None;
                fold.disclosure_at = Some(Instant::now());
                resync = true;
            }
        }
        if reveal.user && super::user_message_needs_collapse(&segment.text) {
            let start = match_ranges(&segment.text, &find.needle)
                .get(nth as usize)
                .map_or(0, |range| range.start);
            if user_match_clipped(&segment.text, start) {
                let fold = self.user_folds.entry(row_id.clone()).or_default();
                fold.open = Some(true);
                fold.toggled_at = None;
            }
        }
        if resync {
            // The fold's body rows mount through a row rebuild.
            self.last_source = None;
            self.sync(cx);
        }
        let Some(ix) = self.rows.iter().position(|row| row.id == row_id) else {
            cx.notify();
            return;
        };
        self.begin_scroll_navigation();
        self.list.remeasure_items(ix..ix + 1);
        if self.list.bounds_for_item(ix).is_none() {
            let viewport = f32::from(self.list.viewport_bounds().size.height);
            self.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(-(viewport / 3.0).max(0.0)),
            });
        }
        cx.notify();
    }

    /// The scroll correction after a paint placed the active match.
    fn place_find_match(&mut self, delta: Option<f32>, painted: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.reveal_attempts == 0 {
            return;
        }
        if painted {
            find.reveal_attempts = 0;
            if let Some(delta) = delta {
                self.list.scroll_by(px(delta));
                self.last_scroll_distance = self.distance_from_bottom();
                self.show_jump_button =
                    super::jump_visibility(self.show_jump_button, self.last_scroll_distance);
            }
        } else {
            find.reveal_attempts -= 1;
        }
        cx.notify();
    }

    /// The canvas that starts this transcript's find paint each frame. Mount
    /// it before the list.
    pub(super) fn find_paint_begin(&self, cx: &Context<Self>) -> AnyElement {
        let surface = cx.entity_id().as_u64();
        let theme = Theme::of(cx);
        let state = self.find.as_ref().map(|find| {
            let active = find
                .active
                .and_then(|ix| find.results.matches.get(ix).copied())
                .and_then(|found| {
                    let (_, segment) = find.index.segment(found)?;
                    Some((segment.scope.clone(), found.nth as usize))
                });
            (find.needle.clone(), active, washes(&theme))
        });
        canvas(
            |_, _, _| (),
            move |_, _, _, _| begin_frame(surface, state.clone()),
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// The canvas after the list: reads where the active match painted and
    /// schedules the scroll that places it inside the visible band.
    pub(super) fn find_paint_end(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let surface = cx.entity_id().as_u64();
        let pending = find.reveal_attempts > 0;
        let viewport = self.list.viewport_bounds();
        let top_inset = if self.doc_override.is_some() {
            BAR_HEIGHT + 16.0
        } else {
            Theme::TITLEBAR_HEIGHT + BAR_HEIGHT + 16.0
        };
        let bottom_inset = self.bottom_clearance + 16.0;
        let band = Bounds::new(
            point(viewport.origin.x, viewport.origin.y + px(top_inset)),
            gpui::size(
                viewport.size.width,
                (viewport.size.height - px(top_inset + bottom_inset)).max(px(24.0)),
            ),
        );
        let transcript = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let rect = take_active_rect(surface);
                    if !pending {
                        return;
                    }
                    let delta = rect.and_then(|rect| reveal_delta(rect, band));
                    let painted = rect.is_some();
                    window.on_next_frame(move |_, cx| {
                        transcript
                            .update(cx, |this, cx| this.place_find_match(delta, painted, cx))
                            .ok();
                    });
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }

    /// The find bar, floating at the transcript's top right.
    pub(super) fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let theme = Theme::of(cx).clone();
        let query_empty = find.input.read(cx).text().is_empty();
        let label = count_label(find.active, &find.results, query_empty);
        let has_matches = !find.results.matches.is_empty();
        let no_results = !query_empty && find.results.total == 0;
        let button = |id: &'static str, icon: &'static str, enabled: bool| {
            div()
                .id(id)
                .size(px(24.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|style| style.bg(crate::theme::ink(0.08)))
                })
                .child(
                    crate::icons::icon(icon)
                        .size(px(14.0))
                        .text_color(if enabled {
                            theme.text_muted
                        } else {
                            theme.text_faint.opacity(0.5)
                        }),
                )
        };
        let top = if self.doc_override.is_some() {
            8.0
        } else {
            Theme::TITLEBAR_HEIGHT + 6.0
        };
        let card = crate::popover::popover_card(&theme)
            .id("transcript-find")
            .key_context(KEY_CONTEXT)
            .w(px(BAR_WIDTH))
            .h(px(BAR_HEIGHT))
            .px(px(10.0))
            .py(px(0.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.find_step(!event.keystroke.modifiers.shift, cx),
                    "escape" => this.close_find(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.find_step(true, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.find_step(false, cx)))
            // Clicks in the bar stay in the bar (no transcript selection).
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                crate::icons::icon(crate::icons::MAGNIFER)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_faint),
            )
            .child(div().flex_1().min_w_0().child(find.input.clone()))
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(if no_results {
                        theme.danger
                    } else {
                        theme.text_faint
                    })
                    .child(SharedString::from(label)),
            )
            .child(
                button(
                    "transcript-find-prev",
                    crate::icons::ALT_ARROW_UP,
                    has_matches,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.find_step(false, cx);
                })),
            )
            .child(
                button(
                    "transcript-find-next",
                    crate::icons::ALT_ARROW_DOWN,
                    has_matches,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.find_step(true, cx);
                })),
            )
            .child(
                button("transcript-find-close", crate::icons::CLOSE, true).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_find(window, cx);
                    },
                )),
            );
        Some(
            div()
                .absolute()
                .top(px(top))
                .right(px(20.0))
                .child(crate::frost::frosted(
                    crate::popover::CARD_RADIUS,
                    crate::frost::MENU_BLUR,
                    card,
                ))
                .into_any_element(),
        )
    }
}

/// Whether a match starting at byte `start` sits past a collapsed user
/// bubble's five lines (by line breaks, or roughly by length when the text
/// wraps instead).
fn user_match_clipped(text: &str, start: usize) -> bool {
    let fifth_break = text
        .match_indices('\n')
        .nth(super::USER_COLLAPSED_LINES - 1)
        .map(|(ix, _)| ix);
    let line_budget = super::USER_COLLAPSE_CHARS / 2;
    fifth_break.is_some_and(|ix| start >= ix) || start >= line_budget
}

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;
