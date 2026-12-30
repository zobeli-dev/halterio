use super::*;
use serde_json::json;

fn ask() -> Ask {
    Ask {
        id: "q1".into(),
        asker: "shop".into(),
        asker_bug: "shop".into(),
        bug: "api".into(),
        text: ask_message("Shop", "shop", "Is it frozen?"),
        at: Utc::now(),
        sent_at: Some(Utc::now()),
        before: None,
        turns: Vec::new(),
    }
}

fn entry(id: &str, role: MessageRole, text: &str, status: Option<MessageStatus>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text { id: "p".into(), text: text.into() }],
        created_at: 0,
        device_id: "d".into(),
        status,
        continuation_of: None,
        duration_ms: None,
    }
}

fn run(message: &str, status: &str, resolution: Option<&str>) -> SessionCommandEntry {
    serde_json::from_value(json!({
        "id": format!("c-{message}"),
        "payload": {"kind": "run", "messageId": message,
            "request": {"prompt": "x", "cwd": "/w", "sandbox": "workspace-write"}},
        "issuedBy": "d", "issuedAt": 1, "status": status, "resolution": resolution,
    }))
    .unwrap()
}

fn session(status: &str) -> Session {
    serde_json::from_value(json!({
        "chatId": "api", "deviceId": "d", "status": status,
        "startedAt": null, "updatedAt": Utc::now(),
    }))
    .unwrap()
}

#[test]
fn a_bug_is_found_by_id_or_by_name() {
    let bug = |id: &str, name: &str| Bug { id: id.into(), name: name.into() };
    let bugs = [bug("0f3a91c2-aaaa", "Shop"), bug("77b1c0de-bbbb", "API"), bug("9d00c0de-cccc", "Shop")];
    assert_eq!(find_bug(&bugs, "api").unwrap().id, "77b1c0de-bbbb");
    assert_eq!(find_bug(&bugs, " “API” ").unwrap().id, "77b1c0de-bbbb");
    assert_eq!(find_bug(&bugs, "0f3a91c2").unwrap().name, "Shop");
    let two = find_bug(&bugs, "shop").unwrap_err();
    assert!(two.contains("0f3a91c2-aaaa, 9d00c0de-cccc"), "{two}");
    assert!(find_bug(&bugs, "Billing").unwrap_err().contains("“Billing”"));
    assert!(find_bug(&bugs, "").is_err());
}

#[test]
fn an_ask_ends_with_the_turn_it_started() {
    use MessageRole::{Assistant, User};
    let now = Utc::now();
    let q = entry("q1", User, "Is it frozen?", None);
    let done = Some(MessageStatus::Complete);
    let commands = [run("q1", "applied", None)];
    let look = |entries: &[SessionMessageEntry], status: &str| {
        ended(&ask(), &commands, entries, Some(&session(status)), now)
    };
    // Not delivered yet; running; idle but its reply isn't here yet.
    assert_eq!(look(&[], "idle"), None);
    let talking = entry("a1", Assistant, "Let me look.", Some(MessageStatus::Streaming));
    assert_eq!(look(&[q.clone(), talking.clone()], "working"), None);
    assert_eq!(look(&[q.clone(), talking], "idle"), None);
    assert_eq!(look(std::slice::from_ref(&q), "idle"), None);
    // A message sent into the turn doesn't end it; the last reply counts.
    let whole = [
        q.clone(),
        entry("a1", Assistant, "Let me look.", done),
        entry("s1", User, "Hurry", None),
        entry("a2", Assistant, "Yes, since Monday.", done),
    ];
    assert_eq!(look(&whole, "idle"), Some(AskEnd::Answered("Yes, since Monday.".into())));
    assert_eq!(look(&whole, "awaitingInput"), None, "it asks the person first");
    // After a restart the session may have no row: the transcript says.
    assert!(ended(&ask(), &commands, &whole, None, now).is_some());
    // The next turn began before anyone looked: still this one's answer.
    let commands = [run("q1", "applied", None), run("m2", "applied", None)];
    let mut later = whole.to_vec();
    later.push(entry("m2", User, "Next", None));
    later.push(entry("a3", Assistant, "On it", Some(MessageStatus::Streaming)));
    assert_eq!(
        ended(&ask(), &commands, &later, Some(&session("working")), now),
        Some(AskEnd::Answered("Yes, since Monday.".into()))
    );
}

#[test]
fn an_ask_that_got_no_answer_says_why() {
    let now = Utc::now();
    let refused = [run("q1", "rejected", Some("Mesh is off there."))];
    let end = ended(&ask(), &refused, &[], None, now).unwrap();
    assert_eq!(end, AskEnd::None("Mesh is off there.".into()));
    let block = answer_block("api", Some("API"), &end);
    assert!(block.starts_with("“API”, chat api, didn’t answer your question: Mesh is off there. "), "{block}");
    let stopped = [
        entry("q1", MessageRole::User, "?", None),
        entry("a1", MessageRole::Assistant, "Well", Some(MessageStatus::Aborted)),
    ];
    let commands = [run("q1", "applied", None)];
    assert!(matches!(
        ended(&ask(), &commands, &stopped, Some(&session("idle")), now),
        Some(AskEnd::None(_))
    ));
    let message = answer_message(&[answer_block("api", None, &AskEnd::Answered("Yes.".into()))]);
    assert!(is_report(&message) && message.contains("answered your question:\nYes."));
    assert!(!message.contains("side chat"));
}

