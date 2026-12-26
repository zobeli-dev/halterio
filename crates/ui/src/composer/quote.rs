//! Text selected in a transcript, cited in a composer: "Add to message",
//! "Ask in a side chat" and "New session" on the transcript's right-click
//! menu (`crate::transcript::selection_actions`). The selection goes in as one
//! cite card ([`super::paste_card::cite_card_link`]): a quote chip showing its
//! first words, with a pencil, and a blank line after it for the question.
//! The card holds the selection as a Markdown block quote (Markdown kept) and
//! the optional comment after it, which is what the agent receives where the
//! card is. Clicking the chip opens [`CiteEditor`]: the quote, the comment to
//! change, and "Remove". Nothing is sent.

use gpui::AnyElement;

use super::*;
use crate::popover;

/// How much of a selection its chip shows, in characters.
const CITE_SNIPPET: usize = 32;
/// The comment field's hint.
pub(crate) const COMMENT_PLACEHOLDER: &str = "Add an optional comment…";

/// `text` as a Markdown block quote: every line behind `> ` (a bare `>` for
/// a blank one, so the quote doesn't break), trailing blank lines dropped.
pub(crate) fn quote(text: &str) -> String {
    let text = text.trim_end();
    let text = text.trim_start_matches(['\n', '\r']);
    text.lines()
        .map(|line| {
            let line = line.trim_end();
            if line.is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A block quote's text without its marks (the editor shows the words).
fn unquote(quoted: &str) -> String {
    quoted
        .lines()
        .map(|line| {
            line.strip_prefix("> ")
                .or_else(|| line.strip_prefix('>'))
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A cite chip's label: the selection's first words, on one line.
pub(crate) fn cite_label(selection: &str) -> String {
    let words = super::paste_card::plain_label(selection);
    if words.is_empty() {
        return "Quote".to_string();
    }
    if words.chars().count() <= CITE_SNIPPET {
        return words;
    }
    let cut: String = words.chars().take(CITE_SNIPPET - 1).collect();
    format!("{}…", cut.trim_end())
}

/// What a cite sends: the quote (already `> `-marked), then the comment.
/// A quote has no blank line in it ([`quote`] marks those `>`), so the first
/// blank line is where the comment starts ([`split_cite`]).
fn cite_text(quoted: &str, comment: &str) -> String {
    let comment = comment.trim();
    if comment.is_empty() {
        quoted.to_string()
    } else {
        format!("{quoted}\n\n{comment}")
    }
}

/// A cite's text back as its quote and its comment.
pub(crate) fn split_cite(text: &str) -> (&str, &str) {
    text.split_once("\n\n").unwrap_or((text, ""))
}

/// The card for `selection` with `comment`, or `None` for an empty one.
pub(crate) fn cite_link(selection: &str, comment: &str) -> Option<String> {
    let quoted = quote(selection);
    if quoted.is_empty() {
        return None;
    }
    Some(super::paste_card::cite_card_link(
        &cite_label(selection),
        &cite_text(&quoted, comment),
    ))
}

/// `draft` with `quote` added: after what's there, a blank line between, and
/// a blank line after it for the question.
fn with_quote(draft: &str, quote: &str) -> String {
    let draft = draft.trim_end();
    if draft.is_empty() {
        format!("{quote}\n\n")
    } else {
        format!("{draft}\n\n{quote}\n\n")
    }
}

impl ComposerInput {
    /// Append `block` after the text, as one undo step, caret at the end.
    fn append_block(&mut self, block: &str, cx: &mut Context<Self>) -> bool {
        if self.read_only || self.marked_range.is_some() {
            return false;
        }
        let next = with_quote(&self.content, block);
        let range = 0..self.content.len();
        self.invalidate_mention_tooltip();
        self.last_edit = None;
        self.record_edit(&range, &next);
        self.last_edit = None;
        self.edit_revision = self.edit_revision.wrapping_add(1);
        self.content = next;
        let end = self.content.len();
        self.selected_range = end..end;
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

/// The open editor of one cite card.
pub(crate) struct CiteEditor {
    /// The card's link, to find it again in the input (it may have moved).
    link: String,
    label: String,
    /// The quote with its `> ` marks, as the card holds it.
    quoted: String,
    /// The quote's words, for the preview.
    shown: SharedString,
    comment: Entity<ComposerInput>,
    _events: gpui::Subscription,
    scroll: gpui::ScrollHandle,
    focus_pending: bool,
}

impl Composer {
    /// Cite `selection` with `comment` in the draft of `key` (the chat id,
    /// `""` for the new-session canvas). The draft on screen takes it as an
    /// edit; another one (a canvas this composer is about to switch to) gets
    /// it in its stored draft, which the switch then loads.
    pub(crate) fn add_quote_for(
        &mut self,
        key: &str,
        selection: &str,
        comment: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = cite_link(selection, comment) else {
            return;
        };
        if key == self.current_key {
            let added = self
                .input
                .update(cx, |input, cx| input.append_block(&block, cx));
            if !added {
                self.show_error("Finish typing first, then add the quote.", cx);
                return;
            }
        } else {
            let draft = self.drafts.entry(key.to_string()).or_default();
            *draft = with_quote(draft, &block);
        }
        self.focus_pending = true;
        cx.notify();
    }

    /// Put a card (a [`super::paste_card`] link) into the draft of `key`,
    /// as [`Self::add_quote_for`] does with a quote: the Request tab's "Add
    /// to chat" (IM46).
    pub(crate) fn add_card_for(&mut self, key: &str, card: &str, cx: &mut Context<Self>) {
        if key == self.current_key {
            let added = self
                .input
                .update(cx, |input, cx| input.append_block(card, cx));
            if !added {
                self.show_error("Finish typing first, then add the request.", cx);
                return;
            }
        } else {
            let draft = self.drafts.entry(key.to_string()).or_default();
            *draft = with_quote(draft, card);
        }
        self.focus_pending = true;
        cx.notify();
    }

    /// [`Self::add_quote_for`] the draft on screen.
    pub(crate) fn add_quote(&mut self, selection: &str, comment: &str, cx: &mut Context<Self>) {
        let key = self.current_key.clone();
        self.add_quote_for(&key, selection, comment, cx);
    }

    /// A cite card was clicked: show its quote and comment.
    pub(super) fn open_cite_editor(&mut self, link: String, text: &str, cx: &mut Context<Self>) {
        let Some(card) = super::paste_card::paste_cards(&link).into_iter().next() else {
            return;
        };
        let (quoted, comment) = split_cite(text);
        let input = cx.new(|cx| {
            let mut input = ComposerInput::new(COMMENT_PLACEHOLDER, cx);
            input.set_text(comment, cx);
            input
        });
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.save_cite(cx);
            }
        });
        self.cite_editor = Some(CiteEditor {
            link,
            label: card.label,
            quoted: quoted.to_string(),
            shown: unquote(quoted).into(),
            comment: input,
            _events: events,
            scroll: gpui::ScrollHandle::new(),
            focus_pending: true,
        });
        cx.notify();
    }

    fn close_cite_editor(&mut self, cx: &mut Context<Self>) {
        if self.cite_editor.take().is_some() {
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Save: the card becomes a new one with the comment, as one undo step.
    fn save_cite(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.cite_editor.as_ref() else {
            return;
        };
        let comment = editor.comment.read(cx).text().to_string();
        let replacement =
            super::paste_card::cite_card_link(&editor.label, &cite_text(&editor.quoted, &comment));
        let link = editor.link.clone();
        self.input.update(cx, |input, cx| {
            input.replace_paste_card(&link, &replacement, cx)
        });
        self.close_cite_editor(cx);
    }

    fn remove_cite(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.cite_editor.as_ref().map(|editor| editor.link.clone()) else {
            return;
        };
        self.input
            .update(cx, |input, cx| input.replace_paste_card(&link, "", cx));
        self.close_cite_editor(cx);
    }

    /// The editor dialog, while one is open.
    pub(super) fn render_cite_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editor = self.cite_editor.as_mut()?;
        if std::mem::take(&mut editor.focus_pending) {
            let focus = editor.comment.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let viewport = window.viewport_size();
        let quote = div()
            .id("cite-editor-quote")
            .mt(px(12.0))
            .max_h(viewport.height * 0.4)
            .overflow_y_scroll()
            .track_scroll(&editor.scroll)
            .pl(px(12.0))
            .border_l_2()
            .border_color(crate::theme::hairline(0.18))
            .text_size(crate::typography::ui_rems(13.0))
            .line_height(px(19.0))
            .text_color(theme.text_muted)
            .child(editor.shown.clone());
        let card = popover::dialog_card(&theme)
            .id("cite-editor")
            .w(px(480.0))
            .max_w(viewport.width - px(48.0))
            .key_context("CiteEditor")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_cite_editor(cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_cite_editor(cx)))
            .child(popover::dialog_title(&theme, "Quote"))
            .child(quote)
            .child(
                div().mt(px(14.0)).child(popover::dialog_field(
                    div()
                        .min_h(px(44.0))
                        .child(editor.comment.clone())
                        .into_any_element(),
                )),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Remove", "cite-editor-remove")
                            .id("cite-editor-remove")
                            .on_click(cx.listener(|this, _, _, cx| this.remove_cite(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "cite-editor-cancel")
                            .id("cite-editor-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_cite_editor(cx))),
                    )
                    .child(
                        popover::btn_primary(&theme, "Save")
                            .id("cite-editor-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_cite(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("cite-editor-dialog", viewport, card))
    }
}

#[cfg(feature = "composer-polish-fixture")]
impl Composer {
    /// Type `draft`, then cite each of `selections` (with its comment) as the
    /// transcript's "Add to message" does. With `open`, click the last chip.
    pub fn fixture_quote(
        &mut self,
        draft: &str,
        selections: &[(&str, &str)],
        open: bool,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| input.set_text(draft, cx));
        for (selection, comment) in selections {
            self.add_quote(selection, comment, cx);
        }
        let text = self.input.read(cx).text().to_string();
        if open && let Some(card) = super::paste_card::paste_cards(&text).pop() {
            self.open_paste_preview(text[card.range].to_string(), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quote_format() {
        assert_eq!(quote("one line"), "> one line");
        assert_eq!(
            quote("\nFirst paragraph.\n\n- a list\n  - nested  \n\n\n"),
            "> First paragraph.\n>\n> - a list\n>   - nested"
        );
        assert_eq!(
            quote("```rust\nfn x() {}\n```"),
            "> ```rust\n> fn x() {}\n> ```"
        );
        assert_eq!(quote("  \n\n"), "");
        assert_eq!(unquote("> a\n>\n> b"), "a\n\nb");
    }

    #[test]
    fn a_cite_holds_its_quote_then_its_comment() {
        assert_eq!(cite_text("> a\n>\n> b", "  why?  "), "> a\n>\n> b\n\nwhy?");
        assert_eq!(cite_text("> a", " "), "> a");
        assert_eq!(
            split_cite("> a\n>\n> b\n\nwhy?\n\nreally"),
            ("> a\n>\n> b", "why?\n\nreally")
        );
        assert_eq!(split_cite("> a"), ("> a", ""));
    }

    #[test]
    fn a_cite_label_is_the_first_words() {
        assert_eq!(cite_label("short"), "short");
        assert_eq!(
            cite_label("**Already built,** only the doc row is stale: IM28"),
            "Already built, only the doc row…"
        );
        assert_eq!(cite_label("two\nlines"), "two lines");
        assert_eq!(cite_label("**"), "Quote");
        assert!(cite_label(&"w".repeat(80)).chars().count() <= CITE_SNIPPET);
    }

    #[test]
    fn a_quote_goes_after_the_draft_with_room_for_the_question() {
        assert_eq!(with_quote("", "> q"), "> q\n\n");
        assert_eq!(with_quote("Draft\n\n", "> q"), "Draft\n\n> q\n\n");
    }

    #[gpui::test]
    fn a_quote_lands_as_a_cite_in_the_draft_on_screen_or_the_one_it_names(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::paste_card::{expand, paste_cards};
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        handle
            .update(cx, |composer, window, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("Why?", cx));
                composer.add_quote("the answer\nis 42", "Is it?", cx);
                let text = composer.input.read(cx).text().to_string();
                let cards = paste_cards(&text);
                assert_eq!(cards.len(), 1, "{text}");
                assert!(cards[0].cite);
                assert_eq!(cards[0].label, "the answer is 42");
                assert!(text.starts_with("Why?\n\n[") && text.ends_with(")\n\n"));
                // The agent gets the quote and the comment where the card is.
                assert_eq!(expand(&text), "Why?\n\n> the answer\n> is 42\n\nIs it?\n\n");
                // It shows as a quote chip.
                assert!(
                    composer
                        .input
                        .read(cx)
                        .projection
                        .mentions
                        .iter()
                        .any(|(link, _)| link.kind == ChipKind::Cite)
                );
                // One undo step takes it out again.
                composer
                    .input
                    .update(cx, |input, cx| input.undo(&Undo, window, cx));
                assert_eq!(composer.input.read(cx).text(), "Why?");

                // Another draft gets it in its stored text.
                composer.add_quote_for("other", "elsewhere", "", cx);
                assert_eq!(composer.input.read(cx).text(), "Why?");
                let draft = composer.drafts.get("other").unwrap();
                assert_eq!(paste_cards(draft)[0].label, "elsewhere");
                assert_eq!(expand(draft), "> elsewhere\n\n");
            })
            .unwrap();
    }

    #[gpui::test]
    fn clicking_a_cite_edits_its_comment_or_removes_it(cx: &mut gpui::TestAppContext) {
        use super::super::paste_card::{expand, paste_cards};
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        handle
            .update(cx, |composer, _, cx| {
                composer.add_quote("the backoff never resets", "", cx);
                let text = composer.input.read(cx).text().to_string();
                let card = paste_cards(&text).remove(0);
                composer.open_paste_preview(text[card.range.clone()].to_string(), cx);
                assert!(composer.paste_preview.is_none(), "a cite isn't a paste");
                let editor = composer.cite_editor.as_ref().expect("the cite editor");
                assert_eq!(editor.shown.as_ref(), "the backoff never resets");
                assert_eq!(editor.comment.read(cx).text(), "");
                let comment = editor.comment.clone();
                comment.update(cx, |input, cx| input.set_text("Where?", cx));
                composer.save_cite(cx);
                assert!(composer.cite_editor.is_none());
                let text = composer.input.read(cx).text().to_string();
                assert_eq!(expand(&text), "> the backoff never resets\n\nWhere?\n\n");
                let card = paste_cards(&text).remove(0);
                assert_eq!(card.label, "the backoff never resets");

                // Opening it again shows the comment; Remove takes the card out.
                composer.open_paste_preview(text[card.range].to_string(), cx);
                let editor = composer.cite_editor.as_ref().unwrap();
                assert_eq!(editor.comment.read(cx).text(), "Where?");
                composer.remove_cite(cx);
                assert!(paste_cards(composer.input.read(cx).text()).is_empty());
            })
            .unwrap();
    }
}
