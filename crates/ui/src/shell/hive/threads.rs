//! A bug's other conversations (H13, docs/design/hive.md §9): top-level
//! sessions with a `hive-thread:` row naming the bug
//! (`SidebarPreferencesState::hive_threads`). Each leads from the bug's home
//! on its host, so here they are the bug's: they sit under its row above its
//! crew, leave the Sessions list, count in its rollup, and their crew is its
//! crew. Its Overview lists them under "Conversations", and a "Needs you"
//! line one of them listed opens it.
//!
//! "New conversation" in the bug's menu makes one: `createChat` in the bug's
//! place, then `setHiveThread`. Offered only when the bug's host and this
//! app's engine say `hive-threads-v1`.

use super::*;
use halterio_proto::capabilities;

/// A bug lists this many of its conversations; the rest are in its "more".
pub(super) const THREADS_SHOWN: usize = 3;
/// "New conversation"'s [`in_flight_key`] while its session is being made.
pub(super) const CONVERSATION: &str = "conversation";
/// What a conversation without a title is called.
const UNTITLED: &str = halterio_proto::hive::NEW_CONVERSATION;

/// One of a bug's other conversations, as its row lists it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct ThreadRow {
    pub chat_id: String,
    pub title: SharedString,
    pub status: ChatIndicator,
    pub time_ago: SharedString,
}

/// A conversation's title, or "New conversation".
fn thread_title(chat: &halterio_proto::Chat) -> String {
    chat.title
        .as_deref()
        .map(crate::transcript::single_line)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| UNTITLED.to_owned())
}

/// Whether this view knows `bug_id`'s own session: a deleted bug's
/// conversations are plain sessions (its host leads none of them).
fn bug_known(state: &AppState, bug_id: &str) -> bool {
    state.chats.iter().any(|chat| chat.id == bug_id)
}

/// `bug_id`'s live conversations this view knows the session of, the
/// oldest first: top level and not settled, the bug's own session known.
pub(super) fn bug_threads<'a>(state: &'a AppState, bug_id: &str) -> Vec<&'a halterio_proto::Chat> {
    if !bug_known(state, bug_id) {
        return Vec::new();
    }
    state
        .sidebar_preferences
        .hive_threads
        .iter()
        .filter(|thread| thread.bug_id == bug_id)
        .filter_map(|thread| {
            state
                .chats
                .iter()
                .find(|chat| chat.id == thread.session_id && chat.is_top_level() && !chat.archived)
        })
        .collect()
}

/// The bug in the Hive whose live conversation `chat_id` is.
pub(super) fn thread_bug(state: &AppState, chat_id: &str) -> Option<String> {
    let bug = halterio_proto::hive::bug_of(
        &state.sidebar_preferences.hive_threads,
        &state.sidebar_preferences.hive,
        chat_id,
    )?;
    bug_threads(state, bug)
        .iter()
        .any(|chat| chat.id == chat_id)
        .then(|| bug.to_owned())
}

/// Whether `chat_id` is one of a bug's other conversations, settled or not:
/// it can't join a crew, become a bug, or be offered as either.
pub(super) fn is_thread(state: &AppState, chat_id: &str) -> bool {
    halterio_proto::hive::bug_of(
        &state.sidebar_preferences.hive_threads,
        &state.sidebar_preferences.hive,
        chat_id,
    )
    .is_some_and(|bug| bug_known(state, bug))
}

/// The live conversations of the bugs in `bugs`: what the Sessions list,
/// its jump order and the Working shelf leave out with them.
pub(super) fn thread_ids(state: &AppState, bugs: &HashSet<String>) -> Vec<String> {
    bugs.iter()
        .flat_map(|bug| bug_threads(state, bug))
        .map(|chat| chat.id.clone())
        .collect()
}

/// The crew of `bug_id` and of its conversations, the ones that need the
/// person first, then the most recent, as one crew.
pub(super) fn crew_union(state: &AppState, bug_id: &str, now: DateTime<Utc>) -> Vec<ChildChatRow> {
    let threads = bug_threads(state, bug_id);
    let mut crew = child_chat_rows(state, bug_id, now);
    if threads.is_empty() {
        return crew;
    }
    for thread in threads {
        crew.extend(child_chat_rows(state, &thread.id, now));
    }
    crew.sort_by_key(|row| {
        let urgency = match row.status {
            ChatIndicator::AwaitingInput => 0,
            ChatIndicator::Errored => 1,
            _ => 2,
        };
        (urgency, std::cmp::Reverse(row.activity))
    });
    crew
}

