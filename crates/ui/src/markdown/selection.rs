//! Text selection for rendered markdown (round 18).
//!
//! gpui has no built-in selection for plain text elements. Zed's markdown
//! selects continuously because its whole document is ONE element over one
//! text model; halterio renders a TREE of text elements inside a virtualized
//! list, so this module rebuilds that continuity: every frame the renderer
//! registers each painted text element in paint order (= document order),
//! and a drag anchored in one element resolves against that registry into
//! per-element SPANS — partial in the anchor/head elements, whole for every
//! element between. The wash paints per element from its span; copy joins
//! the spans in order. Spans painted from Markdown carry block metadata
//! ([`super::copy_format`]) so the joined copy keeps headings, lists, tables,
//! fences, and inline marks. Plain text still joins with newlines.
//!
//! This module is the pure state half (gpui-free, unit-tested); the
//! registry, geometry and mouse listeners live in `render.rs`.

use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};

use super::copy_format::{self, CopyMeta};

/// One element's slice of the selection, in document order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// Element key (`{row_key}:{element ix}`).
    pub key: String,
    /// Selected byte range of the element's flat text.
    pub range: Range<usize>,
    /// The element's full flat text (copy source, snapshotted at drag time
    /// so copy still works after the element scrolls out of the registry).
    pub text: String,
    /// Block role and inline marks snapshotted with `text`. Plain elements
    /// leave this empty and copy as the flat slice. Shared so a paint can
    /// register the element without cloning the mark list.
    pub(crate) copy: Arc<CopyMeta>,
}

/// What a drag selects by; a multi-click drag retains the initial unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DragUnit {
    #[default]
    Char,
    Word,
    Element,
}

#[derive(Clone, Default)]
struct MdSelection {
    /// Painted surface (transcript) the selection lives in. Keys are only
    /// unique within one: a side chat's forked history repeats its parent's.
    surface: u64,
    /// Element that owns the drag (where the mouse went down).
    anchor_key: String,
    /// Byte offset of the anchor within its element.
    anchor_ix: usize,
    /// End of the anchor's unit: past `anchor_ix` after a multi-click, whose
    /// word or element stays selected whichever way the drag goes.
    anchor_end: usize,
    unit: DragUnit,
    dragging: bool,
    /// Document direction established while the anchor is still painted.
    /// Once virtualization moves it out of the registry, this tells us which
    /// side of the accumulated spans to preserve while extending the head.
    forward: Option<bool>,
    /// Resolved spans, document order. Empty while a click hasn't moved.
    spans: Vec<Span>,
}

fn state() -> &'static Mutex<Option<MdSelection>> {
    static STATE: OnceLock<Mutex<Option<MdSelection>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

/// Selection state is process-global; tests that exercise its lifecycle must
/// not race each other.
#[cfg(test)]
pub(crate) fn test_state_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One painted element visible to a drag, in document order.
pub(crate) struct DragText<'a> {
    pub key: &'a str,
    pub text: &'a str,
    pub copy: &'a Arc<CopyMeta>,
}

fn plain_drag<'a>(
    elements: &'a [(&'a str, &'a str)],
    plain: &'a Arc<CopyMeta>,
) -> Vec<DragText<'a>> {
    elements
        .iter()
        .map(|(key, text)| DragText {
            key,
            text,
            copy: plain,
        })
        .collect()
}

/// Resolve the spans for a selection between `a` and `b`, each an
/// `(element index, byte offset)` into `elements` (document-ordered
/// `(key, text)` pairs). Handles either direction; empty slices are skipped.
/// Metadata is plain: Markdown copy uses [`resolve_spans_with`].
pub fn resolve_spans(elements: &[(&str, &str)], a: (usize, usize), b: (usize, usize)) -> Vec<Span> {
    let plain = CopyMeta::plain();
    resolve_spans_with(&plain_drag(elements, &plain), a, b)
}

