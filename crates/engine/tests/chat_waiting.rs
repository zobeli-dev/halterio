//! What a chat's agent waits on (docs/design/waiting.md), end to end through
//! the engine: the MCP server's real `waiting_on` tool (over the engine's
//! RPC, as `halterio mcp` does) appends a wait to the chat's doc, every reader
//! finds it with `current_wait`, and `done: true` or the person's Dismiss
//! (`SetChatWaiting {ended}`) ends it. An agent's `watch` (DAN-111) starts
//! a watcher with no approval and shows it in the same line.

use std::sync::Arc;

use halterio_doc::current_wait;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::{ChatConfig, HarnessId, SandboxLevel};
use halterio_rpc::methods;
use serde_json::json;

const CHAT: &str = "waiting-chat";
const PROJECT: &str = "space-waiting";

fn engine(dir: &std::path::Path) -> EngineCore {
    let core = EngineCore::assemble(
        &dir.join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    core.workspace
        .create_space(
            PROJECT,
            &core.device_id,
            work.to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    core.workspace
        .create_chat(
            CHAT,
            Some(PROJECT),
            None,
            Some(ChatConfig {
                harness: HarnessId::Mock,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                account: None,
            }),
            None,
        )
        .unwrap();
    core
}

fn tools(core: &EngineCore) -> Tools {
    Tools::new(Arc::new(Halterio::with_client(
        halterio_rpc::memory_client(core.rpc_service()),
        Origin {
            chat_id: Some(CHAT.into()),
            device_id: None,
        },
    )))
}

/// The chat's wait as every reader sees it: `(on, needs_you, link)`.
fn wait(core: &EngineCore) -> Option<(String, bool, Option<String>)> {
    let handle = core.doc_host.open(CHAT).unwrap();
    let entries = handle.doc().read_entries().unwrap();
    current_wait(&entries).map(|w| (w.on.to_owned(), w.needs_you, w.link.map(str::to_owned)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_sets_and_ends_a_wait_and_the_person_dismisses_one() {
    let dir = tempfile::tempdir().unwrap();
    let core = engine(dir.path());
    let tools = tools(&core);
    assert!(tools.has("waiting_on"), "offered in a chat");

    let reply = tools
        .call(
            "waiting_on",
            json!({ "on": "CI on PR #314", "link": "https://github.com/o/r/pull/314/checks" }),
        )
        .await
        .expect("the wait is recorded");
    assert_eq!(reply["waiting"], true);
    assert_eq!(
        wait(&core),
        Some((
            "CI on PR #314".into(),
            false,
            Some("https://github.com/o/r/pull/314/checks".into())
        ))
    );

    tools
        .call("waiting_on", json!({ "done": true }))
        .await
        .expect("the wait ends");
    assert_eq!(wait(&core), None);

    tools
        .call(
            "waiting_on",
            json!({ "on": "you to turn on Computer Use", "needsYou": true,
                    "link": "halterio://settings/computer-use" }),
        )
        .await
        .expect("a wait on the person");
    assert_eq!(wait(&core).map(|w| w.1), Some(true));

    // The person's Dismiss, as the desktop sends it.
    let rpc = halterio_rpc::memory_client(core.rpc_service());
    let reply = rpc
        .call(
            methods::SET_CHAT_WAITING,
            json!({ "chatId": CHAT, "ended": true }),
        )
        .await
        .unwrap();
    assert_eq!(reply["waiting"], false);
    assert_eq!(wait(&core), None);
    // Nothing left to end: nothing is written.
    let reply = rpc
        .call(
            methods::SET_CHAT_WAITING,
            json!({ "chatId": CHAT, "ended": true }),
        )
        .await
        .unwrap();
    assert_eq!(reply["entryId"], serde_json::Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_the_person_can_t_read_or_follow_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let core = engine(dir.path());
    let tools = tools(&core);
    for args in [
        json!({}),
        json!({ "on": "  " }),
        json!({ "on": "x".repeat(200) }),
        json!({ "on": "CI", "link": "javascript:alert(1)" }),
        json!({ "on": "you", "link": "halterio://settings/everything" }),
    ] {
        let error = tools.call("waiting_on", args.clone()).await.unwrap_err();
        assert!(!error.is_empty(), "{args}");
    }
    assert_eq!(wait(&core), None);
    // The engine refuses what the tool would have caught.
    let rpc = halterio_rpc::memory_client(core.rpc_service());
    assert!(
        rpc.call(
            methods::SET_CHAT_WAITING,
            json!({ "chatId": CHAT, "on": "CI", "link": "ftp://x" })
        )
        .await
        .is_err()
    );
    assert!(
        rpc.call(
            methods::SET_CHAT_WAITING,
            json!({ "chatId": "nope", "on": "CI" })
        )
        .await
        .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watcher_starts_without_approval_shows_its_line_and_dismiss_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = engine(dir.path());
    let tools = tools(&core);
    assert!(tools.has("watch"), "offered in a chat");

    let reply = tools
        .call(
            "watch",
            json!({
                "on": "the merge of PR #4030",
                "link": "https://github.com/o/r/pull/4030",
                "triggers": [{ "kind": "pr", "events": ["merged"],
                               "filters": [{ "field": "head", "op": "equals", "value": "feat/x" }] }],
                "note": "Then track the deploy.",
            }),
        )
        .await
        .expect("the watcher starts");
    assert_eq!(reply["watching"], true);
    let id = reply["watcherId"].as_str().unwrap().to_owned();
    assert!(
        reply["next"].as_str().unwrap().contains("don't ask the user"),
        "{reply}"
    );

    // Saved and on, with nothing waiting for approval.
    let snapshot = core.automations.snapshot();
    assert!(snapshot.pending.is_empty(), "no approval step");
    let view = snapshot.automation(&id).expect("saved");
    assert!(view.automation.enabled);
    assert_eq!(view.automation.action.chat.as_deref(), Some(CHAT));
    // The chat's line shows it.
    assert_eq!(
        wait(&core),
        Some((
            "the merge of PR #4030".into(),
            false,
            Some("https://github.com/o/r/pull/4030".into())
        ))
    );

    // Recurring work still needs create_automation and approval.
    let error = tools
        .call(
            "watch",
            json!({ "on": "nightly", "triggers": [{ "kind": "schedule", "preset": "daily",
                                                    "time": "09:00", "tz": "UTC" }] }),
        )
        .await
        .unwrap_err();
    assert!(error.contains("create_automation"), "{error}");

    // The person's Dismiss ends the line and the watcher.
    let rpc = halterio_rpc::memory_client(core.rpc_service());
    rpc.call(
        methods::SET_CHAT_WAITING,
        json!({ "chatId": CHAT, "ended": true }),
    )
    .await
    .unwrap();
    assert_eq!(wait(&core), None);
    assert!(core.automations.snapshot().automation(&id).is_none());
}
