//! Mesh M3 (docs/design/mesh.md): a host refuses a prompt that another
//! device's agent queued into its chat once the person turned off "Take work
//! from agents on other devices", even when the command arrives over chat
//! sync rather than through an engine that checked first.

#[path = "support/older_apps.rs"]
mod older_apps;

use std::time::Duration;

use halterio_doc::{SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_proto::mesh::AgentOrigin;
use halterio_rpc::methods;

const CHAT: &str = "chat-mesh";

fn steer(id: &str, agent: Option<&str>) -> SessionCommandEntry {
    let now = chrono::Utc::now().timestamp_millis();
    SessionCommandEntry {
        id: id.into(),
        payload: SessionCommandPayload::Steer {
            prompt: "take this on".into(),
            message_id: Some(format!("msg-{id}")),
        },
        issued_by: "device-a".into(),
        issued_at: now,
        based_on: None,
        expires_at: Some(now + 60_000),
        status: SessionCommandStatus::Pending,
        resolution: None,
        agent: agent.map(|device| AgentOrigin {
            device_id: device.into(),
            chat_id: Some("chat-agent".into()),
        }),
    }
}

/// The host's outcome for command `id`, once it has one.
async fn outcome(core: &EngineCore, id: &str) -> (SessionCommandStatus, Option<String>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let commands = core
            .doc_host
            .open(CHAT)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap();
        if let Some(c) = commands
            .iter()
            .find(|c| c.id == id && c.status != SessionCommandStatus::Pending)
        {
            return (c.status, c.resolution.clone());
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{id} never resolved"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_refuses_another_devices_agent_when_told_to() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("device-id"), "device-b").unwrap();
    // The other device's commands here are unsigned, as an app from before 0.10 writes them.
    older_apps::allow(dir.path());
    let core = EngineCore::assemble(
        dir.path(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());
    client
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "createChat", "chatId": CHAT, "deviceId": "device-b" }),
        )
        .await
        .unwrap();
    client
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "setMesh", "deviceId": "device-b", "takesWork": false }),
        )
        .await
        .unwrap();
    let doc = core.doc_host.open(CHAT).unwrap();

    // Another device's agent: refused, with the reason on the command.
    doc.doc()
        .queue_command(&steer("from-agent", Some("device-a")))
        .unwrap();
    let (status, resolution) = outcome(&core, "from-agent").await;
    assert_eq!(status, SessionCommandStatus::Rejected);
    assert!(
        resolution
            .as_deref()
            .is_some_and(|r| r.contains("doesn't take work from agents")),
        "{resolution:?}"
    );

    // A person on that device, and this device's own agent, are not Mesh's
    // business: whatever happens next, it isn't the Mesh refusal.
    for (id, agent) in [("from-person", None), ("own-agent", Some("device-b"))] {
        doc.doc().queue_command(&steer(id, agent)).unwrap();
        let (_, resolution) = outcome(&core, id).await;
        assert!(
            !resolution
                .as_deref()
                .is_some_and(|r| r.contains("take work from agents")),
            "{id}: {resolution:?}"
        );
    }
    core.shutdown().await;
}
