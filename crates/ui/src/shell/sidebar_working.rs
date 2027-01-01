//! The Working section (docs/design/inbox.md, T5). With Show → Working section
//! on, running sessions leave the list for a shelf docked under it, and come
//! back to the top of the list when they finish or need you. Pinned sessions
//! and sessions in a custom section stay where they were put.
//!
//! The open session stays where it is drawn, as in `sidebar_attention`: a
//! prompt sent from the list doesn't pull the row out from under the person,
//! and a row opened on the shelf doesn't jump to the list.

use super::sidebar_shelf::{DockedShelf, ShelfRow};
use super::spaces::compare_sidebar_chats;
use super::*;
use halterio_proto::ChatIndicator;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct WorkingShelf {
    /// The sessions the sidebar draws on the shelf instead of in the list.
    ids: HashSet<String>,
    /// When each session came off the shelf: `lastMessageAt` moves when a
    /// turn starts, so a long run would otherwise come back far down the list.
    returned: HashMap<String, DateTime<Utc>>,
}

impl Shell {
    /// Whether a session with this status is on the shelf. A status newer than
    /// the last sync wins, so a finished session is never left out of the list.
    pub(super) fn on_working_shelf(&self, chat_id: &str, status: ChatIndicator) -> bool {
        status == ChatIndicator::Working && self.working_shelf.ids.contains(chat_id)
    }

    /// Re-decide who is on the shelf. Runs once per sidebar render, before
    /// rows are drawn.
    pub(super) fn sync_working_shelf(&mut self, cx: &mut Context<Self>) {
        // The Projects sidebar keeps running sessions under their project.
        if !self.settings.sidebar_working_section || self.sidebar_projects_view() {
            self.working_shelf = WorkingShelf::default();
            return;
        }
        // A row being dragged stays in the list until it lands.
        if self.sidebar_session_transfer.is_some()
            || self.sidebar_session_return.is_some()
            || self.pinned_session_drag.is_some()
        {
            return;
        }
        let placed: HashSet<String> = self
            .active_sidebar_pins(cx)
            .into_iter()
            .chain(
                self.active_sidebar_sections(cx)
                    .into_iter()
                    .flat_map(|section| section.session_ids),
            )
            // A bug stays in the Hive while it runs.
            .chain(self.hive_ids(cx))
            .collect();
        let model = self.sidebar_model(cx);
        let state = self.state.read(cx);
        let now = Utc::now();
        let open = state.selected_chat.as_deref();
        // A running parent whose side chat waits on an answer belongs in
        // Needs you, not on the shelf (Phase 7 O4).
        let rows: Vec<_> = model
            .overview(state)
            .into_iter()
            .map(|(status, chat)| (model.escalate(status, &chat.id), chat))
            .collect();
        let listed: HashSet<&str> = rows.iter().map(|(_, chat)| chat.id.as_str()).collect();
        let shelf = &mut self.working_shelf;
        let ids: HashSet<String> = rows
            .iter()
            .filter(|(status, chat)| {
                *status == ChatIndicator::Working
                    && !placed.contains(&chat.id)
                    && (open != Some(chat.id.as_str()) || shelf.ids.contains(&chat.id))
            })
            .map(|(_, chat)| chat.id.clone())
            .collect();
        for (status, chat) in &rows {
            if *status != ChatIndicator::Working && shelf.ids.contains(&chat.id) {
                shelf.returned.insert(chat.id.clone(), now);
            }
        }
        shelf
            .returned
            .retain(|id, _| !ids.contains(id) && listed.contains(id.as_str()));
        shelf.ids = ids;
    }

    /// A session that came off the shelf sorts as if it had activity then, so
    /// it comes back at the top instead of where its turn started.
    pub(super) fn sort_returned_session(&self, chat: &mut halterio_proto::Chat) {
        if let Some(returned) = self.working_shelf.returned.get(&chat.id)
            && chat.last_message_at.unwrap_or(chat.created_at) < *returned
        {
            chat.last_message_at = Some(*returned);
        }
    }

