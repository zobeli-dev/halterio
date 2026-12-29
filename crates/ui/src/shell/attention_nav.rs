//! The Needs you inbox from the keyboard and the app icon (quality-of-life
//! Q3): `NextNeedsYou` opens the next session waiting on the user, the app
//! icon carries how many there are, and the Dock icon bounces once when a
//! session starts asking something while Halterio is in the background.
//!
//! "Needs you" is the sidebar's own group (`AttentionGroup::NeedsYou`: asking
//! for input, failed, or finished and not seen yet), across every project
//! regardless of the sidebar's project filter, top-level sessions only. A
//! parent whose side chat waits on an answer is in it too, and opens with
//! that side chat beside it (Phase 7 O4, `side_chat_attention.rs`). So is a
//! bug in the Hive whose digest lists something for the person
//! (`hive::needs`); it opens with its Overview.

use super::*;
use halterio_proto::view::AttentionGroup;

#[derive(Default)]
pub(super) struct AttentionNav {
    /// The count last put on the app icon; `None` until the first sync, so
    /// a stale badge from an earlier run is cleared at startup.
    badge: Option<usize>,
}

/// The sessions in Needs you, in sidebar (recency) order.
fn needs_you_order(state: &AppState) -> Vec<String> {
    let now = Utc::now();
    state
        .overview_chats(now)
        .into_iter()
        .filter(|(status, chat)| {
            chat.is_top_level()
                && (AttentionGroup::of(side_chat_attention::escalate(*status, state, chat, now))
                    == AttentionGroup::NeedsYou
                    || hive::needs::digest_needs_you(state, &chat.id))
        })
        .map(|(_, chat)| chat.id.clone())
        .collect()
}

impl Shell {
    /// Open the next session that needs the user, after the open one and
    /// wrapping around. Opening a finished session marks it seen, which
    /// takes it out of the group, so repeated presses work through the queue.
    pub(super) fn open_next_needs_you(&mut self, cx: &mut Context<Self>) {
        if self.overlay_owns_keyboard(cx) {
            return;
        }
        let (order, selected) = {
            let state = self.state.read(cx);
            (needs_you_order(state), state.selected_chat.clone())
        };
        match tabs::cycle_target(&order, selected.as_deref(), true) {
            Some(target) if selected.as_deref() != Some(target.as_str()) => {
                self.open_chat_for_attention(target, cx)
            }
            // Open already, but its blocked side chat may have been closed:
            // bring that back rather than say there's nowhere to go.
            Some(target)
                if side_chat_attention::blocked_side_chat(
                    self.state.read(cx),
                    &target,
                    Utc::now(),
                )
                .is_some() =>
            {
                self.open_chat_for_attention(target, cx)
            }
            Some(_) => self.show_notice(
                crate::toast::ToastKind::Info,
                "This is the only session that needs you",
                cx,
            ),
            None => self.show_notice(
                crate::toast::ToastKind::Info,
                "No sessions need you right now",
                cx,
            ),
        }
    }

    /// Put the Needs you count on the app icon, when it changed. Runs on
    /// every state change; cheap next to the rest of that pass.
    pub(super) fn sync_dock_badge(&mut self, cx: &mut Context<Self>) {
        // A bug's line that was put off counts again when its time is up.
        self.schedule_need_wake(cx);
        let count = if self.settings.dock_badge_enabled {
            needs_you_order(self.state.read(cx)).len()
        } else {
            0
        };
        if self.attention_nav.badge != Some(count) {
            self.attention_nav.badge = Some(count);
            crate::notify::set_badge(count);
        }
    }

    /// A session just started waiting on the user (an input request). Bounce
    /// the Dock icon once when Halterio is in the background.
    pub(super) fn bounce_for_question(&self, app_focused: bool) {
        if self.settings.dock_bounce_enabled && !app_focused {
            crate::notify::request_attention();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(
        id: &str,
        minutes_ago: i64,
        unseen: bool,
        parent: Option<&str>,
    ) -> halterio_proto::Chat {
        let at = Utc::now() - chrono::Duration::minutes(minutes_ago);
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": "local", "archived": false,
            "createdAt": at,
            "lastMessageAt": at,
            "lastSeenAt": if unseen { None } else { Some(at) },
            "parentChatId": parent,
        }))
        .unwrap()
    }

    #[test]
    fn needs_you_is_unseen_top_level_sessions_in_recency_order() {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.no_project = true;
        state.chats = vec![
            chat("seen", 1, false, None),
            chat("older", 30, true, None),
            chat("newer", 5, true, None),
            chat("side", 2, true, Some("newer")),
        ];
        assert_eq!(needs_you_order(&state), ["newer", "older"]);
    }

    #[test]
    fn a_parent_whose_side_chat_waits_on_an_answer_needs_you() {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.no_project = true;
        state.chats = vec![
            chat("seen", 1, false, None),
            chat("side", 2, false, Some("seen")),
        ];
        assert!(needs_you_order(&state).is_empty());
        state.sessions = vec![
            serde_json::from_value(serde_json::json!({
                "chatId": "side", "deviceId": "local", "status": "awaitingInput",
                "startedAt": Utc::now(), "updatedAt": Utc::now(),
            }))
            .unwrap(),
        ];
        assert_eq!(needs_you_order(&state), ["seen"]);
    }

    #[test]
    fn a_bug_whose_digest_lists_something_needs_you() {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.no_project = true;
        state.chats = vec![chat("bug", 1, false, None), chat("plain", 2, false, None)];
        let needs = |id: &str| halterio_proto::hive::HiveNeeds {
            session_id: id.into(),
            items: vec!["Pick a provider".into()],
            updated_at: Utc::now(),
            from: Vec::new(),
            snoozed: Vec::new(),
        };
        // Listed, but not a bug (it left the Hive): nothing.
        state.sidebar_preferences.hive_needs = vec![needs("bug"), needs("plain")];
        assert!(needs_you_order(&state).is_empty());
        state.sidebar_preferences.hive = vec![
            serde_json::from_value(serde_json::json!({
                "sessionId": "bug", "species": "ant", "createdAt": Utc::now(),
            }))
            .unwrap(),
        ];
        assert_eq!(needs_you_order(&state), ["bug"]);
        state.sidebar_preferences.hive_needs.clear();
        assert!(needs_you_order(&state).is_empty());
    }
}
