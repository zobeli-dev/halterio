//! A large paste collapses into a card: pasting more than [`MIN_CHARS`]
//! characters or [`MIN_LINES`] lines into the message composer inserts a
//! chip ("Pasted text · 182 lines") instead of filling the input.
//!
//! The card is a link in the prompt, like every other chip, naming the paste
//! by id: `[Pasted text · 182 lines](halterio-paste:3f9c0a1be27d44c5)`. The
//! text itself waits in a store for this run of the app ([`register`]), so
//! the prompt stays as short as what the input shows and every pass the input
//! makes over it per keystroke (Markdown faces, decorations, chips) costs no
//! more than with the label typed. Per-session drafts and undo keep the link;
//! saved drafts (T8) write their cards' text into their own file
//! ([`payloads`], [`restore_payloads`]). On send, [`expand`] puts the text
//! back where the card was, so the agent receives exactly what it would have
//! if the text had been typed: no file is written and the harness call is
//! unchanged.
//!
//! Clicking the card opens [`PastePreview`]: the text, "Paste as text" (the
//! card becomes the plain text, one undo step) and "Remove".
//!
//! Text quoted from a transcript (its right-click menu) is a cite: the same
//! kind of card under its own scheme, `[the first words…](halterio-cite:<id>)`,
//! holding the quote and an optional comment (`super::quote`). It shows as a
//! quote chip with a pencil, and a click edits the comment. Drafts from
//! before cites hold "Selected text" cards ([`SELECTION_PREFIX`]), which still
//! read as cards.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex};

use gpui::AnyElement;

use super::*;
use crate::popover;

pub(crate) const PASTE_SCHEME: &str = "halterio-paste:";
/// A cited selection's card ([`super::quote`]).
pub(crate) const CITE_SCHEME: &str = "halterio-cite:";
/// A paste this long (in characters) collapses into a card. About a page of
/// prose, or half a screen of a log at the composer's width.
pub(crate) const MIN_CHARS: usize = 2_000;
/// A paste of this many lines collapses into a card even when they are short:
/// past this the input grows taller than its maximum and scrolls.
pub(crate) const MIN_LINES: usize = 40;
/// The preview shows this much of a paste; past it, a note says how much more
/// there is. Laying out a megabyte of text would stall the window.
const PREVIEW_MAX_CHARS: usize = 20_000;
/// Every paste's label starts with this, which also guards the parser.
const LABEL_PREFIX: &str = "Pasted text";
/// Every quoted selection's label starts with this.
const SELECTION_PREFIX: &str = "Selected text";
/// Every request staged from the Request tab starts with this (IM46).
const REQUEST_PREFIX: &str = "HTTP request";
/// How much of a one-line selection its label shows, in characters.
#[cfg(test)]
const SELECTION_SNIPPET: usize = 12;
/// A card's id: hex, this long.
const ID_LEN: usize = 16;

/// Pasted texts by id, for this run of the app. Nothing is ever dropped: a
/// card can live on in a draft, the undo history or the clipboard.
static PASTES: LazyLock<Mutex<HashMap<String, Arc<str>>>> = LazyLock::new(Default::default);

/// Keep `text` and return its new id.
pub(crate) fn register(text: &str) -> String {
    let id: String = uuid::Uuid::new_v4().simple().to_string()[..ID_LEN].to_string();
    PASTES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(id.clone(), Arc::from(text));
    id
}

fn lookup(id: &str) -> Option<Arc<str>> {
    PASTES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(id)
        .cloned()
}

/// The text of every card in `raw`, by id: what a saved draft writes down.
pub(crate) fn payloads(raw: &str) -> BTreeMap<String, String> {
    paste_cards(raw)
        .into_iter()
        .filter_map(|card| Some((card.id.clone(), card.text()?.to_string())))
        .collect()
}