pub(crate) fn resolve_spans_with(
    elements: &[DragText<'_>],
    a: (usize, usize),
    b: (usize, usize),
) -> Vec<Span> {
    let (start, end) = if (a.0, a.1) <= (b.0, b.1) {
        (a, b)
    } else {
        (b, a)
    };
    let mut spans = Vec::new();
    for (ei, element) in elements.iter().enumerate().take(end.0 + 1).skip(start.0) {
        let text = element.text;
        let from = if ei == start.0 { start.1 } else { 0 };
        let to = if ei == end.0 { end.1 } else { text.len() };
        let (from, to) = (from.min(text.len()), to.min(text.len()));
        // Keep empty elements strictly between the endpoints. Rendered code
        // fences register one element per source line, so a blank line must
        // contribute its newline when a selection crosses it.
        if from < to || (ei > start.0 && ei < end.0) {
            spans.push(Span {
                key: element.key.to_string(),
                range: from..to,
                text: text.to_string(),
                copy: Arc::clone(element.copy),
            });
        }
    }
    spans
}

/// Begin a drag anchored at `(key, ix)`; claims the global selection.
pub fn begin(key: &str, ix: usize) {
    begin_in(0, key, ix);
}

/// `begin` on one of several surfaces painted in the same frame.
pub(crate) fn begin_in(surface: u64, key: &str, ix: usize) {
    *state().lock().unwrap() = Some(MdSelection {
        surface,
        anchor_key: key.to_string(),
        anchor_ix: ix,
        anchor_end: ix,
        unit: DragUnit::Char,
        dragging: true,
        forward: None,
        spans: Vec::new(),
    });
}

/// Begin with an immediate span (double/triple click inside one element).
pub fn begin_with_span(key: &str, text: &str, range: Range<usize>) {
    begin_with_span_in(0, key, text, range);
}

/// `begin_with_span` on one of several surfaces painted in the same frame.
pub(crate) fn begin_with_span_in(surface: u64, key: &str, text: &str, range: Range<usize>) {
    begin_with_span_copied(surface, key, text, range, DragUnit::Char, CopyMeta::plain());
}

/// `begin_with_span_in` that keeps the element's Markdown copy metadata and
/// drags by `unit`.
pub(crate) fn begin_with_span_copied(
    surface: u64,
    key: &str,
    text: &str,
    range: Range<usize>,
    unit: DragUnit,
    copy: Arc<CopyMeta>,
) {
    *state().lock().unwrap() = Some(MdSelection {
        surface,
        anchor_key: key.to_string(),
        anchor_ix: range.start,
        anchor_end: range.end,
        unit,
        dragging: true,
        forward: None,
        spans: vec![Span {
            key: key.to_string(),
            range,
            text: text.to_string(),
            copy,
        }],
    });
}

/// The live drag's anchor, if `key` owns it: `(anchor byte offset)`.
pub fn drag_anchor(key: &str) -> Option<usize> {
    let guard = state().lock().unwrap();
    let sel = guard.as_ref()?;
    (sel.dragging && sel.anchor_key == key).then_some(sel.anchor_ix)
}

pub(crate) fn anchor_key() -> Option<String> {
    state()
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| s.anchor_key.clone())
}

/// The surface the selection lives in (0 when there is none).
pub(crate) fn anchor_surface() -> u64 {
    state().lock().unwrap().as_ref().map_or(0, |s| s.surface)
}

/// Whether a markdown selection drag is currently in flight.
pub fn is_dragging() -> bool {
    state()
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|selection| selection.dragging)
}

/// Resolve a drag head against this frame's visible elements.
///
/// While the anchor is visible this is a normal replacement, which lets the
/// user contract or reverse the selection. Once a virtualized list scrolls the
/// anchor away, merge through an overlapping selected element instead. The
/// overlap preserves text that is no longer painted while allowing newly
/// visible elements at the drag edge to join the selection.
pub fn update_drag(elements: &[(&str, &str)], head: (usize, usize)) -> bool {
    let plain = CopyMeta::plain();
    update_drag_with(&plain_drag(elements, &plain), head)
}

