//! What to do with selected transcript text: right-click it for a menu.
//!
//! - Copy: formatted (HTML plus plain text where the platform takes both),
//!   the same as ⌘C ([`crate::markdown::clipboard`]).
//! - Copy as Markdown, Copy as plain text.
//! - "Add to message": a small box for an optional comment, then a quote chip
//!   in this session's composer.
//! - "Ask in a side chat" and "New session": each opens with the quote chip
//!   in its composer, not sent.
//! - "Hand to a bug…" (H16): a page of the bugs this view knows; picking one
//!   opens it with the quote chip in its composer, not sent. Only while there
//!   is a bug other than this session.
//!
//! The shell routes the quote ([`TranscriptEvent::QuoteSelection`]); the
//! composer makes the chip (`crate::composer::Composer::add_quote`).

use super::*;

/// Where a quoted selection goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteTarget {
    /// This session's composer.
    Message,
    /// A new side chat of this session.
    SideChat,
    /// The new-session canvas.
    NewSession,
}

/// One entry of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionAction {
    Copy,
    CopyMarkdown,
    CopyPlain,
    Quote(QuoteTarget),
    /// The page of bugs to hand the quote to (H16).
    HandToBug,
}

/// The menu, in order: label, icon, action. A separator sits before
/// [`FIRST_DESTINATION`].
pub(crate) const ACTIONS: [(&str, &str, SelectionAction); 7] = [
    ("Copy", crate::icons::COPY, SelectionAction::Copy),
    (
        "Copy as Markdown",
        crate::icons::FILE_MARKDOWN,
        SelectionAction::CopyMarkdown,
    ),
    (
        "Copy as plain text",
        crate::icons::DOCUMENT,
        SelectionAction::CopyPlain,
    ),
    (
        "Add to message",
        crate::icons::QUOTES,
        SelectionAction::Quote(QuoteTarget::Message),
    ),
    (
        "Ask in a side chat",
        crate::icons::SPLIT_COLUMNS,
        SelectionAction::Quote(QuoteTarget::SideChat),
    ),
    (
        "New session",
        crate::icons::PLUS,
        SelectionAction::Quote(QuoteTarget::NewSession),
    ),
    (
        "Hand to a bug\u{2026}",
        crate::icons::AUTOMATION_BUG,
        SelectionAction::HandToBug,
    ),
];
/// The bug page's back row.
pub(crate) const BUG_PAGE: &str = "Hand to a bug";
const FIRST_DESTINATION: usize = 3;

/// The open menu.
pub(crate) struct SelectionMenu {
    position: Point<Pixels>,
    /// The selection as it copies (Markdown), taken when the menu opened.
    text: String,
    active: Option<usize>,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    /// The bugs the quote can go to, taken when the menu opened: none hides
    /// "Hand to a bug…".
    bugs: Vec<crate::composer::hive_mention::BugRow>,
    /// The page of bugs is open; `active` is then a bug's index.
    on_bugs: bool,
}

/// "Add to message"'s comment box, where the menu was.
pub(crate) struct CiteComment {
    position: Point<Pixels>,
    text: String,
    input: Entity<crate::composer::ComposerInput>,
    _events: gpui::Subscription,
    focus_pending: bool,
}

/// The menu and the comment box; at most one shows.
#[derive(Default)]
pub(crate) struct SelectionPopups {
    menu: crate::popover::Popup<SelectionMenu>,
    comment: Option<CiteComment>,
}

impl Transcript {
    /// A right-click over this transcript: offer the actions if it holds
    /// the selection.
    pub(super) fn on_selection_context_menu(
        &mut self,
        event: &gpui::MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_selection_menu(event.position, cx) {
            cx.stop_propagation();
        }
    }