/// Put a saved draft's cards back in the store.
pub(crate) fn restore_payloads(payloads: &BTreeMap<String, String>) {
    if payloads.is_empty() {
        return;
    }
    let mut pastes = PASTES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (id, text) in payloads {
        pastes
            .entry(id.clone())
            .or_insert_with(|| Arc::from(text.as_str()));
    }
}

/// Whether every card in `raw` still has its text (a prompt copied in an
/// earlier run of the app doesn't).
pub(crate) fn cards_resolve(raw: &str) -> bool {
    paste_cards(raw).iter().all(|card| card.text().is_some())
}

/// Lines in `text`, ignoring one trailing newline.
fn line_count(text: &str) -> usize {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    if text.is_empty() {
        0
    } else {
        text.split('\n').count()
    }
}

/// Whether a paste of `text` collapses into a card.
pub(crate) fn collapses(text: &str) -> bool {
    // Cheap bounds first: a short string can't reach either threshold.
    if text.len() < MIN_LINES {
        return false;
    }
    line_count(text) >= MIN_LINES || text.chars().count() >= MIN_CHARS
}

/// `1234` → `"1,234"`.
fn grouped(n: usize) -> String {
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

/// The card's label: lines when there are several, else characters.
pub(crate) fn label(text: &str) -> String {
    match line_count(text) {
        0 | 1 => format!(
            "{LABEL_PREFIX} · {} characters",
            grouped(text.chars().count())
        ),
        lines => format!("{LABEL_PREFIX} · {} lines", grouped(lines)),
    }
}

/// Keep `text` and return the link that stands for it in the prompt.
pub(crate) fn card_link(text: &str) -> String {
    format!("[{}]({PASTE_SCHEME}{})", label(text), register(text))
}

/// A quoted selection's label: its lines when there are several, else its
/// first words ("Selected text · “the retry lo…”"). Short enough that the
/// chip never shortens it.
#[cfg(test)]
pub(crate) fn selection_label(selection: &str) -> String {
    let selection = selection.trim();
    let lines = line_count(selection);
    if lines > 1 {
        return format!("{SELECTION_PREFIX} · {} lines", grouped(lines));
    }
    // Only plain characters: the label sits inside a Markdown link.
    let words = plain_label(selection);
    if words.is_empty() {
        return SELECTION_PREFIX.to_string();
    }
    let snippet = if words.chars().count() <= SELECTION_SNIPPET {
        words
    } else {
        let cut: String = words.chars().take(SELECTION_SNIPPET - 1).collect();
        format!("{}…", cut.trim_end())
    };
    format!("{SELECTION_PREFIX} · “{snippet}”")
}

/// Keep `text` and return the cite card that stands for it, labeled `label`
/// (plain characters only, see [`plain_label`]).
pub(crate) fn cite_card_link(label: &str, text: &str) -> String {
    format!("[{label}]({CITE_SCHEME}{})", register(text))
}

/// `text`'s words with nothing a Markdown link label would read as markup.
pub(crate) fn plain_label(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '[' | ']' | '(' | ')' | '`' | '*' | '_' | '\\' | '<' | '>' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A "Selected text" card as drafts from before cites hold them.
#[cfg(test)]
pub(crate) fn selection_card_link(selection: &str, quoted: &str) -> String {
    format!(
        "[{}]({PASTE_SCHEME}{})",
        selection_label(selection),
        register(quoted)
    )
}

/// Keep `text` (a request and its response from the Request tab, already
/// redacted) and return the card that stands for it:
/// `HTTP request · GET /api/users · 200`.
pub(crate) fn request_card_link(detail: &str, text: &str) -> String {
    // Only plain characters: the label sits inside a Markdown link.
    let detail: String = detail
        .chars()
        .map(|c| match c {
            '[' | ']' | '(' | ')' | '`' | '*' | '_' | '\\' | '<' | '>' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(60)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let label = if detail.is_empty() {
        REQUEST_PREFIX.to_string()
    } else {
        format!("{REQUEST_PREFIX} · {detail}")
    };
    format!("[{label}]({PASTE_SCHEME}{})", register(text))
}

/// Whether `raw` may hold a card of either kind (a cheap check first).
pub(crate) fn has_cards(raw: &str) -> bool {
    raw.contains(PASTE_SCHEME) || raw.contains(CITE_SCHEME)
}

/// One card in a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasteCard {
    /// The whole link.
    pub range: Range<usize>,
    pub label: String,
    pub id: String,
    /// A cite ([`CITE_SCHEME`]) rather than a paste.
    pub cite: bool,
}

impl PasteCard {
    /// The pasted text, or `None` when this run of the app doesn't have it.
    pub(crate) fn text(&self) -> Option<Arc<str>> {
        lookup(&self.id)
    }
}

/// The cards in `raw`, in order. Only links of the exact shape [`card_link`]
/// and [`cite_card_link`] write count.
pub(crate) fn paste_cards(raw: &str) -> Vec<PasteCard> {
    let mut cards = scan_cards(raw, PASTE_SCHEME);
    let cites = scan_cards(raw, CITE_SCHEME);
    if !cites.is_empty() {
        cards.extend(cites);
        cards.sort_by_key(|card| card.range.start);
    }
    cards
}

fn scan_cards(raw: &str, scheme: &str) -> Vec<PasteCard> {
    if !raw.contains(scheme) {
        return Vec::new();
    }
    let cite = scheme == CITE_SCHEME;
    let marker = format!("]({scheme}");
    let mut cards = Vec::new();
    let mut from = 0;
    while let Some(found) = raw[from..].find(&marker) {
        let close = from + found;
        from = close + marker.len();
        let Some(open) = raw[..close].rfind('[') else {
            continue;
        };
        let label = &raw[open + 1..close];
        let known = cite
            || label.starts_with(LABEL_PREFIX)
            || label.starts_with(SELECTION_PREFIX)
            || label.starts_with(REQUEST_PREFIX);
        if !known || label.is_empty() || label.contains([']', '\n']) {
            continue;
        }
        let id_start = close + marker.len();
        let id_end = id_start + ID_LEN;
        let Some(id) = raw.get(id_start..id_end) else {
            continue;
        };
        if !id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || raw.as_bytes().get(id_end) != Some(&b')')
        {
            continue;
        }
        cards.push(PasteCard {
            range: open..id_end + 1,
            label: label.to_string(),
            id: id.to_string(),
            cite,
        });
        from = id_end + 1;
    }
    cards
}

/// `raw` with every card replaced by the text it holds: what the agent gets.
/// A card whose text this run doesn't have (a prompt from an earlier run)
/// sends its label.
pub(crate) fn expand(raw: &str) -> Cow<'_, str> {
    let cards = paste_cards(raw);
    if cards.is_empty() {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut at = 0;
    for card in cards {
        out.push_str(&raw[at..card.range.start]);
        match card.text() {
            Some(text) => out.push_str(&text),
            None => out.push_str(&card.label),
        }
        at = card.range.end;
    }
    out.push_str(&raw[at..]);
    Cow::Owned(out)
}

/// `raw` with every card shown as its label (draft titles, search).
pub(crate) fn labels_only(raw: &str) -> Cow<'_, str> {
    if !has_cards(raw) {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut at = 0;
    for card in paste_cards(raw) {
        out.push_str(&raw[at..card.range.start]);
        out.push_str(&card.label);
        at = card.range.end;
    }
    out.push_str(&raw[at..]);
    Cow::Owned(out)
}

/// What sent messages looked like before their cards were expanded, so prompt
/// recall can bring the cards back. In memory only and bounded: after a
/// restart, recall shows the text.
#[derive(Debug, Default)]
pub(crate) struct SentCards {
    /// (sent text as recall sees it, the prompt with its cards), oldest first.
    entries: std::collections::VecDeque<(String, String)>,
}

impl SentCards {
    const LIMIT: usize = 64;

    /// Remember that `raw` (with cards) went out as `sent`.
    pub(crate) fn remember(&mut self, sent: &str, raw: &str) {
        let (sent, raw) = (sent.trim(), raw.trim());
        if sent == raw {
            return;
        }
        self.entries.retain(|(known, _)| known != sent);
        if self.entries.len() == Self::LIMIT {
            self.entries.pop_front();
        }
        self.entries.push_back((sent.to_string(), raw.to_string()));
    }

    /// The prompt with its cards for a sent text, if it had any.
    pub(crate) fn raw_for(&self, sent: &str) -> Option<&str> {
        let sent = sent.trim();
        self.entries
            .iter()
            .rev()
            .find(|(known, _)| known == sent)
            .map(|(_, raw)| raw.as_str())
    }
}

/// The open preview of one card.
pub(crate) struct PastePreview {
    /// The card's link, to find it again in the input (it may have moved).
    link: String,
    label: String,
    text: SharedString,
    /// Characters left out of the preview.
    hidden_chars: usize,
    lines: usize,
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    focus_pending: bool,
}

impl ComposerInput {
    /// Big pastes collapse only in the message composer, whose prompt is sent
    /// through [`expand`]. Other inputs (search fields, comments) keep text.
    fn collapses_pastes(&self) -> bool {
        self.key_context == MESSAGE_COMPOSER_CONTEXT
            && self.mentions_enabled
            && !self.single_line
            && !self.masked
    }

    /// What a paste of `text` inserts: a card for a big one, else the text.
    pub(super) fn paste_card_for(&self, text: &str) -> Option<String> {
        (self.collapses_pastes() && collapses(text)).then(|| card_link(text))
    }

    /// The card under `position`, as its link.
    fn paste_card_at(&self, position: Point<Pixels>) -> Option<String> {
        self.mention_hits
            .iter()
            .find(|hit| hit.bounds.contains(&position))
            .and_then(|hit| self.content.get(hit.target.range.clone()))
            .filter(|link| is_paste_link(link))
            .map(str::to_owned)
    }

    /// Whether the chip at `range` is a card (no path tooltip for those).
    pub(super) fn is_paste_chip(&self, range: &Range<usize>) -> bool {
        self.content.get(range.clone()).is_some_and(is_paste_link)
    }

    /// Mouse down: remember a press on a card, as for image chips.
    pub(super) fn press_paste_card(&mut self, position: Point<Pixels>, place_caret: bool) {
        self.paste_press = place_caret
            .then(|| self.paste_card_at(position))
            .flatten()
            .map(|link| (link, position));
    }

    /// Mouse up: a click that starts and ends on the same card opens it.
    pub(super) fn release_paste_card(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((link, down)) = self.paste_press.take()
            && self.paste_card_at(position).as_deref() == Some(link.as_str())
            && (position - down).magnitude() <= 4.0
        {
            cx.emit(ComposerInputEvent::OpenPaste(link));
        }
    }

    /// Replace the card `link` with `replacement` (the text, or nothing), as
    /// one undo step. `false` when the card is no longer in the input.
    pub(super) fn replace_paste_card(
        &mut self,
        link: &str,
        replacement: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.read_only || self.marked_range.is_some() {
            return false;
        }
        let Some(start) = self.content.find(link) else {
            return false;
        };
        let range = start..start + link.len();
        self.invalidate_mention_tooltip();
        self.last_edit = None;
        self.record_edit(&range, replacement);
        self.last_edit = None;
        self.edit_revision = self.edit_revision.wrapping_add(1);
        self.content.replace_range(range.clone(), replacement);
        let cursor = range.start + replacement.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.caret_affinity = CaretAffinity::Downstream;
        self.preferred_column = None;
        self.refresh_projection();
        self.follow_cursor = true;
        self.reset_blink();
        self.needs_measure = true;
        cx.emit(ComposerInputEvent::Edited);
        cx.notify();
        true
    }
}

fn is_paste_link(link: &str) -> bool {
    link.starts_with('[')
        && has_cards(link)
        && paste_cards(link).first().map(|card| card.range.len()) == Some(link.len())
}

impl Composer {
    /// A card was clicked: show its text.
    pub(super) fn open_paste_preview(&mut self, link: String, cx: &mut Context<Self>) {
        let Some(card) = paste_cards(&link).into_iter().next() else {
            return;
        };
        let Some(text) = card.text().map(|text| text.to_string()) else {
            return;
        };
        if card.cite {
            return self.open_cite_editor(link, &text, cx);
        }
        let lines = line_count(&text);
        let (shown, hidden_chars) = match text.char_indices().nth(PREVIEW_MAX_CHARS) {
            Some((cut, _)) => (text[..cut].to_string(), text[cut..].chars().count()),
            None => (text, 0),
        };
        self.paste_preview = Some(PastePreview {
            link,
            label: card.label,
            text: shown.into(),
            hidden_chars,
            lines,
            focus: cx.focus_handle(),
            scroll: gpui::ScrollHandle::new(),
            focus_pending: true,
        });
        cx.notify();
    }

    fn close_paste_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.paste_preview.take().is_some() {
            let focus = self.input.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    /// "Paste as text" (`expand`) or "Remove".
    fn resolve_paste_card(&mut self, expand: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.paste_preview.as_ref() else {
            return;
        };
        let link = preview.link.clone();
        let replacement = if expand {
            paste_cards(&link)
                .first()
                .and_then(|card| card.text())
                .map(|text| text.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        self.input.update(cx, |input, cx| {
            input.replace_paste_card(&link, &replacement, cx)
        });
        self.close_paste_preview(window, cx);
    }

    /// The preview dialog, while one is open.
    pub(super) fn render_paste_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let preview = self.paste_preview.as_mut()?;
        if std::mem::take(&mut preview.focus_pending) {
            window.focus(&preview.focus, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let viewport = window.viewport_size();
        // A quoted selection was never pasted.
        let expand_label = if preview.label.starts_with(SELECTION_PREFIX)
            || preview.label.starts_with(REQUEST_PREFIX)
        {
            "Insert as text"
        } else {
            "Paste as text"
        };
        let detail = match (preview.lines, preview.hidden_chars) {
            (_, 0) => None,
            (_, hidden) => Some(format!(
                "Showing the start. {} more characters are sent with the message.",
                grouped(hidden)
            )),
        };
        let body = div()
            .id("paste-preview-text")
            .mt(px(12.0))
            .flex_1()
            .min_h_0()
            .max_h(viewport.height * 0.55)
            .overflow_y_scroll()
            .track_scroll(&preview.scroll)
            .p(px(12.0))
            .rounded(px(8.0))
            .bg(crate::theme::ink(0.04))
            .border_1()
            .border_color(crate::theme::hairline(0.08))
            .font_family(theme.font_mono.clone())
            .text_size(crate::typography::ui_rems(12.0))
            .line_height(px(18.0))
            .text_color(theme.text)
            .child(preview.text.clone());
        let card = popover::dialog_card(&theme)
            .id("paste-preview")
            .w(px(640.0))
            .max_w(viewport.width - px(48.0))
            .max_h(viewport.height * 0.8)
            .track_focus(&preview.focus)
            .key_context("PastePreview")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_paste_preview(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.close_paste_preview(window, cx);
            }))
            .child(popover::dialog_title(&theme, &preview.label))
            .child(body)
            .children(detail.map(|detail| {
                div()
                    .mt(px(8.0))
                    .child(popover::dialog_body(&theme, detail))
            }))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Remove", "paste-preview-remove")
                            .id("paste-preview-remove")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.resolve_paste_card(false, window, cx)
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        popover::btn_ghost(&theme, expand_label, "paste-preview-expand")
                            .id("paste-preview-expand")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.resolve_paste_card(true, window, cx)
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, "Done")
                            .id("paste-preview-done")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_paste_preview(window, cx)
                            })),
                    ),
            )
            .into_any_element();
        Some(popover::modal("paste-preview-dialog", viewport, card))
    }
}

