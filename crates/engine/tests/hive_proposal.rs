//! A bug proposes another bug (docs/design/hive.md §7) in a real engine:
//! `ProposeHiveBug` appends one card to the proposing bug's transcript and
//! makes nothing else (no session, no row, no turn); a session that isn't a
//! bug, a name a bug already has, and a fourth unanswered proposal are
//! refused with a sentence.

use std::sync::Arc;

use serde_json::json;

use halterio_doc::MessagePart;
use halterio_doc::hive_proposal::Proposal;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_rpc::methods;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bug_proposes_a_bug_and_nothing_is_made() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);
    let propose = |params: serde_json::Value| client.call(methods::PROPOSE_HIVE_BUG, params);

    let cwd = dir.path().join("web");
    std::fs::create_dir_all(&cwd).unwrap();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(
        json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
        "path": cwd.to_string_lossy()}),
    )
    .await
    .unwrap();
    let [bug, thread, plain] =
        std::array::from_fn::<String, 3, _>(|_| uuid::Uuid::new_v4().to_string());
    for (chat, title) in [
        (&bug, "Checkout"),
        (&thread, "Morning check"),
        (&plain, "Plain"),
    ] {
        mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space}))
            .await
            .unwrap();
        mutate(json!({"op": "renameChat", "chatId": chat, "title": title}))
            .await
            .unwrap();
    }
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveThread", "chatId": thread, "bugChatId": bug}))
        .await
        .unwrap();

    let chats_before = core.workspace.read_chats().unwrap().len();
    let entries = |chat: &str| {
        core.doc_host
            .open(chat)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
    };
    let refusal = |error: halterio_rpc::RpcError| error.to_string();

    // A session that isn't a bug: refused, nothing written.
    let refused = propose(json!({"chatId": plain, "name": "Release notes"}))
        .await
        .unwrap_err();
    assert!(
        refusal(refused).contains("Only a bug in the Hive can propose another bug."),
        "a plain session"
    );
    assert!(entries(&plain).is_empty());

    // The bug: one system entry with the card, the proposal as checked.
    let reply = propose(json!({"chatId": bug, "name": " Release notes ",
        "purpose": "Writes the release notes\nevery Friday", "species": "moth",
        "spaceIds": [space], "githubRepos": ["acme/site"]}))
    .await
    .unwrap();
    let entry_id = reply["entryId"].as_str().unwrap().to_owned();
    let found = entries(&bug);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, entry_id);
    assert_eq!(found[0].role, halterio_doc::MessageRole::System);
    assert!(matches!(
        found[0].parts[..],
        [MessagePart::HiveProposal { .. }]
    ));
    assert_eq!(
        Proposal::of(&found[0].parts[0]),
        Some(Proposal {
            name: "Release notes".into(),
            purpose: Some("Writes the release notes every Friday".into()),
            species: Some("moth".into()),
            space_ids: vec![space.clone()],
            github_repos: vec!["acme/site".into()],
        })
    );

    // A name a bug already has, whatever its case.
    let refused = propose(json!({"chatId": bug, "name": "checkout"}))
        .await
        .unwrap_err();
    assert!(
        refusal(refused).contains("There is already a bug named checkout in the Hive."),
        "a taken name"
    );
    let refused = propose(json!({"chatId": bug, "name": ""}))
        .await
        .unwrap_err();
    assert!(refusal(refused).contains("A bug’s name is 1 to 60 characters."));
    // A project's name, or an id this workspace doesn't have.
    let refused = propose(json!({"chatId": bug, "name": "Docs", "spaceIds": ["web"]}))
        .await
        .unwrap_err();
    assert!(
        refusal(refused).contains("“web” isn’t a project id"),
        "an unknown project"
    );
    assert_eq!(entries(&bug).len(), 1);

    // One of the bug's other conversations (H13) may propose too.
    propose(json!({"chatId": thread, "name": "Docs"}))
        .await
        .unwrap();
    assert_eq!(entries(&thread).len(), 1);

    // Three waiting on the person: a fourth is refused.
    propose(json!({"chatId": bug, "name": "Docs"}))
        .await
        .unwrap();
    propose(json!({"chatId": bug, "name": "Design"}))
        .await
        .unwrap();
    let refused = propose(json!({"chatId": bug, "name": "Billing"}))
        .await
        .unwrap_err();
    assert!(
        refusal(refused).contains("You proposed three bugs the person hasn’t answered yet."),
        "a fourth"
    );
    assert_eq!(entries(&bug).len(), 3);

    // A wake (a user-role entry, as a crew report or a timer's run is)
    // resets the count, but a name already proposed stays refused.
    let wake = halterio_doc::SessionMessageEntry {
        id: "wake".into(),
        role: halterio_doc::MessageRole::User,
        parts: vec![MessagePart::Text {
            id: "wake:text".into(),
            text: "A timer’s run.".into(),
        }],
        created_at: 1,
        device_id: core.device_id.clone(),
        status: None,
        continuation_of: None,
        duration_ms: None,
    };
    core.doc_host
        .open(&bug)
        .unwrap()
        .doc()
        .push_message(&wake)
        .unwrap();
    let refused = propose(json!({"chatId": bug, "name": "release NOTES"}))
        .await
        .unwrap_err();
    assert!(
        refusal(refused).contains("You already proposed release NOTES."),
        "the same name after a wake"
    );
    propose(json!({"chatId": bug, "name": "Billing"}))
        .await
        .unwrap();
    assert_eq!(entries(&bug).len(), 5);

    // A watcher that didn't ask for proposals (a v0.8.0 desktop over Direct
    // Link) gets empty text in their place; one that did gets the cards.
    let first_frame = |params: serde_json::Value| {
        let client = &client;
        async move {
            let mut rx = client
                .subscribe(methods::WATCH_DOC_MESSAGES, params)
                .await
                .unwrap();
            loop {
                let frame = rx.recv().await.unwrap();
                if frame.get("historyPending").is_none() {
                    return frame.to_string();
                }
            }
        }
    };
    let older = first_frame(json!({"chatId": bug})).await;
    assert!(!older.contains("Writes the release notes"), "{older}");
    assert!(!older.contains("hiveProposal"), "{older}");
    assert!(older.contains("A timer’s run."), "{older}");
    let newer = first_frame(json!({"chatId": bug, "openingTail": true,
        "knownParts": ["hiveProposal"]}))
    .await;
    assert_eq!(newer.matches("\"kind\":\"hiveProposal\"").count(), 4, "{newer}");

    // Nothing was made: no session, no bug, no turn.
    assert_eq!(core.workspace.read_chats().unwrap().len(), chats_before);
    let bugs = core.workspace.hive_bugs();
    assert_eq!(bugs.len(), 1);
    assert_eq!(bugs[0].session_id, bug);
    for chat in [&bug, &thread, &plain] {
        assert!(!core.sessions.has_run(chat), "no turn started");
    }
}