/// A queued message starts a turn without a command, so when the turns began
/// is what tells it from one sent into the asked turn.
#[test]
fn an_ask_doesnt_get_the_reply_to_a_queued_message() {
    use MessageRole::{Assistant, User};
    let now = Utc::now();
    let ms = now.timestamp_millis();
    let at = |mut entry: SessionMessageEntry, after: i64| {
        entry.created_at = ms + after;
        entry
    };
    let turn = |after: i64| DateTime::from_timestamp_millis(ms + after).unwrap();
    let done = Some(MessageStatus::Complete);
    let commands = [run("q1", "applied", None)];
    let mut entries = vec![
        at(entry("q1", User, "Is it frozen?", None), 0),
        at(entry("a1", Assistant, "Let me look.", done), 20),
        at(entry("s1", User, "Hurry", None), 1_000),
        at(entry("a2", Assistant, "Yes, since Monday.", done), 1_010),
        at(entry("m1", User, "Also fix the login", None), 5_000),
        at(entry("a3", Assistant, "On it", Some(MessageStatus::Streaming)), 5_020),
    ];
    let mut ask = ask();
    ask.turns = vec![turn(10), turn(5_005)];
    let answer = Some(AskEnd::Answered("Yes, since Monday.".into()));
    assert_eq!(ended(&ask, &commands, &entries, Some(&session("working")), now), answer);
    // Looked at only once that turn ended, or was stopped: the same.
    entries[5].status = Some(MessageStatus::Aborted);
    assert_eq!(ended(&ask, &commands, &entries, Some(&session("idle")), now), answer);
    // Only the second turn was seen running: the same.
    ask.turns = vec![turn(5_005)];
    assert_eq!(ended(&ask, &commands, &entries, Some(&session("idle")), now), answer);
    // The same turn sent again after a limit is still its own.
    ask.turns = vec![turn(10), turn(900)];
    assert_eq!(ended(&ask, &commands, &entries[..2], Some(&session("working")), now), None);
}

/// A message sent into the asked turn sets its start anew: only once that
/// turn has finished does a start belong to a later one.
#[test]
fn a_start_is_a_later_turn_s_only_once_the_asked_one_finished() {
    let mut ask = ask();
    ask.before = Some("turn-1".into());
    let mut session = session("working");
    session.started_at = Some(Utc::now());
    session.last_completed_turn = Some("turn-1".into());
    assert_eq!(later_turn(&ask, Some(&session)), None);
    session.last_completed_turn = Some("turn-2".into());
    assert_eq!(later_turn(&ask, Some(&session)), session.started_at);
    session.started_at = None;
    assert_eq!(later_turn(&ask, Some(&session)), None);
    assert_eq!(later_turn(&ask, None), None);
}

/// A stopped turn doesn't count as finished, and what the person writes next
/// starts another one all the same.
#[test]
fn an_ask_whose_turn_was_stopped_doesnt_get_the_next_reply() {
    use MessageRole::{Assistant, User};
    let commands = [run("q1", "applied", None)];
    let entries = [
        entry("q1", User, "Is it frozen?", None),
        entry("a1", Assistant, "Let me", Some(MessageStatus::Aborted)),
        entry("m1", User, "Fix the login instead", None),
        entry("a2", Assistant, "Fixed.", Some(MessageStatus::Complete)),
    ];
    let end = ended(&ask(), &commands, &entries, Some(&session("idle")), Utc::now());
    assert_eq!(end, Some(AskEnd::None("its turn stopped before it answered".into())));
}

/// The loop reads a published copy of the sessions, which is a moment behind:
/// a question about a bug made just now waits, and isn't dropped.
#[tokio::test(flavor = "multi_thread")]
async fn a_bug_not_published_yet_isnt_gone() {
    let dir = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble(
        dir.path(),
        Arc::new(crate::HarnessRegistry::new()),
        halterio_proto::HarnessId::Mock,
        None,
    )
    .unwrap();
    let wake = &core.parent_wake;
    // Its loop would take the question first.
    wake.shutdown();
    let folder = dir.path().to_str().unwrap();
    core.workspace
        .create_space("work", &core.device_id, folder, None, false)
        .unwrap();
    for id in ["shop", "api"] {
        core.workspace
            .create_chat(id, Some("work"), None, None, None)
            .unwrap();
    }
    lock(&wake.inner.tracker).stored.asks.push(ask());

    let (ends, _, again) = wake.look_at_asks(&[], &HashMap::new(), Utc::now());
    assert!(ends.is_empty(), "{ends:?}");
    assert!(again, "it looks again");

    core.workspace.delete_chat("api").unwrap();
    let chats = core.workspace.read_chats().unwrap();
    let (ends, ..) = wake.look_at_asks(&[], &index(&chats), Utc::now());
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].1, AskEnd::None("it was deleted".into()));
    core.shutdown().await;
}
