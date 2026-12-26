//! A notification level per session (IM15, docs/design/inbox.md): the session
//! menu's Notifications row opens a page with All activity, Needs you only
//! and Muted, for one session or for every selected one (T7). The level is a
//! synced `notify:<chatId>` row, so every device rings the same way; the
//! engine's banners and the app's sounds both follow it
//! (`halterio_proto::notify_level`). Nothing is added to the sidebar rows:
//! the level shows in this menu and the session's hover card.

use super::*;
use halterio_proto::notify_level::{NotifyLevel, effective_level_with_source, own_level};

/// The page's name for a level.
pub(super) fn level_label(level: NotifyLevel) -> &'static str {
    match level {
        NotifyLevel::All => "All activity",
        NotifyLevel::NeedsYou => "Needs you only",
        NotifyLevel::Muted => "Muted",
    }
}

/// What a level rings for, under its name on the page.
fn level_detail(level: NotifyLevel) -> &'static str {
    match level {
        NotifyLevel::All => "Finished runs, questions and failures",
        NotifyLevel::NeedsYou => "Questions and failures",
        NotifyLevel::Muted => "No banners or sounds",
    }
}

/// The menu row's right-hand value.
fn level_short(level: NotifyLevel) -> &'static str {
    match level {
        NotifyLevel::All => "All",
        NotifyLevel::NeedsYou => "Needs you",
        NotifyLevel::Muted => "Muted",
    }
}

/// The level every one of `levels` shares, if they agree.
pub(super) fn shared_level(levels: impl IntoIterator<Item = NotifyLevel>) -> Option<NotifyLevel> {
    let mut levels = levels.into_iter();
    let first = levels.next()?;
    levels.all(|level| level == first).then_some(first)
}

/// The hover card's line for a session that doesn't ring for everything:
/// its level, and whether a parent session sets it.
pub(super) fn hover_line(level: NotifyLevel, from_parent: bool) -> Option<&'static str> {
    match (level, from_parent) {
        (NotifyLevel::All, _) => None,
        (NotifyLevel::NeedsYou, false) => Some("Notifies only when it needs you"),
        (NotifyLevel::Muted, false) => Some("Notifications muted"),
        (NotifyLevel::NeedsYou, true) => Some("Notifies only when it needs you, like its parent"),
        (NotifyLevel::Muted, true) => Some("Notifications muted with its parent"),
    }
}

impl Shell {
    /// `chat_id`'s own level, as the synced preferences have it.
    pub(super) fn chat_notify_level(&self, chat_id: &str, cx: &App) -> NotifyLevel {
        own_level(
            &self.state.read(cx).sidebar_preferences.notify_levels,
            chat_id,
        )
    }

    /// The level `chat_id` rings at, and whether a parent session sets it.
    pub(super) fn chat_effective_notify_level(
        &self,
        chat_id: &str,
        cx: &App,
    ) -> (NotifyLevel, bool) {
        let state = self.state.read(cx);
        let (level, source) = effective_level_with_source(
            &state.chats,
            &state.sidebar_preferences.notify_levels,
            chat_id,
        );
        (level, source.is_some())
    }