    /// The shelf's sessions under the project filter, in the list's sort.
    pub(super) fn working_shelf_chats(
        &self,
        cx: &App,
    ) -> Vec<(ChatIndicator, halterio_proto::Chat)> {
        let model = self.sidebar_model(cx);
        let state = self.state.read(cx);
        let mut chats: Vec<_> = model
            .sidebar_chats(state, self.settings.space_filter.as_deref())
            .into_iter()
            .filter(|(status, chat)| self.on_working_shelf(&chat.id, *status))
            .map(|(status, chat)| (status, chat.clone()))
            .collect();
        chats.sort_by(|left, right| {
            compare_sidebar_chats(self.settings.sidebar_sort, &left.1, &right.1)
        });
        chats
    }

    /// Open the shelf for a row it hides.
    pub(super) fn reveal_working_shelf(&mut self) {
        if !self.working_open {
            self.working_open = true;
            self.queue_sidebar_reveal("working");
        }
    }

    pub(super) fn render_working_section(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<DockedShelf> {
        let chats = self.working_shelf_chats(cx);
        if chats.is_empty() {
            return None;
        }
        let now = Utc::now();
        // Open, these rows are the end of the list, so they keep their chips.
        let order = if self.jump_hints && !self.overlay_owns_keyboard(cx) {
            self.sidebar_visible_order(cx)
        } else {
            Vec::new()
        };
        let model = self.sidebar_model(cx);
        let rows: Vec<_> = {
            let state = self.state.read(cx);
            chats
                .into_iter()
                .map(|(status, chat)| {
                    let jump_label = order
                        .iter()
                        .position(|id| *id == chat.id)
                        .filter(|slot| *slot < JUMP_SLOTS)
                        .map(|slot| self.settings.keymap.get(ShortcutId::JumpSession(slot)))
                        .filter(|combo| !combo.is_empty())
                        .map(|combo| badge_combo(combo).into());
                    ShelfRow {
                        corner: format_time_ago(
                            chat.last_message_at.unwrap_or(chat.created_at),
                            now,
                        )
                        .into(),
                        status,
                        jump_label,
                        row: self.sidebar_chat_data(status, chat, state, &model),
                    }
                })
                .collect()
        };
        let open = self.working_open;
        Some(self.render_sidebar_shelf(
            "working",
            "Working",
            open,
            |shell, open| shell.working_open = open,
            rows,
            theme,
            cx,
        ))
    }

    /// Fixture hook: open the Working shelf.
    pub fn fixture_open_working(&mut self, cx: &mut Context<Self>) {
        self.working_open = true;
        cx.notify();
    }

    /// Fixture hook: open the Settled section, which starts closed.
    pub fn fixture_open_settled(&mut self, cx: &mut Context<Self>) {
        self.archived_open = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;
    use gpui::{TestAppContext, WindowHandle};

    fn shell(cx: &mut TestAppContext, dir: &tempfile::TempDir) -> WindowHandle<Shell> {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let data_dir = dir.path().to_path_buf();
        let window = cx.add_window(move |_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir,
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            )
        });
        window
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                shell.settings.sidebar_working_section = true;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
                    state.chats = [("a", 1), ("b", 2), ("c", 3)]
                        .into_iter()
                        .map(|(id, hours)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "deviceId": "local", "archived": false,
                                "createdAt": Utc::now() - ChronoDuration::hours(hours),
                            }))
                            .unwrap()
                        })
                        .collect();
                });
            })
            .unwrap();
        window
    }

    /// Give `id` a live session in `status`, replacing any it had.
    fn set_status(shell: &Shell, id: &str, status: &str, cx: &mut Context<Shell>) {
        shell.state.update(cx, |state, _| {
            state.sessions.retain(|session| session.chat_id != id);
            state.sessions.push(
                serde_json::from_value(serde_json::json!({
                    "chatId": id, "deviceId": "local", "status": status,
                    "startedAt": Utc::now(), "updatedAt": Utc::now(),
                }))
                .unwrap(),
            );
        });
    }

    fn select(shell: &Shell, id: Option<&str>, cx: &mut Context<Shell>) {
        shell.state.update(cx, |state, _| {
            state.selected_chat = id.map(str::to_owned);
        });
    }

    fn shelf(shell: &Shell, cx: &App) -> Vec<String> {
        shell
            .working_shelf_chats(cx)
            .into_iter()
            .map(|(_, chat)| chat.id)
            .collect()
    }

    #[gpui::test]
    fn off_by_default_a_running_session_stays_in_the_list(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                assert!(!crate::settings::UiSettings::default().sidebar_working_section);
                shell.settings.sidebar_working_section = false;
                set_status(shell, "b", "working", cx);
                shell.sync_working_shelf(cx);
                assert!(shelf(shell, cx).is_empty());
                assert_eq!(shell.sidebar_visible_order(cx), ["a", "b", "c"]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn shelf_rows_can_be_selected_while_the_shelf_is_open(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                set_status(shell, "b", "working", cx);
                shell.sync_working_shelf(cx);
                assert_eq!(shell.selectable_sidebar_rows(cx), ["a", "c"]);
                shell.working_open = true;
                assert_eq!(shell.selectable_sidebar_rows(cx), ["a", "c", "b"]);
                let (command, shift) = (gpui::Modifiers::secondary_key(), gpui::Modifiers::shift());
                assert!(shell.click_sidebar_row("a", true, command, cx));
                assert!(shell.click_sidebar_row("b", true, shift, cx));
                for id in ["a", "b", "c"] {
                    assert!(shell.sidebar_selection.contains(id), "{id} is in the range");
                }
                shell.working_open = false;
                shell.sync_sidebar_selection(cx);
                assert!(!shell.sidebar_selection.contains("b"), "its row is gone");
                assert!(shell.sidebar_selection.contains("a"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn running_sessions_wait_on_the_shelf(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                set_status(shell, "b", "working", cx);
                shell.sync_working_shelf(cx);
                assert_eq!(shelf(shell, cx), ["b"]);
                assert_eq!(shell.sidebar_visible_order(cx), ["a", "c"]);
                assert!(!shell.sidebar_hover_card_row_visible("b", cx));

                // Open, the shelf's rows are the end of the list.
                shell.working_open = true;
                assert_eq!(shell.sidebar_visible_order(cx), ["a", "c", "b"]);
                assert!(shell.sidebar_hover_card_row_visible("b", cx));
            })
            .unwrap();
    }

    #[gpui::test]
    fn pinned_and_sectioned_sessions_stay_where_they_are(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                shell
                    .settings
                    .sidebar_pins_mut("local".into())
                    .push("c".into());
                shell.settings.sidebar_sections_by_profile.insert(
                    "local".into(),
                    vec![halterio_proto::SidebarSection {
                        id: "focus".into(),
                        name: "Focus".into(),
                        session_ids: vec!["b".into()],
                        collapsed: false,
                    }],
                );
                set_status(shell, "b", "working", cx);
                set_status(shell, "c", "working", cx);
                shell.sync_working_shelf(cx);
                assert!(shelf(shell, cx).is_empty());
                assert_eq!(shell.sidebar_visible_order(cx), ["c", "b", "a"]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_open_session_stays_where_it_is_drawn(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                // Sent from the list: it stays there while it's open.
                select(shell, Some("a"), cx);
                set_status(shell, "a", "working", cx);
                shell.sync_working_shelf(cx);
                assert!(shelf(shell, cx).is_empty());

                // Leaving it sends it to the shelf.
                select(shell, Some("b"), cx);
                shell.sync_working_shelf(cx);
                assert_eq!(shelf(shell, cx), ["a"]);

                // Opened from the shelf: it doesn't jump back to the list.
                select(shell, Some("a"), cx);
                shell.sync_working_shelf(cx);
                assert_eq!(shelf(shell, cx), ["a"]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_finished_session_comes_back_at_the_top(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                set_status(shell, "c", "working", cx);
                shell.sync_working_shelf(cx);
                assert_eq!(shell.sidebar_visible_order(cx), ["a", "b"]);

                set_status(shell, "c", "idle", cx);
                // Back in the list before the next sidebar render.
                assert_eq!(shell.sidebar_visible_order(cx), ["a", "b", "c"]);
                shell.sync_working_shelf(cx);
                assert!(shelf(shell, cx).is_empty());
                assert_eq!(shell.sidebar_visible_order(cx), ["c", "a", "b"]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_session_that_needs_you_comes_back_at_the_top(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                set_status(shell, "b", "working", cx);
                set_status(shell, "c", "working", cx);
                shell.sync_working_shelf(cx);
                set_status(shell, "c", "awaitingInput", cx);
                shell.sync_working_shelf(cx);
                assert_eq!(shelf(shell, cx), ["b"]);
                assert_eq!(shell.sidebar_visible_order(cx), ["c", "a"]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn renaming_a_shelf_row_opens_the_shelf(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                set_status(shell, "b", "working", cx);
                shell.sync_working_shelf(cx);
                assert!(shell.reveal_sidebar_chat("b", cx));
                assert!(shell.working_open);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_row_finishing_on_the_shelf_takes_its_own_attention_group(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                shell.settings.sidebar_organization = SidebarOrganization::ByAttention;
                set_status(shell, "b", "working", cx);
                shell.sync_working_shelf(cx);
                select(shell, Some("b"), cx);
                shell.sync_working_shelf(cx);
                shell.sync_attention_hold(cx);

                set_status(shell, "b", "idle", cx);
                shell.sync_working_shelf(cx);
                shell.sync_attention_hold(cx);
                assert_eq!(
                    shell.attention_group_for("b", ChatIndicator::Idle),
                    halterio_proto::view::AttentionGroup::Recent
                );
            })
            .unwrap();
    }

    struct SidebarHost(Entity<Shell>, f32);

    impl Render for SidebarHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |shell, cx| {
                div()
                    .w(px(280.0))
                    .h(px(self.1))
                    .child(shell.render_chat_sidebar(&Theme::default(), cx))
            })
        }
    }

    fn drawn_sidebar<'a>(
        cx: &'a mut TestAppContext,
        dir: &tempfile::TempDir,
    ) -> (Entity<SidebarHost>, &'a mut gpui::VisualTestContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let data_dir = dir.path().to_path_buf();
        cx.add_window_view(move |_, cx| {
            let shell = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(
                    state,
                    EngineBootConfig {
                        data_dir,
                        ipc_port: 0,
                        edge_url: "http://127.0.0.1:1".into(),
                        edge_token: None,
                        org_id: None,
                        workos_client_id: None,
                        default_harness: halterio_proto::HarnessId::Mock,
                    },
                    cx,
                );
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                shell.settings.sidebar_working_section = true;
                shell.state.update(cx, |state, _| {
                    state.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
                    state.chats = ["a", "b", "c"]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, id)| {
                            serde_json::from_value(serde_json::json!({
                                "id": id, "title": id, "deviceId": "local", "archived": false,
                                "createdAt": Utc::now() - ChronoDuration::hours(ix as i64 + 1),
                            }))
                            .unwrap()
                        })
                        .collect();
                });
                set_status(&shell, "b", "working", cx);
                shell
            });
            SidebarHost(shell, 800.0)
        })
    }

    #[gpui::test]
    fn expanded_shelves_leave_room_to_browse_sessions(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (host, cx) = drawn_sidebar(cx, &dir);
        let shell = host.read_with(cx, |host, _| host.0.clone());
        shell.update(cx, |shell, cx| {
            shell.working_open = true;
            shell.snoozed_open = true;
            shell.archived_open = true;
            shell.settings.sidebar_show_archived = true;
            shell.settings.sidebar_show_project_label = true;
            shell.settings.sidebar_compact = false;
            shell.state.update(cx, |state, _| {
                for ix in 0..10 {
                    for shelf in ["running", "snoozed", "settled"] {
                        let mut chat = state.chats[0].clone();
                        chat.id = format!("{shelf}-{ix}");
                        chat.archived = shelf == "settled";
                        if shelf == "snoozed" {
                            state.sidebar_preferences.snoozes.push(
                                halterio_proto::snooze::SidebarSnooze {
                                    session_id: chat.id.clone(),
                                    until_ms: (Utc::now() + ChronoDuration::hours(2))
                                        .timestamp_millis(),
                                },
                            );
                        }
                        state.chats.push(chat);
                    }
                }
            });
            for ix in 0..10 {
                set_status(shell, &format!("running-{ix}"), "working", cx);
            }
        });
        for height in [860.0, 600.0, 440.0] {
            host.update(cx, |host, cx| {
                host.1 = height;
                cx.notify();
            });
            cx.run_until_parked();
            let list = shell.read_with(cx, |shell, _| shell.sidebar_scroll.bounds());
            assert!(
                list.size.height >= px(104.0),
                "sidebar {height}, list {list:?}"
            );
            let dock = cx.debug_bounds("sidebar-shelves").unwrap();
            assert!(dock.top() >= list.bottom());
            assert!(dock.bottom() <= px(height - 36.0), "room for the footer");
            let mut bottom = list.bottom();
            for (key, body, compact) in [
                ("working-toggle", "working-sessions", false),
                ("snoozed-toggle", "snoozed-sessions", false),
                ("archived-toggle", "settled-sessions", true),
            ] {
                let header = cx.debug_bounds(key).unwrap();
                let viewport = cx.debug_bounds(body).unwrap();
                assert!(header.top() >= bottom, "sidebar {height}, {key} {header:?}");
                assert_eq!(header.size.height, px(super::spaces::SETTLED_HEADER_HEIGHT));
                assert!(viewport.top() >= header.bottom());
                let first = super::spaces::SIDEBAR_DISCLOSURE_BODY_INSET
                    + sidebar_row_height(compact, true, false, false);
                assert!(
                    viewport.size.height >= px(first),
                    "sidebar {height}, {body} {viewport:?}"
                );
                bottom = viewport.bottom();
            }
            if height < 500.0 {
                assert!(bottom > dock.bottom(), "exercise the overflowing dock");
                let position = cx.debug_bounds("working-toggle").unwrap().center();
                cx.simulate_event(gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-500.0))),
                    ..Default::default()
                });
                assert!(cx.debug_bounds("settled-sessions").unwrap().bottom() <= dock.bottom());
                let position = cx.debug_bounds("archived-toggle").unwrap().center();
                cx.simulate_event(gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(500.0))),
                    ..Default::default()
                });
                assert_eq!(cx.debug_bounds("working-toggle").unwrap().top(), dock.top());
                assert_eq!(
                    shell.read_with(cx, |shell, _| shell.sidebar_scroll.bounds()),
                    list
                );
            } else {
                assert!(
                    bottom <= dock.bottom(),
                    "all shelves should fit at {height} px"
                );
            }
        }
    }

    #[gpui::test]
    fn the_shelf_is_drawn_under_the_list_closed_until_clicked(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (host, cx) = drawn_sidebar(cx, &dir);
        let shell = host.read_with(cx, |host, _| host.0.clone());
        cx.run_until_parked();

        assert!(cx.debug_bounds("session-slot-a").is_some());
        assert!(cx.debug_bounds("session-slot-b").is_none());
        let toggle = cx.debug_bounds("working-toggle").unwrap();
        assert!(toggle.top() >= cx.debug_bounds("session-slot-c").unwrap().bottom());
        assert!(cx.debug_bounds("chat-b").unwrap().size.height > px(0.0));

        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.working_open));

        // Finished, it's a list row again and the empty shelf is gone.
        shell.update(cx, |shell, cx| set_status(shell, "b", "idle", cx));
        host.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(cx.debug_bounds("working-toggle").is_none());
        assert!(cx.debug_bounds("session-slot-b").is_some());
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.sidebar_visible_order(cx), ["b", "a", "c"]);
        });
    }

    #[gpui::test]
    fn a_dragged_row_stays_in_the_list_until_it_lands(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (host, cx) = drawn_sidebar(cx, &dir);
        let shell = host.read_with(cx, |host, _| host.0.clone());
        cx.run_until_parked();

        let from = cx.debug_bounds("chat-a").unwrap().center();
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(
            from + gpui::point(px(8.0), px(0.0)),
            Some(gpui::MouseButton::Left),
            gpui::Modifiers::default(),
        );
        assert!(shell.read_with(cx, |shell, _| shell.sidebar_session_transfer.is_some()));

        shell.update(cx, |shell, cx| set_status(shell, "a", "working", cx));
        host.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(cx.debug_bounds("session-slot-a").is_some());
        shell.read_with(cx, |shell, cx| assert_eq!(shelf(shell, cx), ["b"]));

        cx.simulate_mouse_up(from, gpui::MouseButton::Left, gpui::Modifiers::default());
        shell.update(cx, |shell, cx| {
            shell.sidebar_session_return = None;
            cx.notify();
        });
        host.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(cx.debug_bounds("session-slot-a").is_none());
        shell.read_with(cx, |shell, cx| assert_eq!(shelf(shell, cx), ["a", "b"]));
    }

    #[gpui::test]
    fn turning_it_off_brings_everyone_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, &dir);
        window
            .update(cx, |shell, _, cx| {
                set_status(shell, "c", "working", cx);
                shell.sync_working_shelf(cx);
                shell.settings.sidebar_working_section = false;
                shell.sync_working_shelf(cx);
                assert!(shelf(shell, cx).is_empty());
                assert_eq!(shell.sidebar_visible_order(cx), ["a", "b", "c"]);
            })
            .unwrap();
    }
}
