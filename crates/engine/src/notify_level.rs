//! Sessions' notification levels (IM15, docs/design/inbox.md) applied to the
//! engine's desktop banners. The levels are synced `notify:<chatId>` rows,
//! published with the sidebar preferences; [`rings`] is the one rule the
//! banners here and the app's sounds both follow: "Needs you only" lets a
//! question or a failure through, "Muted" nothing, and a side chat or child
//! session uses the stricter of its own level and its ancestors'.
//!
//! Phones are not covered: their push notifications are decided on the edge
//! (`edge/src/push-notify.ts`), which doesn't read these rows yet.

use halterio_proto::Chat;
use halterio_proto::notify_level::{SessionNotifyLevel, effective_level};

use crate::desktop_notify::Ping;

/// Where the notifier reads the current levels when a banner is due.
pub(crate) type LevelSource = Box<dyn Fn() -> Vec<SessionNotifyLevel> + Send>;

/// No levels: every session rings for all activity.
pub(crate) fn none() -> LevelSource {
    Box::new(Vec::new)
}

/// The levels as the workspace publishes them, read fresh each time.
pub(crate) fn from_workspace(workspace: &crate::workspace_host::WorkspaceHost) -> LevelSource {
    let preferences = workspace.watch_sidebar_preferences();
    Box::new(move || preferences.borrow().notify_levels.clone())
}

/// Whether `ping` on `chat_id` may ring at its level.
pub fn rings(chats: &[Chat], levels: &[SessionNotifyLevel], chat_id: &str, ping: Ping) -> bool {
    effective_level(chats, levels, chat_id).allows(ping != Ping::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::notify_level::NotifyLevel;

    fn chat(id: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "mac", "archived": false,
            "createdAt": chrono::Utc::now(), "parentChatId": parent,
        }))
        .unwrap()
    }

    fn level(id: &str, level: NotifyLevel) -> SessionNotifyLevel {
        SessionNotifyLevel {
            session_id: id.into(),
            level,
        }
    }

    #[test]
    fn which_events_ring_at_each_level() {
        let chats = [chat("a", None)];
        let cases = [
            (NotifyLevel::All, [true, true, true]),
            (NotifyLevel::NeedsYou, [false, true, true]),
            (NotifyLevel::Muted, [false, false, false]),
        ];
        for (set, expected) in cases {
            let levels = [level("a", set)];
            let got = [Ping::Done, Ping::Request, Ping::Attention]
                .map(|ping| rings(&chats, &levels, "a", ping));
            assert_eq!(got, expected, "{set:?}");
        }
        // Without a row, a session rings for everything.
        assert!(rings(&chats, &[], "a", Ping::Done));
    }

    #[test]
    fn a_quiet_parent_quiets_its_side_chats() {
        let chats = [chat("parent", None), chat("side", Some("parent"))];
        let levels = [level("parent", NotifyLevel::Muted)];
        assert!(!rings(&chats, &levels, "side", Ping::Request));
        let levels = [level("parent", NotifyLevel::NeedsYou)];
        assert!(rings(&chats, &levels, "side", Ping::Request));
        assert!(!rings(&chats, &levels, "side", Ping::Done));
        // The child's own level can only make it quieter.
        let levels = [
            level("parent", NotifyLevel::NeedsYou),
            level("side", NotifyLevel::Muted),
        ];
        assert!(!rings(&chats, &levels, "side", Ping::Attention));
        assert!(rings(&chats, &levels, "parent", Ping::Attention));
    }

    #[tokio::test]
    async fn a_bulk_change_reaches_the_sidebar_preferences() {
        use halterio_rpc::{RpcService as _, methods};
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            halterio_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        for id in ["c1", "c2"] {
            rpc.handle(
                methods::MUTATE,
                serde_json::json!({"op":"createChat", "chatId":id, "deviceId":core.device_id,
                    "config":{"harness":"codex","sandbox":"workspace-write"}}),
            )
            .await
            .unwrap();
        }
        let source = from_workspace(&core.workspace);
        let set = |ids: &[&str], level: &str| serde_json::json!({"op":"setChatNotifyLevel", "chatIds": ids, "level": level});
        rpc.handle(methods::MUTATE, set(&["c1", "c2"], "muted"))
            .await
            .unwrap();
        let levels = core.workspace.sidebar_preferences_snapshot().notify_levels;
        assert_eq!(levels.len(), 2);
        assert!(levels.iter().all(|l| l.level == NotifyLevel::Muted));
        assert_eq!(source(), levels);

        // Back to all activity drops it from the list.
        rpc.handle(methods::MUTATE, set(&["c2"], "all"))
            .await
            .unwrap();
        assert_eq!(
            core.workspace.sidebar_preferences_snapshot().notify_levels,
            [level("c1", NotifyLevel::Muted)]
        );
        // An unknown session refuses the whole change.
        assert!(
            rpc.handle(methods::MUTATE, set(&["c2", "gone"], "muted"))
                .await
                .is_err()
        );
        assert_eq!(source().len(), 1);
        core.sessions.shutdown().await;
    }
}