    /// The session menu's Notifications row: opens the levels page. It reads
    /// the session's own level; the page says when a parent is stricter.
    pub(super) fn render_notify_level_menu_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (level, _) = self.chat_effective_notify_level(chat_id, cx);
        Self::notify_level_trigger(
            popover::menu_row(theme, false, format!("chat-menu-notify-{chat_id}"))
                .id("chat-menu-notify")
                .debug_selector(|| "chat-menu-notify".into()),
            Some(level),
            theme,
            cx,
        )
    }

    /// The same row in the menu for several selected sessions.
    pub(super) fn render_bulk_notify_level_row(
        &self,
        ids: &[String],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shared = shared_level(ids.iter().map(|id| self.chat_notify_level(id, cx)));
        Self::notify_level_trigger(
            popover::menu_row(theme, false, "chat-menu-bulk-notify")
                .id("chat-menu-bulk-notify")
                .debug_selector(|| "chat-menu-bulk-notify".into()),
            shared,
            theme,
            cx,
        )
    }

    fn notify_level_trigger(
        row: gpui::Stateful<gpui::Div>,
        level: Option<NotifyLevel>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        row.on_click(cx.listener(|this, _, _, cx| {
            if let Some(menu) = this.chat_menu.open_mut() {
                menu.page = ChatMenuPage::Notifications;
                cx.notify();
            }
        }))
        .child(
            icon(icons::BELL)
                .size(px(16.0))
                .text_color(theme.text_muted),
        )
        .child(div().flex_1().child(SharedString::from("Notifications")))
        .children(level.map(|level| {
            div()
                .flex_none()
                .text_color(theme.text_faint)
                .child(SharedString::from(level_short(level)))
        }))
        .child(
            icon(icons::ALT_ARROW_RIGHT)
                .size(px(12.0))
                .text_color(theme.text_faint),
        )
        .into_any_element()
    }

    /// The Notifications page: a back row, the three levels with what each
    /// rings for, a check on the current one, and a note when a parent
    /// session is stricter. With `bulk` the choice goes to every selected
    /// session.
    pub(super) fn render_notify_level_page(
        &self,
        menu: gpui::Div,
        chat_id: &str,
        bulk: &[String],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let ids: Vec<String> = if bulk.is_empty() {
            vec![chat_id.to_owned()]
        } else {
            bulk.to_vec()
        };
        let current = shared_level(ids.iter().map(|id| self.chat_notify_level(id, cx)));
        let back = popover::menu_row(theme, false, "chat-menu-notify-back")
            .id("chat-menu-notify-back")
            .text_color(theme.text_muted)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(menu) = this.chat_menu.open_mut() {
                    menu.page = ChatMenuPage::Root;
                    cx.notify();
                }
            }))
            .child(
                icon(icons::ALT_ARROW_LEFT)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            )
            .child(SharedString::from("Notifications"));
        let mut menu = menu.child(back).child(popover::menu_separator());
        for level in NotifyLevel::ALL {
            let ids = ids.clone();
            let chosen = current == Some(level);
            menu =
                menu.child(
                    popover::menu_row(theme, false, format!("chat-menu-notify-{}", level.as_str()))
                        .id(SharedString::from(format!(
                            "chat-menu-notify-{}",
                            level.as_str()
                        )))
                        .debug_selector(move || format!("chat-menu-notify-{}", level.as_str()))
                        .items_start()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_notify_level(ids.clone(), level, cx);
                        }))
                        .child(
                            div()
                                .w(px(16.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .children(chosen.then(|| {
                                    icon(icons::CHECK).size(px(14.0)).text_color(theme.text)
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(SharedString::from(level_label(level)))
                                .child(
                                    div()
                                        .text_size(crate::typography::ui_rems(11.0))
                                        .text_color(theme.text_faint)
                                        .child(SharedString::from(level_detail(level))),
                                ),
                        ),
                );
        }
        // One session under a stricter parent: say why its choice is capped.
        let capped = (bulk.is_empty())
            .then(|| self.chat_effective_notify_level(chat_id, cx))
            .filter(|(_, from_parent)| *from_parent)
            .map(|(level, _)| level);
        menu.children(capped.map(|level| {
            div()
                .px(px(8.0))
                .pt(px(4.0))
                .pb(px(2.0))
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(theme.text_faint)
                .child(SharedString::from(match level {
                    NotifyLevel::Muted => "Its parent session is muted, so this one is too.",
                    _ => {
                        "Its parent session notifies only when it needs you, so this one does too."
                    }
                }))
        }))
    }

    /// Write `level` for `ids` in one change, then close the menu and end a
    /// selection the page was acting on.
    pub(super) fn set_notify_level(
        &mut self,
        ids: Vec<String>,
        level: NotifyLevel,
        cx: &mut Context<Self>,
    ) {
        let bulk = self
            .chat_menu
            .as_open()
            .is_some_and(|menu| !menu.bulk.is_empty());
        self.close_chat_menu(cx);
        if bulk {
            self.clear_sidebar_selection(cx);
        }
        if ids.is_empty() {
            return;
        }
        // Optimistic: the menu and the hover card read the new level at once;
        // the engine's next preferences frame confirms it.
        self.state.update(cx, |state, _| {
            let levels = &mut state.sidebar_preferences.notify_levels;
            levels.retain(|row| !ids.contains(&row.session_id));
            if level != NotifyLevel::All {
                levels.extend(ids.iter().map(|id| {
                    halterio_proto::notify_level::SessionNotifyLevel {
                        session_id: id.clone(),
                        level,
                    }
                }));
                levels.sort_by(|a, b| a.session_id.cmp(&b.session_id));
            }
        });
        self.mutate(
            serde_json::json!({
                "op": "setChatNotifyLevel",
                "chatIds": ids,
                "level": level.as_str(),
            }),
            cx,
        );
        cx.notify();
    }

    /// Fixture hook: open `chat_id`'s menu on its Notifications page, or the
    /// page for several selected sessions with `bulk`.
    pub fn fixture_open_notify_level(
        &mut self,
        chat_id: String,
        bulk: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.fixture_select_sessions(bulk.clone(), false, cx);
        self.chat_menu.open(ChatMenuState {
            chat_id,
            tab: None,
            position: gpui::point(px(120.0), px(260.0)),
            page: ChatMenuPage::Notifications,
            bulk,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::panel_interaction_tests::{change, setup};
    use super::super::sidebar_selection_tests::{
        accept_mutates, click, command, fake_engine, picked, press, right_click, runtime, seed,
    };
    use super::*;

    #[test]
    fn levels_have_names_and_a_shared_value_only_when_all_agree() {
        assert_eq!(
            NotifyLevel::ALL.map(level_label),
            ["All activity", "Needs you only", "Muted"]
        );
        assert_eq!(shared_level([]), None);
        assert_eq!(
            shared_level([NotifyLevel::Muted, NotifyLevel::Muted]),
            Some(NotifyLevel::Muted)
        );
        assert_eq!(shared_level([NotifyLevel::Muted, NotifyLevel::All]), None);
        assert_eq!(hover_line(NotifyLevel::All, true), None);
        assert_eq!(
            hover_line(NotifyLevel::Muted, true),
            Some("Notifications muted with its parent")
        );
    }

    #[gpui::test]
    fn one_session_gets_its_level_from_its_menu(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = setup(cx);
        seed(&shell, cx, Some(engine));
        right_click(&shell, cx, "b");
        press(&shell, cx, "chat-menu-notify");
        assert!(cx.debug_bounds("chat-menu-notify-needsYou").is_some());
        press(&shell, cx, "chat-menu-notify-needsYou");
        let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
        assert_eq!(ops.len(), 1);
        assert_eq!(
            ops[0],
            serde_json::json!({"op": "setChatNotifyLevel", "chatIds": ["b"], "level": "needsYou"})
        );
        change(&shell, cx, |shell, _, cx| {
            assert_eq!(shell.chat_notify_level("b", cx), NotifyLevel::NeedsYou);
            assert_eq!(shell.chat_notify_level("a", cx), NotifyLevel::All);
        });
    }

    #[gpui::test]
    fn several_selected_sessions_change_in_one_write(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let (engine, mut requests, replies) = fake_engine();
        let (_dir, shell, cx) = setup(cx);
        seed(&shell, cx, Some(engine));
        click(&shell, cx, "b", command());
        click(&shell, cx, "c", command());
        right_click(&shell, cx, "b");
        press(&shell, cx, "chat-menu-bulk-notify");
        assert_eq!(picked(&shell, cx), ["b", "c"], "the page is still choosing");
        press(&shell, cx, "chat-menu-notify-muted");
        let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
        assert_eq!(ops.len(), 1, "one write for the lot");
        assert_eq!(ops[0]["op"], "setChatNotifyLevel");
        assert_eq!(ops[0]["chatIds"], serde_json::json!(["b", "c"]));
        assert_eq!(ops[0]["level"], "muted");
        assert!(
            picked(&shell, cx).is_empty(),
            "the action ends the selection"
        );
        change(&shell, cx, |shell, _, cx| {
            assert_eq!(
                shared_level(["b", "c"].map(|id| shell.chat_notify_level(id, cx))),
                Some(NotifyLevel::Muted)
            );
        });
    }
}
