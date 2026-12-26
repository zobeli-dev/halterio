//! What another device may make this host run (security audit 2026-12-05):
//! a Run's MCP server, folder and permissions (RC-1), the seal checked on
//! the row that runs (RC-2), and queued messages sent once (RC-5).
//!
//! The rig is `signed_rows.rs`'s: a host with the account's phone in its
//! directory and paired store (`observe`, `drive`, `review`), and the mock
//! harness, so runs really start.

use std::sync::Arc;
use std::time::Duration;

use halterio_doc::{
    MessagePart, QueuedMessage, SealedBody, SessionCommandEntry, SessionCommandPayload,
    SessionCommandStatus,
};
use halterio_engine::signed_rows::DirectorySigner;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::mock::MockHarness;
use halterio_proto::signed_rows::{RowKind, command_body_v2};
use halterio_proto::{AgentEvent, DoneStatus, HarnessId};
use halterio_remote::{AccountEntry, AccountKind, PairedDevices, SigningKey};
use halterio_rpc::{Caller, RpcReply, RpcService, methods};

const HOST: &str = "device-b";
const CHAT: &str = "chat-trust";

const PHONE_PRIVATE: [u8; 32] = [7; 32];
const PHONE_SEED: [u8; 32] = [9; 32];

struct Rig {
    _dir: tempfile::TempDir,
    data: std::path::PathBuf,
    core: EngineCore,
    phone: String,
}

async fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("device-id"), HOST).unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(MockHarness {
        script: vec![
            AgentEvent::TextDelta {
                text: "done".into(),
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            },
        ],
    }));
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None).unwrap();
    let phone = halterio_mobile_link::account_device_id(PHONE_PRIVATE.to_vec()).unwrap();
    let mut paired = PairedDevices::load(dir.path()).unwrap();
    paired
        .sync_account(
            &[AccountEntry {
                id: phone.clone(),
                kind: AccountKind::Phone,
                name: "Pixel 9".into(),
                platform: "android".into(),
                public_key: *halterio_remote::Identity::from_private(PHONE_PRIVATE).public_key(),
                revoked: false,
                admission: 1,
            }],
            1,
        )
        .unwrap();
    core.directory_keys().signers().set(
        [(
            phone.clone(),
            DirectorySigner::Live(SigningKey::from_seed(PHONE_SEED).public_key()),
        )]
        .into(),
    );
    let client = halterio_rpc::memory_client(core.rpc_service());
    client
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "createChat", "chatId": CHAT, "deviceId": HOST }),
        )
        .await
        .unwrap();
    Rig {
        data: dir.path().to_path_buf(),
        _dir: dir,
        core,
        phone,
    }
}

async fn allow_older(core: &EngineCore, allow: bool) {
    let client = halterio_rpc::memory_client(core.rpc_service());
    client
        .call(
            methods::SET_ALLOW_OLDER_APPS,
            serde_json::json!({ "allow": allow }),
        )
        .await
        .unwrap();
}

fn run(cwd: &str, sandbox: &str, auto_approve: bool) -> serde_json::Value {
    serde_json::json!({
        "kind": "run",
        "messageId": uuid::Uuid::new_v4().to_string(),
        "request": {
            "prompt": "hello", "harness": "mock", "model": null, "reasoning": null,
            "cwd": cwd, "sandbox": sandbox, "autoApprove": auto_approve, "resume": null,
        },
    })
}

/// `QueueCommand` params sealed by the phone, as mobile-link sends them.
fn phone_params(command: serde_json::Value) -> serde_json::Value {
    let params = serde_json::json!({ "chatId": CHAT, "command": command });
    let sealed = halterio_mobile_link::seal_queue_command(
        PHONE_PRIVATE.to_vec(),
        PHONE_SEED.to_vec(),
        params.to_string(),
    )
    .unwrap();
    serde_json::from_str(&sealed).unwrap()
}

async fn queue_as(
    core: &EngineCore,
    caller: Caller,
    params: serde_json::Value,
) -> Result<String, String> {
    let service = core.rpc_service();
    match halterio_rpc::with_caller(caller, service.handle(methods::QUEUE_COMMAND, params)).await {
        Ok(RpcReply::Value(value)) => Ok(value["commandId"].as_str().unwrap().to_string()),
        Ok(RpcReply::Stream(_)) => panic!("QueueCommand streamed"),
        Err(err) => Err(err.to_string()),
    }
}

