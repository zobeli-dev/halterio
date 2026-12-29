//! Settles sessions nobody has touched for the days the account chose
//! (docs/design/inbox.md, T4).
//!
//! Only the device hosting a session settles it, so this happens once per
//! account. Nothing happens before the replica has heard the account: a pin or
//! a reopen from another device could still be on its way.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_proto::settle::last_touched;
use halterio_proto::view::{AttentionGroup, display_status};
use halterio_proto::hive::HiveBug;
use halterio_proto::{Chat, Session, SidebarPreferencesState};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::workspace_host::WorkspaceHost;

/// The periods are days long, so a few minutes late doesn't matter.
const SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// The sessions `device_id` should settle now. Only what the sidebar calls
/// Recent qualifies: one that needs the person or is running stays where they
/// can see it, however old. A side chat or worker keeps its parent awake, since
/// the person can be working there. A bug in the Hive never settles: it is a
/// long-lived teammate whose memory is its home, and the next message, timer or
/// crew report should find it where it was ([`settled_bugs`] brings back one
/// that settled before this rule).
fn idle_sessions<'a>(
    chats: &'a [Chat],
    sessions: &[Session],
    preferences: &SidebarPreferencesState,
    hive: &[HiveBug],
    device_id: &str,
    now: DateTime<Utc>,
) -> Vec<&'a str> {
    let mut touched: HashMap<&str, DateTime<Utc>> = HashMap::new();
    for chat in chats {
        let session = chat.parent_chat_id.as_deref().unwrap_or(&chat.id);
        let at = last_touched(chat, &preferences.snoozes);
        touched
            .entry(session)
            .and_modify(|latest| *latest = at.max(*latest))
            .or_insert(at);
    }
    chats
        .iter()
        .filter(|chat| chat.device_id == device_id && !chat.archived && chat.is_top_level())
        .filter(|chat| !preferences.keeps_open(&chat.id, now))
        .filter(|chat| halterio_proto::hive::bug(hive, &chat.id).is_none())
        .filter(|chat| {
            touched
                .get(chat.id.as_str())
                .is_some_and(|at| preferences.settle.idle_long_enough(*at, now))
        })
        .filter(|chat| {
            let live = sessions.iter().find(|session| session.chat_id == chat.id);
            // A limit stopped it: the work isn't over, however long the wait.
            let waiting = live
                .and_then(|session| session.last_turn_outcome)
                .is_some_and(|outcome| outcome.limit.is_some());
            !waiting
                && AttentionGroup::of(display_status(chat, live, now)) == AttentionGroup::Recent
        })
        .map(|chat| chat.id.as_str())
        .collect()
}

/// The bugs in the Hive hosted on `device_id` whose sessions are settled: a
/// bug doesn't settle, so the sweep reopens them. One settled by an older
/// build's sweep, by another device that doesn't know the rule, or before it
/// joined the Hive comes back to the Hive.
fn settled_bugs<'a>(chats: &'a [Chat], hive: &[HiveBug], device_id: &str) -> Vec<&'a str> {
    chats
        .iter()
        .filter(|chat| chat.device_id == device_id && chat.archived && chat.is_top_level())
        .filter(|chat| halterio_proto::hive::bug(hive, &chat.id).is_some())
        .map(|chat| chat.id.as_str())
        .collect()
}

#[derive(Clone)]
pub struct SessionIdle {
    workspace: WorkspaceHost,
    /// The sessions' live status.
    sessions: watch::Receiver<Vec<Session>>,
    shutdown: CancellationToken,
}

