//! Side chats reach the person (Phase 7 O4, docs/design/agent-orchestration.md
//! §4). The sidebar lists top-level sessions only, so a side chat an agent
//! started can block on a question with nobody seeing it. This module is
//! what lifts it into view:
//!
//! - the parent row's rollup, `3 side · 1 needs you`;
//! - the parent's place in Needs you (the By attention group, the Next needs
//!   you shortcut and the app icon's count) while any of its side chats is
//!   waiting on an answer;
//! - opening a side chat from a banner or from Needs you: its parent opens,
//!   and the side chat opens in the right pane;
//! - the lanes card's Stop all.
//!
//! Banners and chimes for side chats follow `halterio_engine::desktop_notify`
//! (`chat_ping`, `banner_title`).
//!
//! With side chats of side chats (O7, `orchestration.maxDepth` above 1), the
//! rollup's count and the lanes card stay one level deep, but what needs the
//! person, what Stop all stops and where a banner lands cover the whole tree:
//! a blocked grandchild lifts its top-level chat into Needs you, and opens
//! beside it.

use super::*;
use halterio_proto::{Chat, ChatIndicator};

/// A parent's live (unarchived) side chats, by what they need.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SideChatRollup {
    pub live: usize,
    /// Waiting on an answer.
    pub needs_you: usize,
    /// Working, or waiting on an answer: what Stop all stops.
    pub running: usize,
}

impl SideChatRollup {
    /// The row's text: `3 side`, then ` · 1 needs you` when one is blocked.
    pub fn label(self) -> Option<(SharedString, Option<SharedString>)> {
        (self.live > 0).then(|| {
            (
                SharedString::from(format!("{} side", self.live)),
                (self.needs_you > 0).then(|| format!("{} needs you", self.needs_you).into()),
            )
        })
    }
}

fn live_children<'a>(state: &'a AppState, parent: &'a str) -> impl Iterator<Item = &'a Chat> {
    state
        .chats
        .iter()
        .filter(move |chat| !chat.archived && chat.parent_chat_id.as_deref() == Some(parent))
}

/// Every live side chat below `root`, side chats of side chats included.
fn live_descendants<'a>(state: &'a AppState, root: &str) -> impl Iterator<Item = &'a Chat> {
    halterio_proto::orchestration::descendants(root, &state.chats)
        .into_iter()
        .filter(|chat| !chat.archived)
}

/// The top-level chat of `chat_id`'s tree, as this app knows it.
pub(crate) fn root_chat(state: &AppState, chat_id: &str) -> String {
    halterio_proto::orchestration::root_of(chat_id, &state.chats)
}