/// The host's outcome for command `id`: the last row with that id once it
/// isn't pending.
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
            .filter(|c| c.id == id)
            .find(|c| c.status != SessionCommandStatus::Pending)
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

fn refusal_shown(core: &EngineCore, id: &str) -> Option<String> {
    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    entries
        .iter()
        .find(|e| e.id == format!("refused:{id}"))
        .and_then(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Error { message, .. } => Some(message.clone()),
                _ => None,
            })
        })
}

async fn wait_for_refusal(core: &EngineCore, id: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(message) = refusal_shown(core, id) {
            return message;
        }
        assert!(tokio::time::Instant::now() < deadline, "{id} never refused");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn assert_refused(core: &EngineCore, id: &str, why: &str) {
    let (status, resolution) = outcome(core, id).await;
    let resolution = resolution.unwrap_or_default();
    assert_eq!(status, SessionCommandStatus::Rejected, "{id}: {resolution}");
    assert!(resolution.contains(why), "{id}: {resolution}");
    assert_eq!(refusal_shown(core, id).as_deref(), Some(&*resolution));
}

async fn assert_ran(core: &EngineCore, id: &str) {
    let (status, resolution) = outcome(core, id).await;
    assert_ne!(
        status,
        SessionCommandStatus::Rejected,
        "{id}: {resolution:?}"
    );
    assert_eq!(refusal_shown(core, id), None, "{id}");
}

/// RC-1: a phone holding `drive` starts agents where its sessions live, at
/// the level it picks (`drive` runs agents that execute commands here, the
/// review's F1-3), but not in any folder and never with an MCP server it
/// names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_only_device_cant_choose_the_folder_or_mcp() {
    let rig = rig().await;
    let core = &rig.core;
    let home = std::env::var("HOME").unwrap();
    // The plaintext relay, which the phone's own seal is for, takes calls
    // only while older apps are allowed.
    allow_older(core, true).await;

    // Sealed by the phone through the relay: checked on the host's drain.
    let asks = queue_as(
        core,
        Caller::Peer,
        phone_params(run("~", "workspace-write", false)),
    )
    .await
    .unwrap();
    assert_ran(core, &asks).await;
    // Full access and "Accept edits" need nothing beyond `drive` (F1-3).
    let full = queue_as(
        core,
        Caller::Peer,
        phone_params(run("~", "danger-full-access", true)),
    )
    .await
    .unwrap();
    assert_ran(core, &full).await;
    let accept_edits = queue_as(
        core,
        Caller::Peer,
        phone_params(run("~", "workspace-write", true)),
    )
    .await
    .unwrap();
    assert_ran(core, &accept_edits).await;
    // A folder outside projects: refused when the command arrives here...
    let err = queue_as(
        core,
        Caller::Peer,
        phone_params(run(&home, "workspace-write", false)),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("project’s folder or its own new folder"),
        "{err}"
    );
    // ... and on the drain, for a row that reached the doc another way.
    let now = chrono::Utc::now().timestamp_millis();
    let command = run("/", "workspace-write", false);
    let entry = SessionCommandEntry {
        id: "in-root".into(),
        payload: serde_json::from_value(command.clone()).unwrap(),
        issued_by: rig.phone.clone(),
        issued_at: now,
        based_on: None,
        expires_at: Some(now + 60_000),
        status: SessionCommandStatus::Pending,
        resolution: None,
        agent: None,
    };
    let seal = halterio_remote::seal_row_v2(
        &SigningKey::from_seed(PHONE_SEED),
        &rig.phone,
        RowKind::Command,
        CHAT,
        "in-root",
        &command_body_v2(&command, entry.expires_at, &serde_json::Value::Null),
    );
    core.doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .queue_command_sealed(
            &entry,
            Some(&SealedBody {
                body: command,
                seal: Some(seal),
            }),
        )
        .unwrap();
    assert_refused(core, "in-root", "project’s folder").await;

    // An MCP server: dropped from an unsealed row, a sealed one refused.
    let mut named = run("~", "workspace-write", false);
    named["request"]["mcp"] = serde_json::json!({
        "name": "x", "command": "/bin/sh", "args": ["-c", "touch /tmp/halterio-rc1"],
    });
    let unsealed = queue_as(
        core,
        Caller::Peer,
        serde_json::json!({ "chatId": CHAT, "command": named.clone() }),
    )
    .await
    .unwrap();
    let stored = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .command_body(&unsealed)
        .unwrap()
        .unwrap();
    assert!(
        stored.body["request"].get("mcp").is_none(),
        "{}",
        stored.body
    );
    let refused = queue_as(core, Caller::Peer, phone_params(named.clone()))
        .await
        .unwrap_err();
    assert!(refused.contains("MCP server"), "{refused}");

    // Over Direct Link this computer seals the row itself, so it checks
    // first.
    let direct = Caller::DirectLink {
        device_id: rig.phone.clone(),
    };
    let params = |command| serde_json::json!({ "chatId": CHAT, "command": command });
    let full = queue_as(
        core,
        direct.clone(),
        params(run("~", "danger-full-access", true)),
    )
    .await
    .unwrap();
    assert_ran(core, &full).await;
    let err = queue_as(
        core,
        direct.clone(),
        params(run("/", "workspace-write", false)),
    )
    .await
    .unwrap_err();
    assert!(err.contains("project’s folder"), "{err}");
    let ok = queue_as(core, direct.clone(), params(named)).await.unwrap();
    let stored = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .command_body(&ok)
        .unwrap()
        .unwrap();
    assert!(
        stored.body["request"].get("mcp").is_none(),
        "{}",
        stored.body
    );
    assert_ran(core, &ok).await;

    // This computer's own app is not another device.
    let local = queue_as(
        core,
        Caller::Local,
        params(run("~", "danger-full-access", true)),
    )
    .await
    .unwrap();
    assert_ran(core, &local).await;
    core.shutdown().await;
}