/// The rollup a bug's row shows: its crew and its conversations' crew, and
/// each conversation itself.
pub(super) fn rollup(state: &AppState, bug_id: &str, now: DateTime<Utc>) -> SideChatRollup {
    let mut rollup = side_chat_rollup(state, bug_id, now);
    for thread in bug_threads(state, bug_id) {
        let crew = side_chat_rollup(state, &thread.id, now);
        rollup.live += crew.live + 1;
        rollup.needs_you += crew.needs_you;
        rollup.running += crew.running;
        match state.display_status_for(thread, now) {
            ChatIndicator::AwaitingInput => {
                rollup.needs_you += 1;
                rollup.running += 1;
            }
            ChatIndicator::Working => rollup.running += 1,
            _ => {}
        }
    }
    rollup
}

/// `bug_id`'s conversations as its row lists them, the oldest first.
pub(super) fn thread_rows(state: &AppState, bug_id: &str, now: DateTime<Utc>) -> Vec<ThreadRow> {
    bug_threads(state, bug_id)
        .into_iter()
        .map(|chat| ThreadRow {
            chat_id: chat.id.clone(),
            title: thread_title(chat).into(),
            status: state.display_status_for(chat, now),
            time_ago: format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now).into(),
        })
        .collect()
}

/// The conversation a crew session of a bug belongs to, when one of the
/// bug's other conversations started it: its title.
pub(super) fn crew_conversation(state: &AppState, crew_id: &str) -> Option<String> {
    let parent = state
        .chats
        .iter()
        .find(|chat| chat.id == crew_id)?
        .parent_chat_id
        .as_deref()?;
    thread_bug(state, parent)?;
    state
        .chats
        .iter()
        .find(|chat| chat.id == parent)
        .map(thread_title)
}

/// Whether "New conversation" may be offered for `bug_id`: its host and
/// this app's engine keep conversations.
pub(super) fn can_start(state: &AppState, bug_id: &str) -> bool {
    state.chat_host_supports(bug_id, capabilities::HIVE_THREADS_V1)
        && state
            .engine()
            .is_none_or(|engine| engine.engine_info().supports(capabilities::HIVE_THREADS_V1))
}

/// Who listed each of a bug's digest lines (`needsFrom`): a conversation's
/// id, `None` for the bug's own.
pub(super) fn needs_from(state: &AppState, bug_id: &str) -> Vec<Option<String>> {
    let Some(needs) = state
        .sidebar_preferences
        .hive_needs
        .iter()
        .find(|needs| needs.session_id == bug_id)
    else {
        return Vec::new();
    };
    (0..needs.items.len())
        .map(|ix| {
            let from = halterio_proto::hive::need_from(needs, ix);
            (from != bug_id).then(|| from.to_owned())
        })
        .collect()
}

/// The quiet "· in “Morning check”" after a line or a crew row from one of
/// the bug's other conversations.
fn suffix(title: &str, theme: &Theme) -> AnyElement {
    div()
        .min_w_0()
        .truncate()
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text_faint)
        .child(SharedString::from(halterio_proto::hive::in_conversation(title)))
        .into_any_element()
}

