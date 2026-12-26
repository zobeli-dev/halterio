//! Recently deleted in a real engine (docs/design/inbox.md): deleting a
//! running session stops it and keeps it restorable, Restore brings the row
//! back, Delete now removes it for good. The rules (30 days, who removes it,
//! what an older app sees) are tested in `session_trash.rs` and
//! `halterio_doc::registry::trash`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::json;

use halterio_doc::SessionCommandPayload;
use halterio_engine::notify_hold::OpenSession;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel, SteeringMode,
};
use halterio_rpc::methods;

/// Starts a turn and works on it until the engine stops it.
struct Endless;

#[async_trait]
impl Harness for Endless {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Endless"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: "endless".into(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        };
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(8);
        let interrupt = controls.interrupt.clone();
        tokio::spawn(async move {
            let _ = tx.send(Ok(started)).await;
            interrupt.cancelled().await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_running_session_stops_and_comes_back_on_restore() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Endless));
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());
    let space = uuid::Uuid::new_v4().to_string();
    client
        .call(
            methods::MUTATE,
            json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
                "path": cwd.to_string_lossy()}),
        )
        .await
        .unwrap();
    let chat = uuid::Uuid::new_v4().to_string();
    client
        .call(
            methods::MUTATE,
            json!({"op": "createChat", "chatId": chat, "spaceId": space,
                "config": {"harness": "mock", "model": "mock-1", "reasoning": null,
                    "sandbox": "workspace-write"}}),
        )
        .await
        .unwrap();
    client
        .call(
            methods::MUTATE,
            json!({"op": "renameChat", "chatId": chat, "title": "Keep me"}),
        )
        .await
        .unwrap();
    let command = serde_json::to_value(SessionCommandPayload::Run {
        request: RunRequest {
            account: None,
            mcp: None,
            prompt: "Work".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: cwd.to_string_lossy().into_owned(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
        },
        message_id: uuid::Uuid::new_v4().to_string(),
    })
    .unwrap();
    client
        .call(
            methods::QUEUE_COMMAND,
            json!({"chatId": chat, "command": command}),
        )
        .await
        .unwrap();
    wait_until("the turn didn't start", || {
        core.sessions.turn_in_flight(&chat)
    })
    .await;

    // Delete: the run stops, the session leaves every list, and the trash
    // holds it.
    client
        .call(methods::MUTATE, json!({"op": "trashChat", "chatId": chat}))
        .await
        .unwrap();
    wait_until("deleting didn't stop the run", || {
        !core.sessions.turn_in_flight(&chat)
    })
    .await;
    assert!(core.workspace.chat(&chat).unwrap().is_none());
    let trash = core.workspace.trashed_sessions();
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].title.as_deref(), Some("Keep me"));
    assert_eq!(trash[0].deleted_by, core.device_id);
    let published = core.workspace.watch_sidebar_preferences();
    wait_until("the trash wasn't published", || {
        published
            .borrow()
            .trash
            .iter()
            .any(|row| row.session_id == chat)
    })
    .await;

    // Restore: the same session, title, project and all.
    client
        .call(
            methods::MUTATE,
            json!({"op": "restoreChat", "chatId": chat}),
        )
        .await
        .unwrap();
    let back = core.workspace.chat(&chat).unwrap().expect("restored");
    assert_eq!(back.title.as_deref(), Some("Keep me"));
    assert_eq!(back.space_id.as_deref(), Some(space.as_str()));
    assert!(core.workspace.trashed_sessions().is_empty());
    assert!(
        client
            .call(
                methods::MUTATE,
                json!({"op": "restoreChat", "chatId": chat})
            )
            .await
            .is_err(),
        "a second restore has nothing to bring back"
    );

    // Delete now: gone for good, and nothing left to restore.
    client
        .call(methods::MUTATE, json!({"op": "trashChat", "chatId": chat}))
        .await
        .unwrap();
    client
        .call(methods::MUTATE, json!({"op": "purgeChat", "chatId": chat}))
        .await
        .unwrap();
    assert!(core.workspace.trashed_sessions().is_empty());
    assert!(core.workspace.chat(&chat).unwrap().is_none());
    assert!(
        client
            .call(
                methods::MUTATE,
                json!({"op": "restoreChat", "chatId": chat})
            )
            .await
            .is_err()
    );
    core.shutdown().await;
}