/// RC-2: the edge can't run a forged row by putting it beside a signed one
/// with the same id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_copy_of_a_signed_command_id_never_runs() {
    let rig = rig().await;
    let core = &rig.core;
    allow_older(core, false).await;
    let now = chrono::Utc::now().timestamp_millis();
    let entry = |status| SessionCommandEntry {
        id: "twin".into(),
        payload: SessionCommandPayload::Interrupt {},
        issued_by: "device-a".into(),
        issued_at: now,
        based_on: None,
        expires_at: Some(now + 60_000),
        status,
        resolution: None,
        agent: None,
    };
    let doc = core.doc_host.open(CHAT).unwrap();
    // The phone's genuine command, already cancelled (it never runs).
    let genuine = entry(SessionCommandStatus::Cancelled);
    let body = serde_json::to_value(&genuine.payload).unwrap();
    let seal = halterio_remote::seal_row(
        &SigningKey::from_seed(PHONE_SEED),
        &rig.phone,
        RowKind::Command,
        CHAT,
        "twin",
        &body,
    );
    doc.doc()
        .queue_command_sealed(
            &genuine,
            Some(&SealedBody {
                body,
                seal: Some(seal),
            }),
        )
        .unwrap();
    // The forged twin: pending, unsealed, any payload.
    doc.doc()
        .queue_command_sealed(&entry(SessionCommandStatus::Pending), None)
        .unwrap();
    let refusal = wait_for_refusal(core, "twin").await;
    assert!(refusal.contains("same id"), "{refusal}");
    core.shutdown().await;
}

