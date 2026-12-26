//! Moving a session into a bug's crew and out again (docs/design/hive.md §7,
//! H4). Three ways in: "Move to the Hive" in a session's menu (a page with the
//! bugs to pick from), dropping a session row on a bug, and asking the bug.
//! One way out from here: "Release from crew" in a crew row's menu (the
//! sidebar's and the Overview's, `crew_menu.rs`) and in a crew session's own
//! menu. The engine decides (`Mutate adoptIntoCrew |
//! releaseFromCrew`) and says why it won't, so nothing here guesses.
//!
//! A crew is the sessions that name the bug as their parent: once the row
//! changes, the session leaves the Sessions list for the bug's crew, and a
//! released one comes back to it, by the same rules every list already
//! follows.

use super::*;

/// A bug the open session's menu offers: its id, name and face.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CrewChoice {
    pub chat_id: String,
    pub name: SharedString,
    pub species: Species,
}

impl Shell {
    /// The bugs `chat_id` could move to: every bug this view knows the
    /// session of, the oldest first, but `chat_id` itself. Empty when the
    /// session can't join any crew: a side chat, a bug, a settled session.
    pub(super) fn crew_choices(&self, chat_id: &str, cx: &App) -> Vec<CrewChoice> {
        let state = self.state.read(cx);
        let bugs = &state.sidebar_preferences.hive;
        let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
            return Vec::new();
        };
        if !chat.is_top_level()
            || chat.archived
            || halterio_proto::hive::bug(bugs, chat_id).is_some()
            // H13: a bug's other conversation is the bug's already.
            || threads::is_thread(state, chat_id)
        {
            return Vec::new();
        }
        bugs.iter()
            .filter(|bug| bug.session_id != chat_id)
            .filter_map(|bug| {
                let chat = state
                    .chats
                    .iter()
                    .find(|chat| chat.id == bug.session_id && chat.is_top_level())?;
                Some(CrewChoice {
                    chat_id: chat.id.clone(),
                    name: bug_name(chat).into(),
                    species: bug.species,
                })
            })
            .collect()
    }

    /// The bug whose crew `chat_id` is in, if it is in one.
    pub(super) fn crew_lead_of(&self, chat_id: &str, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let parent = state
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)?
            .parent_chat_id
            .clone()?;
        halterio_proto::hive::bug(&state.sidebar_preferences.hive, &parent)
            .map(|_| parent.clone())
            // H13: a crew session one of its conversations started.
            .or_else(|| threads::thread_bug(state, &parent))
    }

    pub(super) fn adopt_into_crew(
        &mut self,
        chat_id: String,
        bug_id: String,
        cx: &mut Context<Self>,
    ) {
        self.close_chat_menu(cx);
        self.crew_request(
            serde_json::json!({ "op": "adoptIntoCrew", "chatId": chat_id, "bugChatId": bug_id }),
            cx,
        );
        cx.notify();
    }

    fn crew_request(&mut self, op: serde_json::Value, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.hive.crew_requests.push(op.clone());
        self.mutate(op, cx);
    }

    pub(super) fn release_from_crew(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.close_chat_menu(cx);
        self.crew_request(
            serde_json::json!({ "op": "releaseFromCrew", "chatId": chat_id }),
            cx,
        );
        cx.notify();
    }

    /// The session menu's "Move to the Hive" row: opens the page of bugs.
    /// `None` when the session can't join a crew, or there is no bug.
    pub(in crate::shell) fn render_hive_move_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.crew_choices(chat_id, cx).is_empty() {
            return None;
        }
        Some(
            popover::menu_row(theme, false, format!("chat-menu-hive-{chat_id}"))
                .id("chat-menu-hive")
                .debug_selector(|| "chat-menu-hive".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(menu) = this.chat_menu.open_mut() {
                        menu.page = ChatMenuPage::Hive;
                        cx.notify();
                    }
                }))
                .child(
                    icon(icons::AUTOMATION_BUG)
                        .size(px(16.0))
                        .text_color(theme.text_muted),
                )
                .child(div().flex_1().child(SharedString::from("Move to the Hive")))
                .child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                )
                .into_any_element(),
        )
    }

    /// "Release from crew" in a crew session's menu. `None` for any other
    /// session.
    pub(in crate::shell) fn render_release_crew_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.crew_lead_of(chat_id, cx)?;
        let id = chat_id.to_owned();
        Some(
            popover::menu_row(theme, false, format!("chat-menu-release-{chat_id}"))
                .id("chat-menu-release")
                .debug_selector(|| "chat-menu-release".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.release_from_crew(id.clone(), cx);
                }))
                .child(
                    icon(icons::LOGOUT_2)
                        .size(px(16.0))
                        .text_color(theme.text_muted),
                )
                .child(SharedString::from("Release from crew"))
                .into_any_element(),
        )
    }

    /// The "Move to the Hive" page: a back row, then each bug with its face.
    /// Picking one moves the session into its crew.
    pub(in crate::shell) fn render_hive_move_page(
        &self,
        menu: gpui::Div,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let back = popover::menu_row(theme, false, "chat-menu-hive-back")
            .id("chat-menu-hive-back")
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
            .child(SharedString::from("Move to the Hive"));
        let mut menu = menu.child(back).child(popover::menu_separator());
        for (ix, choice) in self.crew_choices(chat_id, cx).into_iter().enumerate() {
            let (chat, bug) = (chat_id.to_owned(), choice.chat_id.clone());
            menu = menu.child(
                popover::menu_row(
                    theme,
                    false,
                    format!("chat-menu-hive-bug-{}", choice.chat_id),
                )
                .id(("chat-menu-hive-bug", ix))
                .debug_selector(move || format!("chat-menu-hive-bug-{ix}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.adopt_into_crew(chat.clone(), bug.clone(), cx);
                }))
                .child(face::face_plate(choice.species, 22.0, 2.2, None))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(choice.name),
                ),
            );
        }
        menu
    }

    /// A bug's row takes a session row dropped on it: the session joins its
    /// crew. The row lights up while one is over it.
    pub(super) fn crew_drop_target(
        &self,
        row: gpui::Stateful<gpui::Div>,
        bug_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let over = theme.accent.opacity(0.14);
        let bug = bug_id.to_owned();
        row.drag_over::<SidebarSessionDrag>(move |style, _, _, _| style.bg(over))
            .on_drop::<SidebarSessionDrag>(cx.listener(
                move |this, payload: &SidebarSessionDrag, _, cx| {
                    // The row goes to the crew, not back to where it was.
                    this.sidebar_session_transfer = None;
                    this.cancel_pinned_session_drag(cx);
                    if payload.chat_id != bug {
                        this.adopt_into_crew(payload.chat_id.clone(), bug.clone(), cx);
                    }
                    cx.notify();
                },
            ))
    }
}

impl Shell {
    /// Fixture hook: a session's menu open on its "Move to the Hive" page.
    pub fn fixture_open_hive_move(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.chat_menu.open(ChatMenuState {
            chat_id,
            tab: None,
            position: gpui::point(px(120.0), px(300.0)),
            page: ChatMenuPage::Hive,
            bulk: Vec::new(),
        });
        cx.notify();
    }
}