pub(crate) fn update_drag_with(elements: &[DragText<'_>], head: (usize, usize)) -> bool {
    let mut guard = state().lock().unwrap();
    let Some(selection) = guard.as_mut().filter(|selection| selection.dragging) else {
        return false;
    };
    let spans = if let Some(anchor_ei) = elements
        .iter()
        .position(|element| element.key == selection.anchor_key)
    {
        let anchor = (anchor_ei, selection.anchor_ix);
        let forward = anchor <= head;
        selection.forward = Some(forward);
        let head = snap_head(selection.unit, elements, head, forward);
        if !forward {
            resolve_spans_with(elements, (anchor_ei, selection.anchor_end), head)
        } else if head.0 == anchor_ei {
            resolve_spans_with(elements, anchor, (head.0, head.1.max(selection.anchor_end)))
        } else {
            resolve_spans_with(elements, anchor, head)
        }
    } else {
        let Some(forward) = selection.forward else {
            return false;
        };
        let head = snap_head(selection.unit, elements, head, forward);
        let Some(spans) = extend_virtualized_drag(&selection.spans, elements, head, forward) else {
            return false;
        };
        spans
    };
    if selection.spans == spans {
        return false;
    }
    selection.spans = spans;
    true
}

/// Grow a drag head to the far edge of its unit. A word joins once the pointer
/// is inside it, so a head resting on a boundary doesn't take the next word.
fn snap_head(
    unit: DragUnit,
    elements: &[DragText<'_>],
    head: (usize, usize),
    forward: bool,
) -> (usize, usize) {
    let Some(element) = elements.get(head.0) else {
        return head;
    };
    let ix = match unit {
        DragUnit::Char => head.1,
        DragUnit::Word => {
            let word = word_range(element.text, head.1);
            match (word.start < head.1 && head.1 < word.end, forward) {
                (true, true) => word.end,
                (true, false) => word.start,
                (false, _) => head.1,
            }
        }
        DragUnit::Element if forward => element.text.len(),
        DragUnit::Element => 0,
    };
    (head.0, ix)
}

fn extend_virtualized_drag(
    existing: &[Span],
    elements: &[DragText<'_>],
    head: (usize, usize),
    forward: bool,
) -> Option<Vec<Span>> {
    if forward {
        let (element_ix, span_ix) =
            elements
                .iter()
                .enumerate()
                .find_map(|(element_ix, element)| {
                    existing
                        .iter()
                        .position(|span| span.key == element.key)
                        .map(|span_ix| (element_ix, span_ix))
                })?;
        let start = existing[span_ix].range.start;
        let mut merged = existing[..span_ix].to_vec();
        merged.extend(resolve_spans_with(elements, (element_ix, start), head));
        Some(merged)
    } else {
        let (element_ix, span_ix) =
            elements
                .iter()
                .enumerate()
                .rev()
                .find_map(|(element_ix, element)| {
                    existing
                        .iter()
                        .position(|span| span.key == element.key)
                        .map(|span_ix| (element_ix, span_ix))
                })?;
        let end = existing[span_ix].range.end;
        let mut merged = resolve_spans_with(elements, head, (element_ix, end));
        merged.extend_from_slice(&existing[span_ix + 1..]);
        Some(merged)
    }
}

/// Replace the resolved spans (drag update). Returns true if they changed.
pub fn update_spans(spans: Vec<Span>) -> bool {
    let mut guard = state().lock().unwrap();
    let Some(sel) = guard.as_mut() else {
        return false;
    };
    if sel.spans == spans {
        return false;
    }
    sel.spans = spans;
    true
}

/// End the drag for `key`'s claim; returns the joined text if non-empty.
pub fn end_drag(key: &str) -> Option<String> {
    let mut guard = state().lock().unwrap();
    let sel = guard.as_mut()?;
    if sel.anchor_key != key || !sel.dragging {
        return None;
    }
    sel.dragging = false;
    if sel.spans.iter().all(|s| s.range.is_empty()) {
        *guard = None;
        return None;
    }
    Some(join_spans(&sel.spans))
}

/// End whichever drag is active, even when virtualization has removed the
/// anchor element (and therefore its frame-scoped mouse-up listener).
pub fn end_active_drag() -> Option<String> {
    let mut guard = state().lock().unwrap();
    let sel = guard.as_mut()?;
    if !sel.dragging {
        return None;
    }
    sel.dragging = false;
    if sel.spans.iter().all(|span| span.range.is_empty()) {
        *guard = None;
        return None;
    }
    Some(join_spans(&sel.spans))
}

/// Clear if `key` owns a settled selection (a mouse-down landed outside the
/// owner; the element the down landed IN claims right after). True if cleared.
pub fn clear_if_owner(key: &str) -> bool {
    let mut guard = state().lock().unwrap();
    if guard
        .as_ref()
        .is_some_and(|s| s.anchor_key == key && !s.dragging)
    {
        *guard = None;
        return true;
    }
    false
}

/// The wash range for `key` painted on `surface` this frame (empty ⇒ nothing
/// to paint). Another surface showing the same key stays unwashed.
pub fn wash_range(surface: u64, key: &str) -> Option<Range<usize>> {
    let guard = state().lock().unwrap();
    let sel = guard.as_ref().filter(|sel| sel.surface == surface)?;
    sel.spans
        .iter()
        .find(|s| s.key == key && !s.range.is_empty())
        .map(|s| s.range.clone())
}

/// The full selected text (Cmd+C), spans joined in document order.
pub fn selected_text() -> Option<String> {
    let guard = state().lock().unwrap();
    let sel = guard.as_ref()?;
    if sel.spans.iter().all(|s| s.range.is_empty()) {
        return None;
    }
    Some(join_spans(&sel.spans))
}

fn plain_join(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|span| &span.text[span.range.clone()])
        .collect::<Vec<_>>()
        .join("\n")
}

fn join_spans(spans: &[Span]) -> String {
    if spans.iter().all(|span| span.copy.is_structurally_plain()) {
        return plain_join(spans);
    }
    let copied: Vec<copy_format::CopiedSpan<'_>> = spans
        .iter()
        .map(|span| copy_format::CopiedSpan {
            text: &span.text,
            range: span.range.clone(),
            copy: span.copy.as_ref(),
        })
        .collect();
    copy_format::format_spans(&copied)
}

/// Word range around `ix` for double-click selection: an alphanumeric/`_`
/// run, or the single non-space char under the cursor, or empty at spaces.
pub fn word_range(text: &str, ix: usize) -> Range<usize> {
    let mut ix = ix.min(text.len());
    // Snap into a char boundary (mouse indices should already be on one;
    // defensive against mid-char byte offsets).
    while ix > 0 && !text.is_char_boundary(ix) {
        ix -= 1;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let before = text[..ix].chars().next_back();
    let at = text[ix..].chars().next();
    // Off a word boundary entirely: select the single char (or nothing).
    if !at.is_some_and(is_word) && !before.is_some_and(is_word) {
        return match at {
            Some(c) if !c.is_whitespace() => ix..ix + c.len_utf8(),
            _ => ix..ix,
        };
    }
    let start = text[..ix]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map(|(i, _)| i)
        .unwrap_or(ix);
    let end = text[ix..]
        .char_indices()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map(|(i, c)| ix + i + c.len_utf8())
        .unwrap_or(ix);
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elems<'a>() -> Vec<(&'a str, &'a str)> {
        vec![
            ("p1", "first paragraph"),
            ("p2", "second"),
            ("p3", "third one"),
        ]
    }

    #[test]
    fn spans_within_one_element() {
        let spans = resolve_spans(&elems(), (0, 6), (0, 15));
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].key, "p1");
        assert_eq!(&spans[0].text[spans[0].range.clone()], "paragraph");
        // Reversed direction normalizes.
        assert_eq!(resolve_spans(&elems(), (0, 15), (0, 6)), spans);
    }

    #[test]
    fn spans_across_elements_cover_middles_whole() {
        let spans = resolve_spans(&elems(), (0, 6), (2, 5));
        assert_eq!(spans.len(), 3);
        assert_eq!(&spans[0].text[spans[0].range.clone()], "paragraph");
        assert_eq!(&spans[1].text[spans[1].range.clone()], "second");
        assert_eq!(&spans[2].text[spans[2].range.clone()], "third");
        // Reversed drag (bottom-up) resolves identically.
        assert_eq!(resolve_spans(&elems(), (2, 5), (0, 6)), spans);
    }

    #[test]
    fn spans_across_empty_elements_preserve_blank_lines() {
        let elements = [("line-1", "first"), ("line-2", ""), ("line-3", "third")];
        let spans = resolve_spans(&elements, (0, 0), (2, 5));
        assert_eq!(spans.len(), 3);
        assert_eq!(join_spans(&spans), "first\n\nthird");
    }

    #[test]
    fn drag_lifecycle_and_copy_joins() {
        let _state = test_state_lock();
        begin("p1", 6);
        assert_eq!(drag_anchor("p1"), Some(6));
        assert_eq!(drag_anchor("p2"), None);
        let spans = resolve_spans(&elems(), (0, 6), (1, 6));
        assert!(update_spans(spans.clone()));
        assert!(!update_spans(spans)); // unchanged ⇒ no repaint
        assert_eq!(wash_range(0, "p1"), Some(6..15));
        assert_eq!(wash_range(0, "p2"), Some(0..6));
        assert_eq!(wash_range(0, "p3"), None);
        assert_eq!(end_drag("p1").as_deref(), Some("paragraph\nsecond"));
        assert_eq!(selected_text().as_deref(), Some("paragraph\nsecond"));
        // Settled: a down elsewhere clears via the owner's listener.
        assert!(!clear_if_owner("p2"));
        assert!(clear_if_owner("p1"));
        assert_eq!(selected_text(), None);
    }

    #[test]
    fn drag_survives_forward_virtualization() {
        let _state = test_state_lock();
        begin("p1", 6);
        assert!(update_drag(&elems(), (2, 5)));
        let shifted = [("p2", "second"), ("p3", "third one"), ("p4", "fourth")];
        assert!(update_drag(&shifted, (2, 4)));
        assert_eq!(
            selected_text().as_deref(),
            Some("paragraph\nsecond\nthird one\nfour")
        );
        assert_eq!(
            end_active_drag().as_deref(),
            Some("paragraph\nsecond\nthird one\nfour")
        );
        assert_eq!(drag_anchor("p1"), None);
    }

    #[test]
    fn drag_survives_backward_virtualization() {
        let _state = test_state_lock();
        begin("p5", 4);
        let first = [("p3", "third"), ("p4", "fourth"), ("p5", "fifth")];
        assert!(update_drag(&first, (0, 2)));
        let shifted = [("p2", "second"), ("p3", "third"), ("p4", "fourth")];
        assert!(update_drag(&shifted, (0, 3)));
        assert_eq!(selected_text().as_deref(), Some("ond\nthird\nfourth\nfift"));
        assert_eq!(end_drag("p5").as_deref(), Some("ond\nthird\nfourth\nfift"));
    }

    #[test]
    fn empty_click_clears_on_release() {
        let _state = test_state_lock();
        begin("p1", 3);
        assert_eq!(end_drag("p1"), None);
        assert_eq!(selected_text(), None);
    }

    #[test]
    fn double_click_span() {
        let _state = test_state_lock();
        begin_with_span("p1", "hello world", 6..11);
        assert_eq!(wash_range(0, "p1"), Some(6..11));
        assert_eq!(end_drag("p1").as_deref(), Some("world"));
    }

    fn begin_unit(key: &str, text: &str, range: Range<usize>, unit: DragUnit) {
        begin_with_span_copied(0, key, text, range, unit, CopyMeta::plain());
    }

    #[test]
    fn word_drag_extends_forward_by_words() {
        let _state = test_state_lock();
        let elements = [("p1", "one two three four")];
        begin_unit("p1", elements[0].1, 4..7, DragUnit::Word);
        // Inside the anchor word: the word stays selected.
        assert!(!update_drag(&elements, (0, 5)));
        assert_eq!(selected_text().as_deref(), Some("two"));
        // Inside the next word: all of it joins.
        assert!(update_drag(&elements, (0, 10)));
        assert_eq!(selected_text().as_deref(), Some("two three"));
        // Dragging back toward the anchor gives words up again.
        assert!(update_drag(&elements, (0, 6)));
        assert_eq!(selected_text().as_deref(), Some("two"));
        assert_eq!(end_drag("p1").as_deref(), Some("two"));
    }

    #[test]
    fn word_drag_backward_keeps_the_anchor_word() {
        let _state = test_state_lock();
        let elements = [("p1", "one two three four")];
        begin_unit("p1", elements[0].1, 8..13, DragUnit::Word);
        assert!(update_drag(&elements, (0, 5)));
        assert_eq!(selected_text().as_deref(), Some("two three"));
        // Crossing to the other side of the anchor flips around the word.
        assert!(update_drag(&elements, (0, 15)));
        assert_eq!(selected_text().as_deref(), Some("three four"));
        end_active_drag();
    }

    #[test]
    fn word_drag_waits_for_the_pointer_to_enter_a_word() {
        let _state = test_state_lock();
        let elements = [("p1", "one two three")];
        begin_unit("p1", elements[0].1, 0..3, DragUnit::Word);
        // On the boundary before "two" and "three": neither has been entered.
        update_drag(&elements, (0, 4));
        assert_eq!(selected_text().as_deref(), Some("one "));
        update_drag(&elements, (0, 8));
        assert_eq!(selected_text().as_deref(), Some("one two "));
        end_active_drag();
    }

    #[test]
    fn word_drag_spans_elements() {
        let _state = test_state_lock();
        let elements = [("p1", "alpha beta"), ("p2", "gamma delta")];
        begin_unit("p1", elements[0].1, 6..10, DragUnit::Word);
        assert!(update_drag(&elements, (1, 2)));
        assert_eq!(selected_text().as_deref(), Some("beta\ngamma"));
        end_active_drag();

        begin_unit("p2", elements[1].1, 6..11, DragUnit::Word);
        assert!(update_drag(&elements, (0, 8)));
        assert_eq!(selected_text().as_deref(), Some("beta\ngamma delta"));
        end_active_drag();
    }

    #[test]
    fn word_drag_survives_virtualization() {
        let _state = test_state_lock();
        let elements = [("p1", "alpha beta"), ("p2", "gamma delta")];
        begin_unit("p1", elements[0].1, 6..10, DragUnit::Word);
        assert!(update_drag(&elements, (1, 2)));
        let shifted = [("p2", "gamma delta"), ("p3", "epsilon zeta")];
        assert!(update_drag(&shifted, (1, 2)));
        assert_eq!(
            selected_text().as_deref(),
            Some("beta\ngamma delta\nepsilon")
        );
        end_active_drag();
    }

    #[test]
    fn element_drag_extends_by_whole_elements() {
        let _state = test_state_lock();
        let elements = [("p1", "one"), ("p2", "two words"), ("p3", "three")];
        begin_unit("p2", elements[1].1, 0..9, DragUnit::Element);
        // Anywhere in the anchor element keeps all of it.
        assert!(!update_drag(&elements, (1, 2)));
        assert!(update_drag(&elements, (2, 1)));
        assert_eq!(selected_text().as_deref(), Some("two words\nthree"));
        assert!(update_drag(&elements, (0, 1)));
        assert_eq!(selected_text().as_deref(), Some("one\ntwo words"));
        end_active_drag();
    }

    #[test]
    fn word_ranges() {
        let t = "let foo_bar = 12;";
        assert_eq!(word_range(t, 5), 4..11); // inside foo_bar
        assert_eq!(word_range(t, 4), 4..11); // at word start
        assert_eq!(word_range(t, 11), 4..11); // at word end
        assert_eq!(word_range(t, 15), 14..16); // inside 12
        assert_eq!(&t[word_range(t, 12)], "="); // lone symbol
        assert_eq!(word_range(t, 3), 0..3); // boundary after "let"
        // Unicode-safe (mid-char byte offsets snap down).
        let u = "héllo wörld";
        assert_eq!(&u[word_range(u, 2)], "héllo");
    }

    use super::super::copy_format::{CopyKind, CopyMeta, InlineMark, MarkKind};
    use std::ops::Range;
    use std::sync::Arc;

    fn md_span(
        text: &str,
        range: Range<usize>,
        prefix: &str,
        marker: Option<&str>,
        kind: CopyKind,
        marks: Vec<InlineMark>,
    ) -> Span {
        Span {
            key: "copy".into(),
            range,
            text: text.to_string(),
            copy: Arc::new(CopyMeta {
                markdown_block: true,
                kind,
                prefix: prefix.to_string(),
                marker: marker.map(str::to_string),
                marks,
            }),
        }
    }

    fn flow(
        text: &str,
        range: Range<usize>,
        prefix: &str,
        marker: Option<&str>,
        marks: Vec<InlineMark>,
    ) -> Span {
        md_span(text, range, prefix, marker, CopyKind::Flow, marks)
    }

    fn mark(range: Range<usize>, kind: MarkKind) -> InlineMark {
        InlineMark { range, kind }
    }

    fn cell(
        text: &str,
        range: Range<usize>,
        row: u32,
        col: u32,
        header: bool,
        marks: Vec<InlineMark>,
    ) -> Span {
        md_span(
            text,
            range,
            "",
            None,
            CopyKind::TableCell {
                table: 1,
                row,
                col,
                header,
            },
            marks,
        )
    }

    fn code_line(text: &str, range: Range<usize>, language: Option<&str>) -> Span {
        code_line_in(text, range, "", language)
    }

    fn code_line_in(text: &str, range: Range<usize>, prefix: &str, language: Option<&str>) -> Span {
        md_span(
            text,
            range,
            prefix,
            None,
            CopyKind::CodeLine {
                fence: 7,
                language: language.map(str::to_string),
            },
            Vec::new(),
        )
    }

    #[test]
    fn copy_plain_paragraph_is_exact_text() {
        let text = "Just a sentence.";
        assert_eq!(
            join_spans(&[flow(text, 0..text.len(), "", None, Vec::new())]),
            text
        );
    }

    #[test]
    fn copy_partial_paragraph_adds_no_markers() {
        let text = "Just a sentence.";
        assert_eq!(
            join_spans(&[flow(text, 5..15, "", Some("#"), Vec::new())]),
            "a sentence"
        );
        assert_eq!(
            join_spans(&[flow(text, 0..4, "", None, Vec::new())]),
            "Just"
        );
    }

    #[test]
    fn copy_inline_styles() {
        let text = "hello world";
        let bold = vec![mark(6..11, MarkKind::Bold)];
        assert_eq!(
            join_spans(&[flow(text, 0..text.len(), "", None, bold.clone())]),
            "hello **world**"
        );
        assert_eq!(
            join_spans(&[flow(text, 8..11, "", None, bold.clone())]),
            "**rld**"
        );
        assert_eq!(
            join_spans(&[flow(text, 0..8, "", None, bold)]),
            "hello **wo**"
        );

        let both = "both";
        assert_eq!(
            join_spans(&[flow(
                both,
                0..4,
                "",
                None,
                vec![mark(0..4, MarkKind::Bold), mark(0..4, MarkKind::Italic)],
            )]),
            "***both***"
        );

        let docs = "docs";
        assert_eq!(
            join_spans(&[flow(
                docs,
                0..4,
                "",
                None,
                vec![
                    mark(0..4, MarkKind::Bold),
                    mark(0..4, MarkKind::Link("https://example.com".into())),
                ],
            )]),
            "[**docs**](https://example.com)"
        );

        let coded = "use secret_key here";
        let start = coded.find("secret_key").unwrap();
        assert_eq!(
            join_spans(&[flow(
                coded,
                0..coded.len(),
                "",
                None,
                vec![mark(start..start + "secret_key".len(), MarkKind::Code)],
            )]),
            "use `secret_key` here"
        );

        let padded = "hello ";
        assert_eq!(
            join_spans(&[flow(
                padded,
                0..padded.len(),
                "",
                None,
                vec![mark(0..padded.len(), MarkKind::Bold)],
            )]),
            "**hello** "
        );

        let url = "https://example.com/docs";
        assert_eq!(
            join_spans(&[flow(
                url,
                0..url.len(),
                "",
                None,
                vec![mark(0..url.len(), MarkKind::Link(url.into()))],
            )]),
            url
        );
        assert_eq!(
            join_spans(&[flow(
                "docs",
                0..4,
                "",
                None,
                vec![mark(0..4, MarkKind::Link(url.into()))],
            )]),
            "[docs](https://example.com/docs)"
        );

        assert_eq!(
            join_spans(&[flow(
                "gone",
                0..4,
                "",
                None,
                vec![mark(0..4, MarkKind::Strike)],
            )]),
            "~~gone~~"
        );
    }

    #[test]
    fn copy_table() {
        let spans = [
            cell("Environment", 0..11, 0, 0, true, Vec::new()),
            cell("Nomad cluster", 0..13, 0, 1, true, Vec::new()),
            cell("Datacenter", 0..10, 0, 2, true, Vec::new()),
            cell("labs", 0..4, 1, 0, false, Vec::new()),
            cell("lizzy", 0..5, 1, 1, false, Vec::new()),
            cell("fsn", 0..3, 1, 2, false, Vec::new()),
        ];
        assert_eq!(
            join_spans(&spans),
            "| Environment | Nomad cluster | Datacenter |\n| --- | --- | --- |\n| labs | lizzy | fsn |"
        );
    }

    #[test]
    fn copy_partial_table_row_is_plain_cells() {
        let branch = "lab-linux";
        let target = "Linux jobs, ten minutes or less.";
        let spans = [
            cell(
                branch,
                4..branch.len(),
                1,
                1,
                false,
                vec![mark(0..branch.len(), MarkKind::Code)],
            ),
            cell(target, 0..10, 1, 2, false, Vec::new()),
        ];
        assert_eq!(join_spans(&spans), "`linux`\nLinux jobs");
    }

    #[test]
    fn copy_table_pads_empty_cells_by_column() {
        let spans = [
            cell("x", 0..1, 0, 0, true, Vec::new()),
            cell("z", 0..1, 0, 2, true, Vec::new()),
            cell("a", 0..1, 1, 0, false, Vec::new()),
            cell("b", 0..1, 1, 1, false, Vec::new()),
            cell("c", 0..1, 1, 2, false, Vec::new()),
        ];
        assert_eq!(
            join_spans(&spans),
            "| x |  | z |\n| --- | --- | --- |\n| a | b | c |"
        );
    }

    #[test]
    fn copy_partial_header_stays_the_header() {
        let spans = [
            cell("Environment", 0..5, 0, 0, true, Vec::new()),
            cell("Nomad cluster", 0..5, 0, 1, true, Vec::new()),
            cell("labs", 0..4, 1, 0, false, Vec::new()),
            cell("lizzy", 0..5, 1, 1, false, Vec::new()),
            cell("fsn", 0..3, 1, 2, false, Vec::new()),
        ];
        assert_eq!(
            join_spans(&spans),
            "| Envir | Nomad |  |\n| --- | --- | --- |\n| labs | lizzy | fsn |"
        );
    }

    #[test]
    fn copy_list_and_nested_list() {
        assert_eq!(
            join_spans(&[
                flow("outer", 0..5, "", Some("-"), Vec::new()),
                flow("inner", 0..5, "  ", Some("-"), Vec::new()),
                flow("leaf", 0..4, "    ", Some("-"), Vec::new()),
            ]),
            "- outer\n  - inner\n    - leaf"
        );
        assert_eq!(
            join_spans(&[
                flow("first", 0..5, "", Some("1."), Vec::new()),
                flow("second", 0..6, "", Some("2."), Vec::new()),
            ]),
            "1. first\n2. second"
        );
        let task = "ship it";
        assert_eq!(
            join_spans(&[flow(task, 0..task.len(), "", Some("- [x]"), Vec::new())]),
            "- [x] ship it"
        );
        // The ancestor indent is not part of the selection. Four or more
        // spaces at column 0 would paste the bullet as an indented code block.
        assert_eq!(
            join_spans(&[flow("leaf", 0..4, "      ", Some("-"), Vec::new())]),
            "- leaf"
        );
    }

    #[test]
    fn copy_partial_blockquote_keeps_later_lines() {
        let text = "hello\nworld";
        assert_eq!(
            join_spans(&[flow(text, 2..text.len(), "> ", None, Vec::new())]),
            "llo\n> world"
        );
    }

    #[test]
    fn copy_code_block_and_partial_code() {
        assert_eq!(
            join_spans(&[
                code_line("selectable", 0..10, None),
                code_line("", 0..0, None),
                code_line("second", 0..6, None),
            ]),
            "```\nselectable\n\nsecond\n```"
        );
        let line = "openssl rand -base64 32";
        let at = line.find("rand").unwrap();
        assert_eq!(
            join_spans(&[
                code_line(line, at..line.len(), Some("bash")),
                code_line("vault kv put", 0..12, Some("bash")),
            ]),
            "```bash\nrand -base64 32\nvault kv put\n```"
        );
        // One line, and the selection does not leave the block: the text
        // itself, so it can be pasted into a terminal.
        assert_eq!(
            join_spans(&[code_line(line, at..at + 4, Some("bash"))]),
            "rand"
        );
        assert_eq!(
            join_spans(&[code_line("selectable", 0..10, None)]),
            "selectable"
        );
        // A one-line code span keeps its fence once the selection also
        // contains something outside the block.
        assert_eq!(
            join_spans(&[
                flow("before", 0..6, "", None, Vec::new()),
                code_line("only", 0..4, Some("bash")),
            ]),
            "before\n\n```bash\nonly\n```"
        );
    }

    #[test]
    fn copy_nested_code_block_is_not_an_indented_code_block() {
        let copied = join_spans(&[
            code_line_in("vault kv put", 0..12, "     ", Some("bash")),
            code_line_in("secret_key=-", 0..12, "     ", Some("bash")),
        ]);
        assert_eq!(copied, "```bash\nvault kv put\nsecret_key=-\n```");
        assert!(
            copied.lines().all(|line| !line.starts_with(' ')),
            "{copied}"
        );
        let tree = crate::markdown::parse_full(&copied);
        let crate::markdown::Block::CodeBlock {
            language: Some(lang),
            code,
        } = &tree.blocks[0].block
        else {
            panic!("expected a fenced block, got {copied}");
        };
        assert_eq!(lang, "bash");
        assert!(code.contains("vault kv put"), "{code}");
    }

    #[test]
    fn copy_nested_code_then_top_level_paragraph_is_a_fence() {
        // The paragraph's empty prefix must not cancel the code block's dedent.
        let copied = join_spans(&[
            code_line_in("kv put", 0..6, "     ", Some("bash")),
            flow("after", 0..5, "", None, Vec::new()),
        ]);
        assert_eq!(copied, "```bash\nkv put\n```\n\nafter");
        let tree = crate::markdown::parse_full(&copied);
        assert_eq!(tree.len(), 2, "{copied}");
        let crate::markdown::Block::CodeBlock {
            language: Some(lang),
            code,
        } = &tree.blocks[0].block
        else {
            panic!("expected a fenced block, got {copied}");
        };
        assert_eq!(lang, "bash");
        assert_eq!(code, "kv put");
        let crate::markdown::Block::Paragraph { runs } = &tree.blocks[1].block else {
            panic!("expected a paragraph, got {copied}");
        };
        assert_eq!(
            runs.iter().map(|run| run.text.as_str()).collect::<String>(),
            "after"
        );
    }

    #[test]
    fn copy_nested_bullet_then_top_level_block_keeps_the_bullet() {
        let copied = join_spans(&[
            flow("leaf", 0..4, "      ", Some("-"), Vec::new()),
            flow("after", 0..5, "", None, Vec::new()),
        ]);
        assert_eq!(copied, "- leaf\n\nafter");
        let tree = crate::markdown::parse_full(&copied);
        assert_eq!(tree.len(), 2, "{copied}");
        let crate::markdown::Block::List { items, .. } = &tree.blocks[0].block else {
            panic!("expected a list, got {copied}");
        };
        assert_eq!(items.len(), 1, "{copied}");
        let crate::markdown::Block::Paragraph { runs } = &tree.blocks[1].block else {
            panic!("expected a paragraph, got {copied}");
        };
        assert_eq!(
            runs.iter().map(|run| run.text.as_str()).collect::<String>(),
            "after"
        );
    }

    #[test]
    fn copy_nested_code_stays_indented_under_a_selected_list_item() {
        let copied = join_spans(&[
            flow("Run:", 0..4, "   ", Some("-"), Vec::new()),
            code_line_in("kv put", 0..6, "     ", Some("bash")),
        ]);
        assert_eq!(copied, "- Run:\n\n  ```bash\n  kv put\n  ```");
        let tree = crate::markdown::parse_full(&copied);
        let crate::markdown::Block::List { items, .. } = &tree.blocks[0].block else {
            panic!("expected the code to stay inside the list, got {copied}");
        };
        assert!(
            items[0].iter().any(|block| matches!(
                block,
                crate::markdown::Block::CodeBlock {
                    language: Some(lang),
                    ..
                } if lang == "bash"
            )),
            "{copied}"
        );
    }

    #[test]
    fn copy_one_line_code_item_keeps_text_until_the_selection_leaves() {
        let line = "code line";
        let code = |range: Range<usize>| {
            md_span(
                line,
                range,
                "",
                Some("-"),
                CopyKind::CodeLine {
                    fence: 7,
                    language: None,
                },
                Vec::new(),
            )
        };
        // The first word starts at column 0. The marker still stays off.
        assert_eq!(join_spans(&[code(0..4)]), "code");
        // A drag of the whole line stays inside the block.
        assert_eq!(join_spans(&[code(0..line.len())]), "code line");
        // Continuing into the next block puts the marker on the fence.
        let copied = join_spans(&[
            code(0..line.len()),
            flow("after", 0..5, "", None, Vec::new()),
        ]);
        assert_eq!(copied, "- ```\n  code line\n  ```\n\nafter");
        let tree = crate::markdown::parse_full(&copied);
        assert_eq!(tree.len(), 2, "{copied}");
        let crate::markdown::Block::List { items, .. } = &tree.blocks[0].block else {
            panic!("expected the fence to stay in the list, got {copied}");
        };
        assert!(
            items[0].iter().any(|block| matches!(
                block,
                crate::markdown::Block::CodeBlock { code, .. } if code == "code line"
            )),
            "{copied}"
        );
        let crate::markdown::Block::Paragraph { runs } = &tree.blocks[1].block else {
            panic!("expected a paragraph after the item, got {copied}");
        };
        assert_eq!(
            runs.iter().map(|run| run.text.as_str()).collect::<String>(),
            "after"
        );
    }

    #[test]
    fn copy_blockquote_paragraphs_keep_the_marker_on_the_blank_line() {
        let copied = join_spans(&[
            flow("quoted one", 0..10, "> ", None, Vec::new()),
            flow("quoted two", 0..10, "> ", None, Vec::new()),
        ]);
        assert_eq!(copied, "> quoted one\n>\n> quoted two");
        let tree = crate::markdown::parse_full(&copied);
        assert_eq!(tree.len(), 1, "{copied}");
        let crate::markdown::Block::BlockQuote { children } = &tree.blocks[0].block else {
            panic!("expected one quote, got {copied}");
        };
        assert_eq!(children.len(), 2, "{copied}");
        // A following paragraph is outside the quote, so the blank line is bare.
        assert_eq!(
            join_spans(&[
                flow("quoted one", 0..10, "> ", None, Vec::new()),
                flow("after", 0..5, "", None, Vec::new()),
            ]),
            "> quoted one\n\nafter"
        );
    }
}