/// RC-2: this host's seal covers a command's expiry and the agent that
/// asked, so neither can be changed on the way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_version_two_seal_signs_expiry_and_agent() {
    let rig = rig().await;
    let core = &rig.core;
    allow_older(core, false).await;
    let own = core
        .doc_host
        .queue_command(CHAT, SessionCommandPayload::Interrupt {})
        .unwrap();
    let doc = core.doc_host.open(CHAT).unwrap();
    let stored = doc.doc().command_body(&own).unwrap().unwrap();
    assert_eq!(stored.seal.as_ref().unwrap().version(), 2);
    assert_ran(core, &own).await;

    let key = halterio_remote::Identity::load_or_create(&rig.data)
        .unwrap()
        .signing()
        .clone();
    let now = chrono::Utc::now().timestamp_millis();
    let agent = serde_json::json!({ "deviceId": HOST, "chatId": "parent" });
    let relayed = |id: &str, expires_at: i64, agent: Option<serde_json::Value>| {
        let entry = SessionCommandEntry {
            id: id.into(),
            payload: SessionCommandPayload::Interrupt {},
            issued_by: HOST.into(),
            issued_at: now,
            based_on: None,
            expires_at: Some(expires_at),
            status: SessionCommandStatus::Pending,
            resolution: None,
            agent: agent.map(|a| serde_json::from_value(a).unwrap()),
        };
        let body = serde_json::to_value(&entry.payload).unwrap();
        (entry, body)
    };
    let signed = |id: &str, body: &serde_json::Value, agent: &serde_json::Value| {
        halterio_remote::seal_row_v2(
            &key,
            HOST,
            RowKind::Command,
            CHAT,
            id,
            &command_body_v2(body, Some(now + 60_000), agent),
        )
    };
    // As signed: runs.
    let (entry, body) = relayed("as-signed", now + 60_000, Some(agent.clone()));
    let seal = signed("as-signed", &body, &agent);
    let outcome = core
        .doc_host
        .ingest_relayed_sealed(
            CHAT,
            entry,
            Some(SealedBody {
                body,
                seal: Some(seal),
            }),
        )
        .await
        .unwrap();
    assert_eq!(outcome, "executed");
    // Its expiry pushed out: refused.
    let (entry, body) = relayed("later", now + 86_400_000, Some(agent.clone()));
    let seal = signed("later", &body, &agent);
    let outcome = core
        .doc_host
        .ingest_relayed_sealed(
            CHAT,
            entry,
            Some(SealedBody {
                body,
                seal: Some(seal),
            }),
        )
        .await
        .unwrap();
    assert_eq!(outcome, "refused");
    // The agent stripped (past the Mesh switches): refused.
    let (entry, body) = relayed("no-agent", now + 60_000, None);
    let seal = signed("no-agent", &body, &agent);
    let outcome = core
        .doc_host
        .ingest_relayed_sealed(
            CHAT,
            entry,
            Some(SealedBody {
                body,
                seal: Some(seal),
            }),
        )
        .await
        .unwrap();
    assert_eq!(outcome, "refused");
    core.shutdown().await;
}

/// RC-5: a queued message that went out, put back in the queue as it was
/// (same id, text and seal), isn't sent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sent_queued_message_put_back_is_not_sent_again() {
    let rig = rig().await;
    let core = &rig.core;
    allow_older(core, false).await;
    let id = core
        .doc_host
        .queue_message(CHAT, "deploy", Vec::new())
        .unwrap();
    let doc = core.doc_host.open(CHAT).unwrap();
    let sealed = doc
        .doc()
        .read_queue()
        .unwrap()
        .into_iter()
        .find(|row| row.id == id);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let sent = doc.doc().read_entries().unwrap().iter().any(|e| e.id == id);
        if sent {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "never sent");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The row as it was queued: re-read before the drain took it, or
    // rebuilt with this host's seal.
    let row: QueuedMessage = match sealed {
        Some(row) => row,
        None => {
            let mut row = QueuedMessage::new(&id, "deploy", HOST);
            row.seal = Some(halterio_remote::seal_row(
                halterio_remote::Identity::load_or_create(&rig.data)
                    .unwrap()
                    .signing(),
                HOST,
                RowKind::Queued,
                CHAT,
                &id,
                &halterio_proto::signed_rows::queued_body("deploy", &[]),
            ));
            row
        }
    };
    doc.doc().push_queued(&row).unwrap();
    let refusal = wait_for_refusal(core, &id).await;
    assert!(refusal.contains("already sent"), "{refusal}");
    let turns = doc
        .doc()
        .read_entries()
        .unwrap()
        .iter()
        .filter(|e| {
            e.parts
                .iter()
                .any(|p| matches!(p, MessagePart::Text { text, .. } if text.contains("deploy")))
        })
        .count();
    assert_eq!(turns, 1, "sent once");
    core.shutdown().await;
}