    fn open_selection_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let ours = crate::markdown::selection::anchor_surface() == cx.entity_id().as_u64();
        if !ours || crate::markdown::selection::is_dragging() {
            return false;
        }
        let Some(text) = crate::markdown::selection::selected_text() else {
            return false;
        };
        self.selection_popups.comment = None;
        let bugs = {
            let state = self.state.read(cx);
            crate::composer::hive_mention::bugs(state, self.chat_id.as_deref())
        };
        self.selection_popups.menu.open(SelectionMenu {
            position,
            text,
            active: None,
            focus: cx.focus_handle(),
            focus_pending: true,
            bugs,
            on_bugs: false,
        });
        cx.notify();
        true
    }

    fn close_selection_menu(&mut self, cx: &mut Context<Self>) {
        if self.selection_popups.menu.begin_close() {
            crate::popover::reap_popup(cx, |this: &mut Self| &mut this.selection_popups.menu);
            cx.notify();
        }
    }

    fn selection_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        use crate::popover::MenuKey;
        let Some(menu) = self.selection_popups.menu.open_mut() else {
            return;
        };
        let key = crate::popover::classify_key(
            &event.keystroke.key,
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        match key {
            MenuKey::Escape => self.close_selection_menu(cx),
            MenuKey::Up | MenuKey::Down => {
                let step = if matches!(key, MenuKey::Up) { -1 } else { 1 };
                if menu.on_bugs {
                    menu.active = crate::popover::menu_step(menu.active, menu.bugs.len(), step);
                } else {
                    // Over the rows shown: "Hand to a bug…" may be left out.
                    let shown = shown_actions(!menu.bugs.is_empty());
                    let at = menu
                        .active
                        .and_then(|index| shown.iter().position(|&shown| shown == index));
                    menu.active = crate::popover::menu_step(at, shown.len(), step)
                        .map(|at| shown[at]);
                }
            }
            MenuKey::Enter => match (menu.active, menu.on_bugs) {
                (Some(ix), true) => self.hand_selection_to_bug(ix, cx),
                (Some(index), false) => self.run_selection_action(index, cx),
                (None, _) => {}
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Run action `index` of [`ACTIONS`] on the selection the menu opened on.
    pub(crate) fn run_selection_action(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.selection_popups.menu.as_open() else {
            return;
        };
        let (text, position) = (menu.text.clone(), menu.position);
        let Some(&(_, _, action)) = ACTIONS.get(index) else {
            return;
        };
        if action == SelectionAction::HandToBug {
            // The menu stays, on its page of bugs.
            if let Some(menu) = self.selection_popups.menu.open_mut()
                && !menu.bugs.is_empty()
            {
                menu.on_bugs = true;
                menu.active = None;
                cx.notify();
            }
            return;
        }
        self.close_selection_menu(cx);
        match action {
            SelectionAction::HandToBug => {}
            SelectionAction::Copy => crate::markdown::clipboard::copy_formatted(&text, cx),
            SelectionAction::CopyMarkdown => crate::markdown::clipboard::copy_markdown(&text, cx),
            SelectionAction::CopyPlain => crate::markdown::clipboard::copy_plain(&text, cx),
            SelectionAction::Quote(QuoteTarget::Message) => {
                self.open_cite_comment(position, text, cx)
            }
            SelectionAction::Quote(target) => cx.emit(TranscriptEvent::QuoteSelection {
                chat_id: self.chat_id.clone(),
                text,
                comment: String::new(),
                target,
            }),
        }
        cx.notify();
    }

    /// The bug page's row `ix`: the quote goes to that bug's composer.
    fn hand_selection_to_bug(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.selection_popups.menu.as_open() else {
            return;
        };
        let Some(bug) = menu.bugs.get(ix).map(|bug| bug.chat_id.clone()) else {
            return;
        };
        let text = menu.text.clone();
        self.close_selection_menu(cx);
        cx.emit(TranscriptEvent::QuoteToBug {
            chat_id: self.chat_id.clone(),
            text,
            bug_id: bug,
        });
        cx.notify();
    }

    fn open_cite_comment(&mut self, position: Point<Pixels>, text: String, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            crate::composer::ComposerInput::new(crate::composer::CITE_COMMENT_PLACEHOLDER, cx)
        });
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, crate::composer::ComposerInputEvent::Submitted) {
                this.save_cite_comment(cx);
            }
        });
        self.selection_popups.comment = Some(CiteComment {
            position,
            text,
            input,
            _events: events,
            focus_pending: true,
        });
        cx.notify();
    }

    fn cancel_cite_comment(&mut self, cx: &mut Context<Self>) {
        if self.selection_popups.comment.take().is_some() {
            cx.notify();
        }
    }

    /// Save: the quote and the comment go to this session's composer.
    fn save_cite_comment(&mut self, cx: &mut Context<Self>) {
        let Some(comment) = self.selection_popups.comment.take() else {
            return;
        };
        let note = comment.input.read(cx).text().trim().to_string();
        cx.emit(TranscriptEvent::QuoteSelection {
            chat_id: self.chat_id.clone(),
            text: comment.text,
            comment: note,
            target: QuoteTarget::Message,
        });
        cx.notify();
    }

    /// The menu or the comment box, while one is up.
    pub(super) fn render_selection_popups(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.selection_popups.comment.is_some() {
            return self.render_cite_comment(window, cx);
        }
        self.render_selection_menu(window, cx)
    }

    fn render_selection_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.selection_popups.menu.get()?;
        if menu.focus_pending {
            window.focus(&menu.focus, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let mut card = crate::popover::popover_card(&theme)
            .id("transcript-selection-menu-card")
            .track_focus(&menu.focus)
            .role(gpui::Role::Menu)
            .aria_label("Selected text")
            .w(px(210.0))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event, _, cx| this.selection_menu_key(event, cx)))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_selection_menu(cx)))
            // A press on a row must not start a new selection under it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let (on_bugs, shown) = (menu.on_bugs, shown_actions(!menu.bugs.is_empty()));
        if on_bugs {
            card = self.render_bug_page(card, menu, &theme, cx);
        }
        for (index, (label, icon, _)) in ACTIONS.iter().copied().enumerate() {
            if on_bugs || !shown.contains(&index) {
                continue;
            }
            if index == FIRST_DESTINATION {
                card = card.child(crate::popover::menu_separator());
            }
            let id = SharedString::from(format!("transcript-selection-{index}"));
            card = card.child(
                crate::popover::menu_row(&theme, menu.active == Some(index), id.clone())
                    .id(id)
                    .role(gpui::Role::MenuItem)
                    .aria_label(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.run_selection_action(index, cx)),
                    )
                    .child(
                        crate::icons::icon(icon)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(label),
            );
        }
        let element = crate::popover::menu_at(
            "transcript-selection-menu",
            menu.position,
            card.into_any_element(),
            self.selection_popups.menu.closing_since(),
        );
        if let Some(menu) = self.selection_popups.menu.open_mut() {
            menu.focus_pending = false;
        }
        Some(element)
    }

    /// "Hand to a bug…"'s page: a back row, then each bug with its face.
    fn render_bug_page(
        &self,
        mut card: gpui::Stateful<gpui::Div>,
        menu: &SelectionMenu,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        card = card
            .child(
                crate::popover::menu_row(theme, false, "transcript-selection-bugs-back")
                    .id("transcript-selection-bugs-back")
                    .role(gpui::Role::MenuItem)
                    .text_color(theme.text_muted)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(menu) = this.selection_popups.menu.open_mut() {
                            menu.on_bugs = false;
                            menu.active = None;
                            cx.notify();
                        }
                    }))
                    .child(
                        crate::icons::icon(crate::icons::ALT_ARROW_LEFT)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                    .child(BUG_PAGE),
            )
            .child(crate::popover::menu_separator());
        for (ix, bug) in menu.bugs.iter().enumerate() {
            let id = SharedString::from(format!("transcript-selection-bug-{ix}"));
            card = card.child(
                crate::popover::menu_row(theme, menu.active == Some(ix), id.clone())
                    .id(id)
                    .debug_selector(move || format!("transcript-selection-bug-{ix}"))
                    .role(gpui::Role::MenuItem)
                    .aria_label(SharedString::from(bug.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.hand_selection_to_bug(ix, cx)))
                    .child(crate::shell::hive_face(bug.species, 18.0, 1.8, None))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(SharedString::from(bug.name.clone())),
                    ),
            );
        }
        card
    }

    fn render_cite_comment(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let comment = self.selection_popups.comment.as_mut()?;
        if std::mem::take(&mut comment.focus_pending) {
            let focus = gpui::Focusable::focus_handle(comment.input.read(cx), cx);
            window.focus(&focus, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let card = crate::popover::popover_card(&theme)
            .id("transcript-cite-comment")
            .w(px(340.0))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_cite_comment(cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.cancel_cite_comment(cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .min_h(px(44.0))
                    .max_h(px(140.0))
                    .px(px(4.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .child(comment.input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        crate::popover::btn_ghost(&theme, "Cancel", "transcript-cite-cancel")
                            .id("transcript-cite-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_cite_comment(cx))),
                    )
                    .child(
                        crate::popover::btn_primary(&theme, "Save")
                            .id("transcript-cite-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_cite_comment(cx))),
                    ),
            );
        Some(crate::popover::menu_at(
            "transcript-cite-comment",
            comment.position,
            card.into_any_element(),
            None,
        ))
    }
}

/// The indices of [`ACTIONS`] the menu shows: all but "Hand to a bug…" when
/// no bug can take the quote.
fn shown_actions(has_bugs: bool) -> Vec<usize> {
    (0..ACTIONS.len())
        .filter(|&index| has_bugs || ACTIONS[index].2 != SelectionAction::HandToBug)
        .collect()
}

/// The menu's "Add to message", for the fixture.
#[cfg(feature = "composer-polish-fixture")]
pub const FIXTURE_COMMENT: usize = FIRST_DESTINATION;
/// The menu's "Hand to a bug…", for the fixture.
#[cfg(feature = "composer-polish-fixture")]
pub const FIXTURE_HAND_TO_BUG: usize = ACTIONS.len() - 1;

#[cfg(feature = "composer-polish-fixture")]
impl Transcript {
    /// Show `entries` as the selected session's conversation.
    pub fn fixture_conversation(
        &mut self,
        entries: Vec<halterio_doc::SessionMessageEntry>,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, _| {
            state.selected_chat = Some("fixture".into());
            state.transcript_replayed = true;
            state.transcript = entries;
            state.transcript_revision = state.transcript_revision.wrapping_add(1);
        });
        self.sync(cx);
        cx.notify();
    }

    /// Select `needle` in the painted conversation as a drag would, and
    /// right-click its end. With `action`, choose that entry of the menu too
    /// (`FIXTURE_COMMENT` is "Add to message"). `false` while it isn't
    /// painted yet.
    pub fn fixture_select(
        &mut self,
        needle: &str,
        action: Option<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        let surface = cx.entity_id().as_u64();
        let Some((key, text, layout)) =
            crate::markdown::render::fixture_painted_text(surface, needle)
        else {
            return false;
        };
        let Some(start) = text.find(needle) else {
            return false;
        };
        let range = start..start + needle.len();
        crate::markdown::selection::begin_with_span_in(surface, &key, &text, range.clone());
        crate::markdown::selection::end_active_drag();
        let Some(end) = layout.position_for_index(range.end) else {
            return false;
        };
        let position = end + point(px(0.0), layout.line_height() / 2.0);
        if !self.open_selection_menu(position, cx) {
            return false;
        }
        if let Some(action) = action {
            self.run_selection_action(action, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copies_come_first_then_the_four_destinations() {
        let labels: Vec<_> = ACTIONS.iter().map(|(label, _, _)| *label).collect();
        assert_eq!(
            labels,
            [
                "Copy",
                "Copy as Markdown",
                "Copy as plain text",
                "Add to message",
                "Ask in a side chat",
                "New session",
                "Hand to a bug\u{2026}"
            ]
        );
        assert_eq!(
            ACTIONS[FIRST_DESTINATION].2,
            SelectionAction::Quote(QuoteTarget::Message)
        );
    }

    #[test]
    fn hand_to_a_bug_shows_only_with_a_bug_to_take_it() {
        assert_eq!(shown_actions(true), (0..7).collect::<Vec<_>>());
        assert_eq!(shown_actions(false), (0..6).collect::<Vec<_>>());
    }
}