impl Shell {
    /// One of a bug's other conversations under its row: a chat glyph, its
    /// title and what it is doing. It opens as its own session.
    pub(super) fn render_thread_row(
        &self,
        row: &ThreadRow,
        bug_name: &str,
        jump: Option<SharedString>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.chat_id.clone();
        let (open_id, menu_id, selector) = (id.clone(), id.clone(), id.clone());
        let hover = theme.glass_hover();
        let color = status_dot_color(row.status, theme);
        let selected = self.state.read(cx).selected_chat.as_deref() == Some(id.as_str());
        let word = match row.status {
            ChatIndicator::Working => Some("Running"),
            ChatIndicator::AwaitingInput => Some("Needs you"),
            ChatIndicator::Errored => Some("Failed"),
            ChatIndicator::Completed => Some("Done"),
            ChatIndicator::Idle => None,
        };
        // While the jump chips show, its chip stands where its words are.
        let trailing = match (jump, word) {
            (Some(jump), _) => div().text_color(theme.text_muted).child(jump),
            (None, Some(word)) => div().text_color(color.opacity(1.0)).child(word),
            (None, None) => div()
                .text_color(theme.text_faint)
                .child(row.time_ago.clone()),
        };
        div()
            .id(SharedString::from(format!("hive-thread-{id}")))
            .debug_selector(move || format!("hive-thread-{selector}"))
            .h(px(CREW_ROW_HEIGHT))
            .pl(px(ROW_PAD + FACE_PLATE + FACE_GAP))
            .pr(px(ROW_PAD))
            .gap(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .map(|el| {
                if selected {
                    el.bg(crate::theme::glass_selected_bg())
                } else {
                    el.hover(move |el| el.bg(hover))
                }
            })
            .tooltip(crate::settings::widgets::text_tooltip(format!(
                "A conversation with {bug_name}"
            )))
            .child(
                icon(icons::CHAT_ROUND_LINE)
                    .flex_none()
                    .size(px(10.0))
                    .text_color(theme.text_muted),
            )
            .child(sidebar_faded_label(
                format!("hive-thread-title-{id}").into(),
                true,
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(px(16.0))
                    .text_color(theme.text.opacity(if selected { 1.0 } else { 0.8 }))
                    .child(row.title.clone()),
            ))
            .when(row.status != ChatIndicator::Idle, |el| {
                el.child(div().flex_none().size(px(6.0)).rounded_full().bg(color))
            })
            .child(
                trailing
                    .flex_none()
                    .text_size(crate::typography::ui_rems(11.0)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_chat(open_id.clone(), cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_crew_menu(menu_id.clone(), event.position, cx);
                }),
            )
            .into_any_element()
    }

    /// "New conversation" in a bug's menu: a session in the bug's place with
    /// its agent, made one of its conversations, then opened with the
    /// keyboard in its composer. Nothing is sent: the person writes first.
    pub(super) fn new_conversation(&mut self, bug_id: String, cx: &mut Context<Self>) {
        let key = in_flight_key(CONVERSATION, &bug_id);
        if self.hive.in_flight.contains(&key) {
            return;
        }
        let state = self.state.read(cx);
        let Some(bug) = state.chats.iter().find(|chat| chat.id == bug_id).cloned() else {
            return;
        };
        let local = state.local_device_id.clone();
        let engine = state.engine().cloned();
        let Some(engine) = engine else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        };
        let chat_id = uuid::Uuid::new_v4().to_string();
        let mut create = serde_json::json!({ "op": "createChat", "chatId": chat_id });
        match &bug.space_id {
            Some(space_id) => create["spaceId"] = space_id.clone().into(),
            None => create["deviceId"] = bug.device_id.clone().into(),
        }
        if let Some(cwd) = &bug.cwd {
            create["cwd"] = cwd.clone().into();
        }
        if let Some(config) = bug.config.as_ref().and_then(|c| serde_json::to_value(c).ok()) {
            create["config"] = config;
        }
        let device = (!bug.device_id.is_empty()).then(|| bug.device_id.clone());
        let mut join = serde_json::json!({
            "op": "setHiveThread", "chatId": chat_id, "bugChatId": bug_id,
        });
        // The row stays in this account's registry; a host with a registry
        // of its own is told first, and may not be known here yet.
        if let Some(device) = &device {
            join["targetDeviceId"] = device.clone().into();
        }
        #[cfg(test)]
        {
            self.hive.thread_requests.push(create.clone());
            self.hive.thread_requests.push(join.clone());
        }
        // `createChat` may start a stopped Cloud computer: one at a time.
        self.hive.in_flight.insert(key.clone());
        cx.spawn(async move |this, cx| {
            let failed = match engine.client().call(methods::MUTATE, create).await {
                Err(error) => Some(crate::user_error::rpc("start the conversation", &error)),
                Ok(_) => match engine.client().call(methods::MUTATE, join).await {
                    Ok(_) => None,
                    Err(error) => {
                        // A session with no place under the bug would be
                        // left behind in the Sessions list.
                        let mut delete =
                            serde_json::json!({ "op": "deleteChat", "chatId": chat_id });
                        if let Some(device) = device.filter(|device| Some(device) != local.as_ref()) {
                            delete["targetDeviceId"] = device.into();
                        }
                        engine.client().call(methods::MUTATE, delete).await.ok();
                        Some(crate::user_error::rpc("start the conversation", &error))
                    }
                },
            };
            this.update(cx, |shell, cx| {
                shell.hive.in_flight.remove(&key);
                match failed {
                    Some(message) => {
                        shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    }
                    None => {
                        shell.open_chat(chat_id.clone(), cx);
                        shell
                            .state
                            .update(cx, |state, cx| state.select_sent_chat(chat_id, cx));
                        shell.focus_composer(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The Overview's "Conversations": the bug's other conversations, when
    /// it has one. Each opens as its own session.
    pub(super) fn render_overview_conversations(
        &self,
        bug_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = thread_rows(self.state.read(cx), bug_id, Utc::now());
        if rows.is_empty() {
            return None;
        }
        let heading = div()
            .mt(px(20.0))
            .mb(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child("Conversations")
            .child(
                div()
                    .text_color(theme.text_faint)
                    .child(SharedString::from(rows.len().to_string())),
            );
        let mut block = div()
            .id("hive-overview-conversations")
            .debug_selector(|| "hive-overview-conversations".into())
            .flex_none()
            .flex()
            .flex_col()
            .child(heading);
        for row in rows {
            let (open_id, selector) = (row.chat_id.clone(), row.chat_id.clone());
            let hover = theme.glass_hover();
            let color = status_dot_color(row.status, theme);
            let word = match row.status {
                ChatIndicator::Working => Some("Running"),
                ChatIndicator::AwaitingInput => Some("Needs you"),
                ChatIndicator::Errored => Some("Failed"),
                ChatIndicator::Completed => Some("Done"),
                ChatIndicator::Idle => None,
            };
            let trailing = match word {
                Some(word) => div().text_color(color.opacity(1.0)).child(word),
                None => div()
                    .text_color(theme.text_faint)
                    .child(row.time_ago.clone()),
            };
            block = block.child(
                div()
                    .id(SharedString::from(format!("hive-overview-thread-{}", row.chat_id)))
                    .debug_selector(move || format!("hive-overview-thread-{selector}"))
                    .flex_none()
                    .h(px(32.0))
                    .px(px(8.0))
                    .gap(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(move |el| el.bg(hover))
                    .child(
                        icon(icons::CHAT_ROUND_LINE)
                            .flex_none()
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text.opacity(0.9))
                            .child(row.title.clone()),
                    )
                    .child(
                        trailing
                            .flex_none()
                            .text_size(crate::typography::ui_rems(12.0)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_chat(open_id.clone(), cx);
                    })),
            );
        }
        Some(block.into_any_element())
    }

    /// After a crew row's title in the Overview: which conversation started
    /// it, when it isn't the bug's own session.
    pub(super) fn render_crew_conversation(
        &self,
        crew_id: &str,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        // Beside the title in a row: they share its width.
        crew_conversation(self.state.read(cx), crew_id).map(|title| {
            div()
                .flex_1()
                .min_w_0()
                .child(suffix(&title, theme))
                .into_any_element()
        })
    }

    /// A "Needs you" line one of the bug's other conversations listed: its
    /// words, which conversation, and a click opens that one, where it is
    /// answered. Its answers (H10) stay in its words: a tap would send them
    /// to the bug's own session, not the conversation that asked.
    pub(super) fn render_thread_need(
        &self,
        ix: usize,
        text: SharedString,
        thread_id: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = self
            .state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == thread_id)
            .map_or_else(|| UNTITLED.to_owned(), thread_title);
        let hover = theme.glass_hover();
        let color = status_dot_color(ChatIndicator::AwaitingInput, theme);
        div()
            .id(("hive-overview-need", ix))
            .debug_selector(move || format!("hive-overview-need-{ix}"))
            .flex_none()
            .min_h(px(32.0))
            .px(px(8.0))
            .py(px(7.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_start()
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .child(
                div()
                    .flex_none()
                    .mt(px(6.0))
                    .size(px(7.0))
                    .rounded_full()
                    .bg(color.opacity(1.0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text.opacity(0.9))
                            .line_clamp(3)
                            .child(text),
                    )
                    .child(suffix(&title, theme)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_chat(thread_id.clone(), cx);
            }))
            .into_any_element()
    }

    /// One of a bug's other conversations, empty: the bug's face, and that
    /// it keeps the bug's rules and notes. `None` for anything else.
    pub(super) fn render_thread_greeting(
        &self,
        chat: &halterio_proto::Chat,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let bug_id = thread_bug(state, &chat.id)?;
        let bug = halterio_proto::hive::bug(&state.sidebar_preferences.hive, &bug_id)?;
        let untouched = state.transcript.is_empty()
            && chat.last_message_at.is_none()
            && chat.last_message_preview.is_none()
            && state.display_status_for(chat, Utc::now()) == ChatIndicator::Idle;
        if !untouched {
            return None;
        }
        let name = state
            .chats
            .iter()
            .find(|chat| chat.id == bug_id)
            .map_or_else(|| "This bug".to_owned(), bug_name);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.0))
                .debug_selector(|| "hive-thread-greeting".into())
                .child(face::face_plate(bug.species, 112.0, 9.0, None))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(20.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(SharedString::from(format!("{name}, in a new conversation"))),
                )
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(format!(
                            "It keeps the same rules and notes as {name}."
                        ))),
                )
                .into_any_element(),
        )
    }

    /// Fixture hook: one of a bug's conversations, opened as from its row.
    pub fn fixture_open_conversation(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.open_chat(chat_id, cx);
    }
}