impl SessionIdle {
    pub fn start(
        workspace: WorkspaceHost,
        sessions: watch::Receiver<Vec<Session>>,
        device_id: &str,
    ) -> Self {
        let service = Self {
            workspace,
            sessions,
            shutdown: CancellationToken::new(),
        };
        tokio::spawn(service.clone().sweep(device_id.to_owned()));
        service
    }

    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    async fn sweep(self, device_id: String) {
        let mut preferences = self.workspace.watch_sidebar_preferences();
        let mut tick = tokio::time::interval(SWEEP_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                _ = tick.tick() => {}
                // A shorter period applies at once, not on the next tick.
                changed = preferences.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            self.sweep_once(&device_id, Utc::now());
        }
    }

    fn sweep_once(&self, device_id: &str, now: DateTime<Utc>) {
        if !self.workspace.in_sync() {
            return;
        }
        let preferences = self.workspace.sidebar_preferences_snapshot();
        let chats = self.workspace.watch_chats().borrow().clone();
        let sessions = self.sessions.borrow().clone();
        let hive = self.workspace.hive_bugs();
        for id in idle_sessions(&chats, &sessions, &preferences, &hive, device_id, now) {
            if let Err(error) = self.workspace.set_chat_archived(id, true) {
                tracing::warn!(chat = %id, %error, "settling an idle session failed");
            }
        }
        for id in settled_bugs(&chats, &hive, device_id) {
            tracing::info!(chat = %id, "a bug in the Hive was settled; reopening it");
            if let Err(error) = self.workspace.set_chat_archived(id, false) {
                tracing::warn!(chat = %id, %error, "reopening a settled bug failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as Days;
    use halterio_proto::SessionStatus;
    use halterio_proto::snooze::SidebarSnooze;

    const DEVICE: &str = "d";

    fn chat(id: &str, last_message_days_ago: i64) -> Chat {
        let touched = Utc::now() - Days::days(last_message_days_ago);
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": DEVICE, "title": "t", "archived": false,
            "createdAt": touched - Days::days(1),
            "lastMessageAt": touched, "lastSeenAt": touched,
        }))
        .unwrap()
    }

    fn live(chat_id: &str, status: SessionStatus) -> Session {
        Session {
            last_turn_outcome: None,
            terminal_activity: None,
            last_completed_turn: None,
            chat_id: chat_id.into(),
            device_id: DEVICE.into(),
            status,
            started_at: None,
            updated_at: Utc::now(),
            running_subagents: 0,
            open_dialogs: Vec::new(),
        }
    }

    fn settled(
        chats: &[Chat],
        sessions: &[Session],
        state: &SidebarPreferencesState,
    ) -> Vec<String> {
        idle_sessions(chats, sessions, state, &[], DEVICE, Utc::now())
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn a_session_settles_once_its_period_runs_out() {
        let chats = [chat("fresh", 2), chat("old", 4)];
        let mut state = SidebarPreferencesState::default();
        assert_eq!(settled(&chats, &[], &state), ["old"]);
        state.settle.idle_days = 14;
        assert!(settled(&chats, &[], &state).is_empty());
        state.settle.idle_days = 1;
        assert_eq!(settled(&chats, &[], &state), ["fresh", "old"]);
        state.settle.idle_days = 0;
        assert!(settled(&chats, &[], &state).is_empty());
    }

    #[test]
    fn pinned_and_snoozed_sessions_are_left_alone() {
        let chats = [chat("a", 30)];
        let mut state = SidebarPreferencesState {
            pinned_session_ids: vec!["a".into()],
            ..Default::default()
        };
        assert!(settled(&chats, &[], &state).is_empty());
        state.pinned_session_ids.clear();

        let days_ago = |days| (Utc::now() - Days::days(days)).timestamp_millis();
        state.snoozes = vec![SidebarSnooze {
            session_id: "a".into(),
            until_ms: days_ago(-1),
        }];
        assert!(settled(&chats, &[], &state).is_empty());

        // Back from a snooze: it gets its period again, or it'd settle the
        // moment it came back.
        state.snoozes[0].until_ms = days_ago(1);
        assert!(settled(&chats, &[], &state).is_empty());
        state.snoozes[0].until_ms = days_ago(4);
        assert_eq!(settled(&chats, &[], &state), ["a"]);
    }

    fn bug_row(id: &str, paused: bool, held: u32) -> HiveBug {
        serde_json::from_value(serde_json::json!({
            "sessionId": id, "species": "bee", "createdAt": Utc::now(),
            "paused": paused, "held": held,
        }))
        .unwrap()
    }

    #[test]
    fn a_bug_in_the_hive_never_settles() {
        let state = SidebarPreferencesState::default();
        let chats = [chat("bug", 30), chat("other", 30)];
        let settle = |hive: &[HiveBug]| -> Vec<String> {
            idle_sessions(&chats, &[], &state, hive, DEVICE, Utc::now())
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        // Running, paused or holding something: a month idle, it stays.
        assert_eq!(settle(&[bug_row("bug", false, 0)]), ["other"]);
        assert_eq!(settle(&[bug_row("bug", true, 0)]), ["other"]);
        assert_eq!(settle(&[bug_row("bug", false, 2)]), ["other"]);
        // Out of the Hive, it is a session like any other.
        assert_eq!(settle(&[]), ["bug", "other"]);
    }

    #[test]
    fn a_settled_bug_on_this_device_is_reopened() {
        let mut bug = chat("bug", 30);
        bug.archived = true;
        let mut elsewhere = chat("far", 30);
        elsewhere.archived = true;
        elsewhere.device_id = "other-device".into();
        let mut plain = chat("plain", 30);
        plain.archived = true;
        let open = chat("open", 30);
        let hive = [
            bug_row("bug", false, 0),
            bug_row("far", false, 0),
            bug_row("open", false, 0),
        ];
        let chats = [bug, elsewhere, plain, open];
        // Only its host reopens it; a settled session out of the Hive stays settled.
        assert_eq!(settled_bugs(&chats, &hive, DEVICE), ["bug"]);
        assert!(settled_bugs(&chats, &[], DEVICE).is_empty());
    }

    #[test]
    fn a_session_that_needs_the_person_or_is_running_stays() {
        let state = SidebarPreferencesState::default();
        for status in [SessionStatus::Working, SessionStatus::AwaitingInput] {
            let chats = [chat("a", 30)];
            assert!(settled(&chats, &[live("a", status)], &state).is_empty());
        }

        // Finished and not looked at yet.
        let mut unread = chat("a", 30);
        unread.last_seen_at = Some(Utc::now() - Days::days(31));
        assert!(settled(&[unread.clone()], &[], &state).is_empty());
        let errored = live("a", SessionStatus::Errored);
        assert!(settled(&[unread.clone()], &[errored], &state).is_empty());

        // A crashed run's status goes stale; it doesn't hold the session.
        let mut stale = live("a", SessionStatus::Working);
        stale.updated_at = Utc::now() - Days::hours(1);
        assert_eq!(settled(&[chat("a", 30)], &[stale], &state), ["a"]);
    }

    #[test]
    fn a_session_waiting_on_a_limit_stays_however_long_the_wait() {
        use halterio_proto::NativeTurnOutcome;
        use halterio_proto::limit_resume::{LimitWait, LimitWaitState};
        let state = SidebarPreferencesState::default();
        let chats = [chat("a", 30)];
        let mut row = live("a", SessionStatus::Errored);
        row.last_turn_outcome = Some(NativeTurnOutcome {
            status: halterio_proto::DoneStatus::Errored,
            finished_at: Utc::now() - Days::days(30),
            limit: Some(LimitWait {
                resets_at: Some(Utc::now() + Days::days(2)),
                state: LimitWaitState::Waiting,
            }),
            retry: None,
        });
        assert!(settled(&chats, std::slice::from_ref(&row), &state).is_empty());

        row.last_turn_outcome.as_mut().unwrap().limit = None;
        assert_eq!(settled(&chats, &[row], &state), ["a"]);
    }

    #[test]
    fn only_this_devices_open_top_level_sessions_settle() {
        let state = SidebarPreferencesState::default();
        let mut elsewhere = chat("elsewhere", 30);
        elsewhere.device_id = "other".into();
        let mut archived = chat("archived", 30);
        archived.archived = true;
        let mut worker = chat("worker", 30);
        worker.parent_chat_id = Some("gone".into());
        let voice = chat(
            &format!("{}x", halterio_proto::voice::ORCHESTRATOR_CHAT_PREFIX),
            30,
        );
        assert!(settled(&[elsewhere, archived, worker, voice], &[], &state).is_empty());
    }

    #[test]
    fn a_side_chat_in_use_keeps_its_session_awake() {
        let state = SidebarPreferencesState::default();
        let mut side = chat("side", 1);
        side.parent_chat_id = Some("a".into());
        assert!(settled(&[chat("a", 30), side.clone()], &[], &state).is_empty());
        side.last_message_at = Some(Utc::now() - Days::days(10));
        side.last_seen_at = side.last_message_at;
        side.created_at = Utc::now() - Days::days(10);
        assert_eq!(settled(&[chat("a", 30), side], &[], &state), ["a"]);
    }

    /// A service over a real registry with no sweep running, and an old `c`.
    fn service(dir: &std::path::Path) -> SessionIdle {
        let workspace = WorkspaceHost::open(
            std::sync::Arc::new(halterio_sync::DocsStore::open(dir).unwrap()),
            crate::workspace_host::WorkspaceHostConfig {
                device_id: DEVICE.into(),
                device_name: "Test device".into(),
                platform: "macos".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        workspace
            .create_chat("c", None, Some(DEVICE), None, Some("/tmp".into()))
            .unwrap();
        let (_, sessions) = watch::channel(Vec::new());
        SessionIdle {
            workspace,
            sessions,
            shutdown: CancellationToken::new(),
        }
    }

    /// `c` as the sweep sees it `days` from now, and whether it settled.
    async fn sweep_in(service: &SessionIdle, days: i64) -> bool {
        // The chats watch publishes a moment after a write.
        let current = service.workspace.chat("c").unwrap().unwrap();
        let mut chats = service.workspace.watch_chats();
        chats
            .wait_for(|chats| *chats == [current.clone()])
            .await
            .unwrap();
        service.sweep_once(DEVICE, Utc::now() + Days::days(days));
        service.workspace.chat("c").unwrap().unwrap().archived
    }

    #[tokio::test]
    async fn a_session_reopened_by_hand_gets_its_period_again() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path());
        assert!(!sweep_in(&service, 2).await);
        assert!(sweep_in(&service, 4).await);

        service.workspace.set_chat_archived("c", false).unwrap();
        assert!(!sweep_in(&service, 2).await);
        assert!(sweep_in(&service, 4).await);
    }

    #[tokio::test]
    async fn reopening_keeps_an_unread_session_unread() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path());
        let at = Utc::now().timestamp_millis() + 1000;
        service
            .workspace
            .set_chat_activity("c", Some(at), None)
            .unwrap();
        service.workspace.set_chat_archived("c", true).unwrap();
        service.workspace.set_chat_archived("c", false).unwrap();
        assert!(service.workspace.chat("c").unwrap().unwrap().unseen());
    }

    #[tokio::test]
    async fn waking_a_session_by_hand_gets_it_its_period_again() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path());
        let far = (Utc::now() + Days::days(30)).timestamp_millis();
        service.workspace.set_chat_snooze("c", Some(far)).unwrap();
        assert!(!sweep_in(&service, 4).await);

        let seen_before = service.workspace.chat("c").unwrap().unwrap().last_seen_at;
        service.workspace.set_chat_snooze("c", None).unwrap();
        let seen = service.workspace.chat("c").unwrap().unwrap().last_seen_at;
        assert!(seen > seen_before, "{seen:?}");
    }
}