/// [`card_link`], for the fixture's bench.
#[cfg(feature = "composer-polish-fixture")]
pub fn fixture_card_link(text: &str) -> String {
    card_link(text)
}

#[cfg(feature = "composer-polish-fixture")]
impl Composer {
    /// Type `before`, paste `pasted` the way the clipboard does, type `after`.
    /// With `open`, click the card too.
    pub fn fixture_paste_text(
        &mut self,
        before: &str,
        pasted: &str,
        after: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let link = card_link(pasted);
        self.input.update(cx, |input, cx| {
            input.set_text(format!("{before}{link}{after}"), cx)
        });
        if open {
            self.open_paste_preview(link, cx);
        }
    }

    /// Replace the prompt, caret at the end.
    pub fn fixture_set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Type `text` at the caret as the keyboard does.
    pub fn fixture_type(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.replace_text_in_range(None, text, window, cx)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(lines: usize) -> String {
        (1..=lines)
            .map(|n| format!("2026-11-14T10:{n:02}:00Z worker[{n}] step {n} finished\n"))
            .collect()
    }

    #[test]
    fn thresholds() {
        assert!(!collapses("short"));
        assert!(!collapses(&log(39)));
        assert!(collapses(&log(40)));
        assert!(!collapses(&"x".repeat(MIN_CHARS - 1)));
        assert!(collapses(&"x".repeat(MIN_CHARS)));
        // Characters, not bytes: 1,999 two-byte letters stay text.
        assert!(!collapses(&"é".repeat(MIN_CHARS - 1)));
        // A trailing newline doesn't add a line.
        assert_eq!(line_count("a\nb\n"), 2);
        assert_eq!(line_count(""), 0);
    }

    #[test]
    fn labels_count_lines_or_characters() {
        assert_eq!(label(&log(182)), "Pasted text · 182 lines");
        assert_eq!(label(&log(1204)), "Pasted text · 1,204 lines");
        assert_eq!(label(&"x".repeat(2500)), "Pasted text · 2,500 characters");
    }

    #[test]
    fn round_trip_to_the_sent_text() {
        let pasted = format!("fn main() {{\n    println!(\"[x](y)\");\n}}\n{}", log(50));
        let raw = format!("Look at this:\n{}\nand fix it.", card_link(&pasted));
        let cards = paste_cards(&raw);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].text().as_deref(), Some(pasted.as_str()));
        // The agent gets the text where the card was, as if typed.
        assert_eq!(
            expand(&raw),
            format!("Look at this:\n{pasted}\nand fix it.")
        );
        assert_eq!(
            labels_only(&raw),
            "Look at this:\nPasted text · 53 lines\nand fix it."
        );
    }

    #[test]
    fn two_cards_expand_in_place_and_plain_text_is_untouched() {
        let (a, b) = (log(45), "y".repeat(3000));
        let raw = format!("{} then {}", card_link(&a), card_link(&b));
        assert_eq!(expand(&raw), format!("{a} then {b}"));
        let plain = "no cards here [Pasted text](https://example.com)";
        assert!(matches!(expand(plain), Cow::Borrowed(_)));
    }

    #[test]
    fn malformed_cards_are_not_cards() {
        for raw in [
            "[Other](halterio-paste:0123456789abcdef)",
            "[Pasted text](halterio-paste:)",
            "[Pasted text](halterio-paste:0123456789abcdeg)",
            "[Pasted text](halterio-paste:0123456789abcdef0)",
            "[Pasted\ntext](halterio-paste:0123456789abcdef)",
        ] {
            assert!(paste_cards(raw).is_empty(), "{raw}");
            assert_eq!(expand(raw), raw);
        }
        // A card this run never saw goes out as its label, never the id.
        let raw = "[Pasted text · 2 lines](halterio-paste:0000000000000000)";
        assert_eq!(paste_cards(raw).len(), 1);
        assert!(!cards_resolve(raw));
        assert_eq!(expand(raw), "Pasted text · 2 lines");
    }

    #[test]
    fn selection_labels_tell_a_quote_from_a_paste() {
        assert_eq!(
            selection_label("one\ntwo\nthree\n"),
            "Selected text · 3 lines"
        );
        assert_eq!(selection_label("  short  "), "Selected text · “short”");
        assert_eq!(
            selection_label("the retry loop never resets its backoff"),
            "Selected text · “the retry l…”"
        );
        // Markdown in the words would break the link it sits in.
        assert_eq!(selection_label("`fix` [it]"), "Selected text · “fix it”");
        assert_eq!(selection_label("**"), "Selected text");
        // Short enough that the chip shows it whole.
        assert!(selection_label(&"w".repeat(80)).chars().count() <= 32);
        let link = selection_card_link("a quote", "> a quote");
        let cards = paste_cards(&link);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].label, "Selected text · “a quote”");
        assert_eq!(expand(&link), "> a quote");
        assert_eq!(labels_only(&link), "Selected text · “a quote”");
    }

    #[test]
    fn a_saved_draft_carries_its_cards_text() {
        let pasted = log(70);
        let raw = format!("see {}", card_link(&pasted));
        let saved = payloads(&raw);
        assert_eq!(saved.len(), 1);
        // A later run: same id, text from the draft's file.
        let id = saved.keys().next().unwrap().clone();
        PASTES.lock().unwrap().remove(&id);
        assert!(!cards_resolve(&raw));
        restore_payloads(&saved);
        assert!(cards_resolve(&raw));
        assert_eq!(expand(&raw), format!("see {pasted}"));
    }

    #[test]
    fn a_saved_draft_is_titled_with_the_card_label() {
        use super::super::draft_store::{DraftContents, DraftSummary};
        let contents = DraftContents {
            text: format!("Look at {} please", card_link(&log(50))),
            attachments: Vec::new(),
        };
        let summary = DraftSummary::new(&contents, None, None);
        assert_eq!(summary.title(), "Look at Pasted text · 50 lines please");
        assert!(!summary.search_text().contains(PASTE_SCHEME));
    }

    #[gpui::test]
    fn a_big_paste_becomes_a_card_that_sends_as_the_text(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        let big = log(100);
        handle
            .update(cx, |composer, window, cx| {
                composer.input.update(cx, |input, cx| {
                    input.set_text("Before ", cx);
                    cx.write_to_clipboard(ClipboardItem::new_string("short".into()));
                    input.paste(&Paste, window, cx);
                    assert_eq!(input.text(), "Before short");

                    cx.write_to_clipboard(ClipboardItem::new_string(big.clone()));
                    input.paste(&Paste, window, cx);
                    let cards = paste_cards(input.text());
                    assert_eq!(cards.len(), 1, "{}", input.text());
                    assert_eq!(cards[0].label, "Pasted text · 100 lines");
                    assert_eq!(expand(input.text()), format!("Before short{big}"));
                    assert!(
                        input
                            .projection
                            .mentions
                            .iter()
                            .any(|(link, _)| link.kind == ChipKind::Paste),
                        "the card shows as a chip"
                    );
                    assert!(
                        input.text().len() < 100 && input.projection.display.len() < 100,
                        "the prompt holds the card, not the text"
                    );

                    // Copying across the card copies the text it holds.
                    input.selected_range = 0..input.text().len();
                    let (raw, plain) = input.clipboard_selection().unwrap();
                    assert_eq!(raw, input.text());
                    assert_eq!(plain, format!("Before short{big}"));

                    // One undo step each way.
                    input.undo(&Undo, window, cx);
                    assert_eq!(input.text(), "Before short");
                    input.redo(&Redo, window, cx);
                    assert_eq!(paste_cards(input.text()).len(), 1);
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn other_inputs_keep_a_big_paste_as_text(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
        });
        let big = log(100);
        let window = cx.add_window(|_, cx| ComposerInput::new("Search", cx));
        window
            .update(cx, |input, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(big.clone()));
                input.paste(&Paste, window, cx);
                assert_eq!(input.text(), big);
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_preview_turns_the_card_into_text_or_removes_it(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        let big = log(60);
        let link = card_link(&big);
        handle
            .update(cx, |composer, window, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text(format!("a {link} b"), cx));
                composer.open_paste_preview(link.clone(), cx);
                let preview = composer.paste_preview.as_ref().unwrap();
                assert_eq!(preview.label, "Pasted text · 60 lines");
                assert_eq!(preview.text.as_ref(), big);
                composer.resolve_paste_card(true, window, cx);
                assert!(composer.paste_preview.is_none());
                assert_eq!(composer.input.read(cx).text(), format!("a {big} b"));

                composer
                    .input
                    .update(cx, |input, cx| input.set_text(format!("a {link} b"), cx));
                composer.open_paste_preview(link.clone(), cx);
                composer.resolve_paste_card(false, window, cx);
                assert_eq!(composer.input.read(cx).text(), "a  b");
                // Undo brings the card back.
                composer
                    .input
                    .update(cx, |input, cx| input.undo(&Undo, window, cx));
                assert_eq!(composer.input.read(cx).text(), format!("a {link} b"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_huge_paste_previews_its_start(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        let big = "z".repeat(PREVIEW_MAX_CHARS + 500);
        handle
            .update(cx, |composer, _, cx| {
                composer.open_paste_preview(card_link(&big), cx);
                let preview = composer.paste_preview.as_ref().unwrap();
                assert_eq!(preview.text.len(), PREVIEW_MAX_CHARS);
                assert_eq!(preview.hidden_chars, 500);
            })
            .unwrap();
    }

    #[gpui::test]
    fn switching_sessions_keeps_the_card_in_the_draft(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        let link = card_link(&log(80));
        let select = |chat: &str, cx: &mut gpui::TestAppContext| {
            let chat = chat.to_string();
            handle
                .update(cx, |composer, _, cx| {
                    composer.state.update(cx, |state, cx| {
                        state.selected_chat = Some(chat);
                        cx.notify();
                    })
                })
                .unwrap();
            cx.run_until_parked();
        };
        let text = |cx: &mut gpui::TestAppContext| {
            handle
                .read_with(cx, |composer, cx| composer.input.read(cx).text().to_owned())
                .unwrap()
        };
        select("a", cx);
        handle
            .update(cx, |composer, _, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text(format!("see {link}"), cx))
            })
            .unwrap();
        select("b", cx);
        assert_eq!(text(cx), "");
        select("a", cx);
        assert_eq!(text(cx), format!("see {link}"));
    }

    #[test]
    fn sent_cards_restore_the_prompt_with_its_cards() {
        let pasted = log(60);
        let raw = format!("see {}", card_link(&pasted));
        let sent = expand(&raw).into_owned();
        let mut memory = SentCards::default();
        memory.remember(&sent, &raw);
        memory.remember("plain", "plain");
        assert_eq!(memory.raw_for(&format!("  {sent}\n")), Some(raw.as_str()));
        assert_eq!(memory.raw_for("plain"), None);
        for n in 0..SentCards::LIMIT {
            memory.remember(&format!("s{n}"), &format!("r{n}"));
        }
        assert_eq!(memory.raw_for(&sent), None, "bounded");
    }
}