#[tokio::test]
async fn empty_removes_everything_in_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());
    for id in ["a", "b", "kept"] {
        core.workspace
            .create_chat(id, None, Some(&core.device_id), None, Some("/tmp".into()))
            .unwrap();
    }
    for id in ["a", "b"] {
        client
            .call(methods::MUTATE, json!({"op": "trashChat", "chatId": id}))
            .await
            .unwrap();
    }
    assert_eq!(core.workspace.trashed_sessions().len(), 2);
    client
        .call(methods::MUTATE, json!({"op": "purgeChat"}))
        .await
        .unwrap();
    assert!(core.workspace.trashed_sessions().is_empty());
    let ids: Vec<String> = core
        .workspace
        .read_chats()
        .unwrap()
        .into_iter()
        .map(|chat| chat.id)
        .collect();
    assert_eq!(ids, ["kept"]);
    core.shutdown().await;
}

#[tokio::test]
async fn a_viewport_reports_the_session_open_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());
    let focus = |params: serde_json::Value| client.call(methods::SET_VIEWPORT_FOCUS, params);
    focus(json!({"viewportId": "w1", "focused": true, "openChatId": "a"}))
        .await
        .unwrap();
    assert_eq!(
        core.viewport_focus.focused(),
        [OpenSession::Chat("a".into())]
    );
    focus(json!({"viewportId": "w1", "focused": true, "openChatId": null}))
        .await
        .unwrap();
    assert_eq!(core.viewport_focus.focused(), [OpenSession::Nothing]);
    // An app from before this says nothing about it.
    focus(json!({"viewportId": "w1", "focused": true}))
        .await
        .unwrap();
    assert_eq!(core.viewport_focus.focused(), [OpenSession::Unknown]);
    focus(json!({"viewportId": "w1", "focused": false, "openChatId": "a"}))
        .await
        .unwrap();
    assert!(core.viewport_focus.focused().is_empty());
    core.shutdown().await;
}

#[tokio::test]
async fn removing_a_project_moves_its_sessions_to_recently_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());
    client
        .call(
            methods::MUTATE,
            json!({"op": "createSpace", "spaceId": "space", "deviceId": core.device_id,
                "path": folder.to_string_lossy()}),
        )
        .await
        .unwrap();
    for id in ["one", "two"] {
        client
            .call(
                methods::MUTATE,
                json!({"op": "createChat", "chatId": id, "spaceId": "space"}),
            )
            .await
            .unwrap();
    }
    client
        .call(methods::MUTATE, json!({"op": "deleteSpace", "spaceId": "space"}))
        .await
        .unwrap();
    assert!(core.workspace.read_spaces().unwrap().is_empty());
    assert!(core.workspace.read_chats().unwrap().is_empty());
    let mut trashed: Vec<String> = core
        .workspace
        .trashed_sessions()
        .into_iter()
        .map(|row| row.session_id)
        .collect();
    trashed.sort();
    assert_eq!(trashed, ["one", "two"], "both wait in Recently deleted");
    assert!(folder.exists(), "the folder stays");

    // Restored after its project went, a session has no project rather
    // than hiding under the removed one.
    client
        .call(methods::MUTATE, json!({"op": "restoreChat", "chatId": "one"}))
        .await
        .unwrap();
    let back = core.workspace.chat("one").unwrap().expect("restored");
    assert_eq!(back.space_id, None);

    // Undo: the project comes back first, then its sessions keep it.
    client
        .call(
            methods::MUTATE,
            json!({"op": "createSpace", "spaceId": "space", "deviceId": core.device_id,
                "path": folder.to_string_lossy()}),
        )
        .await
        .unwrap();
    client
        .call(methods::MUTATE, json!({"op": "restoreChat", "chatId": "two"}))
        .await
        .unwrap();
    let back = core.workspace.chat("two").unwrap().expect("restored");
    assert_eq!(back.space_id.as_deref(), Some("space"));
    assert_eq!(core.workspace.read_spaces().unwrap().len(), 1);
    core.shutdown().await;
}
