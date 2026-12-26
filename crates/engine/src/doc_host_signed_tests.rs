//! The drain runs exactly the row it checked (review F1-8, F1-9).

use halterio_doc::commands::SessionCommandPayload;
use halterio_rpc::RpcService as _;
use serde_json::json;

use crate::HarnessRegistry;
use halterio_proto::HarnessId;

const CHAT: &str = "chat-verified";

fn prompt_of(payload: &SessionCommandPayload) -> Option<String> {
    match payload {
        SessionCommandPayload::Run { request, .. } => Some(request.prompt.clone()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_drain_runs_the_payload_it_verified() {
    let temp = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Codex,
        None,
    )
    .unwrap();
    let rpc = core.rpc_service();
    rpc.handle(
        halterio_rpc::methods::MUTATE,
        json!({"op": "createChat", "chatId": CHAT, "deviceId": core.device_id}),
    )
    .await
    .unwrap();
    let payload: SessionCommandPayload = serde_json::from_value(json!({
        "kind": "run", "messageId": "m1",
        "request": {"prompt": "genuine", "cwd": "~", "sandbox": "read-only"},
    }))
    .unwrap();
    let id = core.doc_host.queue_command(CHAT, payload).unwrap();
    let handle = core.doc_host.open(CHAT).unwrap();
    let sealed = handle.doc().command_body(&id).unwrap().unwrap();
    assert_eq!(sealed.seal.as_ref().map(|s| s.version()), Some(2), "this host seals v2");
    let entry = handle
        .doc()
        .read_commands()
        .unwrap()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap();

    // The drain's copy, read before a sync replaced the row's text: the
    // checked row is what runs.
    let mut stale = entry.clone();
    if let SessionCommandPayload::Run { request, .. } = &mut stale.payload {
        request.prompt = "forged".into();
    }
    stale.expires_at = Some(i64::MAX);
    assert_eq!(core.doc_host.refused_command(&handle, &mut stale, None), None);
    assert_eq!(prompt_of(&stale.payload).as_deref(), Some("genuine"));
    assert_eq!(stale.expires_at, entry.expires_at, "the signed expiry, not the stale one");

    // A copy of another kind than the signed row is refused outright.
    let mut other = entry.clone();
    other.payload = SessionCommandPayload::Interrupt {};
    let refused = core.doc_host.refused_command(&handle, &mut other, None).unwrap();
    assert!(refused.contains("changed while it was being checked"), "{refused}");
    core.sessions.shutdown().await;
}
