//! The idle sweep in a real engine (docs/design/inbox.md, T4): it starts with
//! the engine and answers the setting at once. The rules are tested in
//! `session_idle.rs`.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;

#[tokio::test]
async fn changing_the_period_settles_the_sessions_past_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let workspace = &core.workspace;
    workspace.set_settle_idle_days(7).unwrap();
    let old = (Utc::now() - chrono::Duration::days(5)).timestamp_millis();
    for id in ["old", "recent"] {
        workspace
            .create_chat(id, None, Some(&core.device_id), None, Some("/tmp".into()))
            .unwrap();
    }
    workspace
        .set_chat_activity("old", Some(old), Some(old))
        .unwrap();
    workspace
        .mark_chat_seen("old", Utc::now() - chrono::Duration::days(5))
        .unwrap();
    workspace
        .watch_chats()
        .wait_for(|chats| {
            chats.iter().any(|chat| {
                chat.id == "old" && !chat.unseen() && chat.created_at.timestamp_millis() == old
            })
        })
        .await
        .unwrap();
    // A longer period spares it; a shorter one takes it, without waiting for
    // the next tick.
    workspace.set_settle_idle_days(14).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!workspace.chat("old").unwrap().unwrap().archived);

    workspace.set_settle_idle_days(3).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !workspace.chat("old").unwrap().unwrap().archived {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the sweep didn't answer"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!workspace.chat("recent").unwrap().unwrap().archived);
    core.shutdown().await;
}