pub(crate) fn side_chat_rollup(
    state: &AppState,
    parent: &str,
    now: DateTime<Utc>,
) -> SideChatRollup {
    let mut rollup = SideChatRollup {
        live: live_children(state, parent).count(),
        ..Default::default()
    };
    for child in live_descendants(state, parent) {
        match state.display_status_for(child, now) {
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

/// The side chat of `parent` that has waited longest on an answer.
pub(crate) fn blocked_side_chat(
    state: &AppState,
    parent: &str,
    now: DateTime<Utc>,
) -> Option<Chat> {
    live_descendants(state, parent)
        .filter(|child| state.display_status_for(child, now) == ChatIndicator::AwaitingInput)
        .min_by_key(|child| child.last_message_at.unwrap_or(child.created_at))
        .cloned()
}

/// `own`, the status of `chat`, as attention sees it: a parent that is
/// working or idle while one of its side chats waits on an answer needs the
/// person too. Only grouping uses this; the row's own dot and word stay the
/// parent's.
pub(crate) fn escalate(
    own: ChatIndicator,
    state: &AppState,
    chat: &Chat,
    now: DateTime<Utc>,
) -> ChatIndicator {
    if matches!(own, ChatIndicator::Working | ChatIndicator::Idle)
        && live_descendants(state, &chat.id)
            .any(|child| state.display_status_for(child, now) == ChatIndicator::AwaitingInput)
    {
        ChatIndicator::AwaitingInput
    } else {
        own
    }
}

/// [`escalate`] over `chat`'s own display status.
pub(crate) fn attention_status(state: &AppState, chat: &Chat, now: DateTime<Utc>) -> ChatIndicator {
    escalate(state.display_status_for(chat, now), state, chat, now)
}

impl Shell {
    /// Open `chat_id` for whoever asked for the person: a side chat opens
    /// in its parent's right pane, a parent in Needs you only for a blocked
    /// side chat opens with that side chat beside it. Banners and Next needs
    /// you land here.
    pub fn open_chat_for_attention(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let (chat, parent, blocked) = {
            let state = self.state.read(cx);
            let now = Utc::now();
            let chat = state.chats.iter().find(|c| c.id == chat_id).cloned();
            // The top of its tree, so a side chat of a side chat opens
            // beside the session the sidebar lists.
            let parent = chat
                .as_ref()
                .filter(|c| c.parent_chat_id.is_some())
                .map(|c| root_chat(state, &c.id))
                .filter(|root| *root != chat_id && state.chats.iter().any(|c| c.id == *root));
            let blocked = chat
                .as_ref()
                .filter(|c| {
                    c.is_top_level()
                        && !matches!(
                            state.display_status_for(c, now),
                            ChatIndicator::AwaitingInput
                                | ChatIndicator::Errored
                                | ChatIndicator::Completed
                        )
                })
                .and_then(|c| blocked_side_chat(state, &c.id, now));
            (chat, parent, blocked)
        };
        match (chat, parent) {
            (Some(child), Some(parent)) => {
                self.open_chat(parent.clone(), cx);
                // Keyed by the parent, so it opens in that pane even before
                // the switch to it has been observed.
                self.open_side_chat(child, parent, cx);
            }
            _ => {
                let bug_needs = blocked.is_none()
                    && super::hive::needs::digest_needs_you(self.state.read(cx), &chat_id);
                self.open_chat(chat_id.clone(), cx);
                if let Some(child) = blocked {
                    self.open_side_chat(child, chat_id, cx);
                } else if bug_needs {
                    // A bug's digest: what needs the person is in its Overview.
                    self.open_hive_overview_after_switch(false, cx);
                }
            }
        }
    }

    /// The lanes card's Stop all: interrupt every side chat below `parent`,
    /// at any depth, that is working or waiting on an answer.
    pub(super) fn stop_side_chats(&mut self, parent: &str, cx: &mut Context<Self>) {
        let ids: Vec<String> = {
            let state = self.state.read(cx);
            let now = Utc::now();
            live_descendants(state, parent)
                .filter(|child| {
                    matches!(
                        state.display_status_for(child, now),
                        ChatIndicator::Working | ChatIndicator::AwaitingInput
                    )
                })
                .map(|child| child.id.clone())
                .collect()
        };
        self.composer.update(cx, |composer, cx| {
            for id in ids {
                composer.interrupt_chat(id, cx);
            }
        });
        cx.notify();
    }
}

/// The parent row's rollup, muted, with its "needs you" in the waiting color.
/// `remote` says where side chats on other computers run ("on Studio", Mesh
/// M4): a computer glyph that says so on hover, so the row's project keeps
/// its room. A compact row leaves it out.
pub(super) fn render_rollup(
    id: impl Into<SharedString>,
    rollup: SideChatRollup,
    remote: Option<SharedString>,
    compact: bool,
    theme: &Theme,
) -> Option<AnyElement> {
    let (side, needs_you) = rollup.label()?;
    // A compact row has room for what needs the person, and no more.
    if compact && needs_you.is_none() {
        return None;
    }
    let urgent = spaces::status_dot_color(ChatIndicator::AwaitingInput, theme);
    let id: SharedString = id.into();
    Some(
        div()
            .id(id.clone())
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .whitespace_nowrap()
            .text_size(crate::typography::ui_rems(10.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(
                icon(icons::CHAT_ROUND_LINE)
                    .size(px(10.0))
                    .flex_none()
                    .text_color(if needs_you.is_some() {
                        urgent
                    } else {
                        theme.text_faint
                    }),
            )
            .when(!compact, |el| {
                el.child(div().text_color(theme.text_muted).child(side))
                    .when_some(remote, |el, remote| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("{id}-remote")))
                                .debug_selector(|| "side-chats-remote".into())
                                .flex_none()
                                .ml(px(2.0))
                                .aria_label(remote.clone())
                                .tooltip(crate::settings::widgets::text_tooltip(remote))
                                .child(
                                    icon(icons::MONITOR)
                                        .size(px(10.0))
                                        .text_color(theme.text_faint),
                                ),
                        )
                    })
            })
            .when_some(needs_you, |el, needs_you| {
                el.when(!compact, |el| {
                    el.child(div().text_color(theme.text_muted).child("\u{b7}"))
                })
                .child(div().text_color(urgent).child(needs_you))
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": "local", "archived": false,
            "createdAt": Utc::now() - chrono::Duration::minutes(5),
            "lastSeenAt": Utc::now(),
            "parentChatId": parent,
        }))
        .unwrap()
    }

    fn session(chat: &str, status: &str) -> halterio_proto::Session {
        serde_json::from_value(serde_json::json!({
            "chatId": chat, "deviceId": "local", "status": status,
            "startedAt": Utc::now(), "updatedAt": Utc::now(),
        }))
        .unwrap()
    }

    fn state() -> AppState {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.no_project = true;
        let mut archived = chat("gone", Some("lead"));
        archived.archived = true;
        state.chats = vec![
            chat("lead", None),
            chat("tests", Some("lead")),
            chat("docs", Some("lead")),
            chat("lint", Some("lead")),
            archived,
            chat("calm", None),
            chat("calm-child", Some("calm")),
        ];
        state.sessions = vec![
            session("lead", "working"),
            session("tests", "awaitingInput"),
            session("docs", "working"),
            session("gone", "awaitingInput"),
        ];
        state
    }

    /// The panel tests' shell (chats "a" open and "b"), with a test engine
    /// and side chats under "b": one running, one blocked, one idle.
    fn shell_with_side_chats(
        cx: &mut gpui::TestAppContext,
    ) -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        tokio::sync::mpsc::Receiver<String>,
        Entity<Shell>,
        &mut gpui::VisualTestContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(64);
        let (replies, inbound) = tokio::sync::mpsc::channel(64);
        std::mem::forget(replies);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
                out, inbound,
            ))
        };
        let (dir, shell, cx) = super::super::panel_interaction_tests::setup(cx);
        shell.update(cx, |shell, cx| {
            shell.state.update(cx, |state, cx| {
                state.set_test_engine(engine);
                for (id, status) in [
                    ("b-run", Some("working")),
                    ("b-ask", Some("awaitingInput")),
                    ("b-idle", None),
                ] {
                    state.chats.push(chat(id, Some("b")));
                    if let Some(status) = status {
                        state.sessions.push(session(id, status));
                    }
                }
                cx.notify();
            });
        });
        cx.run_until_parked();
        (dir, runtime, requests, shell, cx)
    }

    #[gpui::test]
    fn stop_all_interrupts_the_running_and_blocked_side_chats(cx: &mut gpui::TestAppContext) {
        let (_dir, runtime, mut requests, shell, cx) = shell_with_side_chats(cx);
        while requests.try_recv().is_ok() {}
        {
            let _guard = runtime.enter();
            shell.update(cx, |shell, cx| shell.stop_side_chats("b", cx));
            cx.run_until_parked();
        }
        let mut stopped: Vec<String> = std::iter::from_fn(|| requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .filter(|request| request["method"] == halterio_rpc::methods::QUEUE_COMMAND)
            .inspect(|request| assert_eq!(request["params"]["command"]["kind"], "interrupt"))
            .map(|request| request["params"]["chatId"].as_str().unwrap().to_owned())
            .collect();
        stopped.sort();
        assert_eq!(stopped, ["b-ask", "b-run"]);
    }

    #[gpui::test]
    fn a_side_chats_banner_opens_it_beside_its_parent(cx: &mut gpui::TestAppContext) {
        let (_dir, runtime, _requests, shell, cx) = shell_with_side_chats(cx);
        let _guard = runtime.enter();
        shell.update(cx, |shell, cx| {
            shell.open_chat_for_attention("b-ask".into(), cx)
        });
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("b"));
            assert_eq!(shell.active_chat, "b");
            let RightSurface::SideChat(id) = shell.resolved_right_active(cx) else {
                panic!("the right pane shows the side chat");
            };
            let tab = shell.side_chats.get(&id).unwrap();
            assert_eq!(tab.state.read(cx).selected_chat.as_deref(), Some("b-ask"));
            assert!(shell.right_pane_open(cx));
        });
        // Next needs you on the open parent brings a closed side chat back.
        shell.update(cx, |shell, cx| {
            shell.side_chats.clear();
            shell.right_tabs.clear();
            shell.open_next_needs_you(cx);
        });
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            let RightSurface::SideChat(id) = shell.resolved_right_active(cx) else {
                panic!("the blocked side chat is back");
            };
            let tab = shell.side_chats.get(&id).unwrap();
            assert_eq!(tab.state.read(cx).selected_chat.as_deref(), Some("b-ask"));
        });
        // Next needs you on the parent itself opens its blocked side chat too.
        shell.update(cx, |shell, cx| {
            shell.side_chats.clear();
            shell.right_tabs.clear();
            shell.open_chat("a".into(), cx);
        });
        cx.run_until_parked();
        shell.update(cx, |shell, cx| shell.open_chat_for_attention("b".into(), cx));
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            let RightSurface::SideChat(id) = shell.resolved_right_active(cx) else {
                panic!("the parent opens with its blocked side chat");
            };
            let tab = shell.side_chats.get(&id).unwrap();
            assert_eq!(tab.state.read(cx).selected_chat.as_deref(), Some("b-ask"));
        });
    }

    #[test]
    fn the_rollup_counts_live_side_chats_and_what_they_need() {
        let state = state();
        let rollup = side_chat_rollup(&state, "lead", Utc::now());
        assert_eq!(
            rollup,
            SideChatRollup {
                live: 3,
                needs_you: 1,
                running: 2
            }
        );
        let (side, needs_you) = rollup.label().unwrap();
        assert_eq!(side.as_ref(), "3 side");
        assert_eq!(needs_you.as_deref(), Some("1 needs you"));
        let calm = side_chat_rollup(&state, "calm", Utc::now());
        assert_eq!(calm.label().unwrap().1, None);
        assert_eq!(side_chat_rollup(&state, "tests", Utc::now()).label(), None);
    }

    #[test]
    fn a_blocked_side_chat_lifts_its_parent_into_needs_you() {
        use halterio_proto::view::AttentionGroup;
        let mut state = state();
        let now = Utc::now();
        let group = |state: &AppState, id: &str| {
            let chat = state.chats.iter().find(|c| c.id == id).unwrap();
            AttentionGroup::of(attention_status(state, chat, now))
        };
        assert_eq!(group(&state, "lead"), AttentionGroup::NeedsYou);
        assert_eq!(group(&state, "calm"), AttentionGroup::Recent);
        assert_eq!(
            blocked_side_chat(&state, "lead", now).map(|c| c.id),
            Some("tests".into())
        );
        // Answered, the parent is back to running.
        state.sessions[1] = session("tests", "working");
        assert_eq!(group(&state, "lead"), AttentionGroup::Running);
        assert_eq!(blocked_side_chat(&state, "lead", now), None);
        // An archived side chat waiting on nothing anyone sees doesn't count.
        assert_eq!(side_chat_rollup(&state, "lead", now).needs_you, 0);
    }

    /// O7: a side chat of a side chat counts toward what needs the person,
    /// but not toward the top-level chat's own side chats.
    #[test]
    fn a_blocked_grandchild_lifts_the_top_level_chat() {
        use halterio_proto::view::AttentionGroup;
        let mut state = state();
        state.chats.push(chat("calm-grand", Some("calm-child")));
        state.sessions.push(session("calm-grand", "awaitingInput"));
        let now = Utc::now();
        let calm = state.chats.iter().find(|c| c.id == "calm").unwrap().clone();
        assert_eq!(
            AttentionGroup::of(attention_status(&state, &calm, now)),
            AttentionGroup::NeedsYou
        );
        assert_eq!(
            side_chat_rollup(&state, "calm", now),
            SideChatRollup { live: 1, needs_you: 1, running: 1 }
        );
        assert_eq!(
            blocked_side_chat(&state, "calm", now).map(|c| c.id),
            Some("calm-grand".into())
        );
        assert_eq!(root_chat(&state, "calm-grand"), "calm");
    }

    #[gpui::test]
    fn stop_all_and_banners_reach_side_chats_of_side_chats(cx: &mut gpui::TestAppContext) {
        let (_dir, runtime, mut requests, shell, cx) = shell_with_side_chats(cx);
        shell.update(cx, |shell, cx| {
            shell.state.update(cx, |state, cx| {
                state.chats.push(chat("b-grand", Some("b-idle")));
                state.sessions.push(session("b-grand", "working"));
                cx.notify();
            });
        });
        cx.run_until_parked();
        while requests.try_recv().is_ok() {}
        let _guard = runtime.enter();
        shell.update(cx, |shell, cx| shell.stop_side_chats("b", cx));
        cx.run_until_parked();
        let mut stopped: Vec<String> = std::iter::from_fn(|| requests.try_recv().ok())
            .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
            .filter(|request| request["method"] == halterio_rpc::methods::QUEUE_COMMAND)
            .map(|request| request["params"]["chatId"].as_str().unwrap().to_owned())
            .collect();
        stopped.sort();
        assert_eq!(stopped, ["b-ask", "b-grand", "b-run"]);
        // A grandchild's banner lands on the top-level chat, with the
        // grandchild beside it.
        shell.update(cx, |shell, cx| shell.open_chat("a".into(), cx));
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            shell.open_chat_for_attention("b-grand".into(), cx)
        });
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("b"));
            let RightSurface::SideChat(id) = shell.resolved_right_active(cx) else {
                panic!("the right pane shows the grandchild");
            };
            let tab = shell.side_chats.get(&id).unwrap();
            assert_eq!(tab.state.read(cx).selected_chat.as_deref(), Some("b-grand"));
        });
    }
}
