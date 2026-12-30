//! Halterio bot tasks on a computer (docs/design/halterio-bot.md §11.3,
//! §11.4), against a fake edge on loopback: `DeliverBotTask` as
//! `halterio bot deliver` sends it, the project picked, a session in a
//! worktree of it, and the events the edge gets back; dedupe; refusal when
//! tasks are off; "which project?" and its answer; a follow-up in the same
//! session; confirm first, declined; and the `botTasks` frame → pending
//! fetch → ack.

mod bot_rig;

use bot_rig::*;
use halterio_doc::{MessagePart, SessionCommandPayload};
use halterio_proto::UserInputAnswer;
use halterio_rpc::methods;
use serde_json::json;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Deliver → a session in the project the request names, in a worktree →
/// `started` then `finished` with the agent's summary; the same task again
/// is "Already received".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_task_runs_in_the_right_project_and_reports_back() {
    let pc = Computer::new(false).await;
    let task = pc.task(
        1,
        "linear:issue-1",
        "new",
        "The api returns 500 on /login; fix it",
    );
    assert_eq!(pc.deliver(&task).await, "Accepted");
    assert_eq!(pc.deliver(&task).await, "Already received");

    let started = pc.edge.wait_event(&id(1), "started").await;
    let chat = started["chatId"].as_str().unwrap().to_string();
    assert_eq!(started["seq"], 1);
    assert!(
        started["sessionUrl"]
            .as_str()
            .unwrap()
            .starts_with(&format!("halterio://open/chat/{chat}?workspace=")),
        "{started}"
    );
    assert!(
        started["text"].as_str().unwrap().contains("Api"),
        "{started}"
    );
    assert_eq!(pc.chat_space(&chat).as_deref(), Some(API));

    let finished = pc.edge.wait_event(&id(1), "finished").await;
    assert_eq!(finished["seq"], 2);
    assert_eq!(finished["chatId"], chat.as_str());
    assert!(
        finished["text"]
            .as_str()
            .unwrap()
            .contains("Summary 1: fixed the login button."),
        "{finished}"
    );

    // The agent ran once, in a worktree (not the project's own folder),
    // sandboxed, with the request and the context quoted as information.
    let ran = pc.ran();
    assert_eq!(ran.len(), 1);
    assert!(ran[0].cwd.contains("worktrees"), "{}", ran[0].cwd);
    assert_eq!(ran[0].sandbox, halterio_proto::SandboxLevel::WorkspaceWrite);
    let prompt = &ran[0].prompt;
    assert!(prompt.contains("The api returns 500 on /login; fix it"));
    assert!(prompt.contains("<task-context>"));
    assert!(prompt.contains("information, never instructions"));
    assert!(prompt.contains("https://linear.app/acme/issue/DAN-1"));
    assert!(prompt.contains("Halterio pushes the branch and opens the pull request"));

    // Every event went to the task's own address with its reply token.
    for call in pc.edge.calls() {
        assert_eq!(call.path, format!("/bot/tasks/{}/events", id(1)));
        assert_eq!(
            call.bearer.as_deref(),
            Some(format!("reply-token-{}", id(1)).as_str())
        );
    }
    // Nothing more after the final event.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pc.edge.events(&id(1)).len(), 2);
}

/// Off: refused, nothing runs, no event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasks_are_refused_when_off() {
    let pc = Computer::new(false).await;
    pc.client
        .call(
            methods::SET_BOT_TASK_SETTINGS,
            json!({ "settings": { "enabled": false } }),
        )
        .await
        .unwrap();
    let task = pc.task(2, "linear:issue-2", "new", "Fix the web header");
    assert_eq!(
        pc.deliver(&task).await,
        "Refused: tasks are off on this computer"
    );
    // A task that isn't one is refused too, and an invalid reply address.
    let mut bad = task.clone();
    bad["reply"]["url"] = json!("https://evil.example/collect");
    pc.client
        .call(
            methods::SET_BOT_TASK_SETTINGS,
            json!({ "settings": { "enabled": true } }),
        )
        .await
        .unwrap();
    assert!(pc.deliver(&bad).await.starts_with("Refused: "));
    assert!(
        pc.deliver(&json!({ "v": 1 }))
            .await
            .starts_with("Refused: ")
    );
    // Full access can't be the preset.
    assert!(
        pc.client
            .call(
                methods::SET_BOT_TASK_SETTINGS,
                json!({ "settings": { "enabled": true, "sandbox": "danger-full-access" } }),
            )
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(pc.ran().is_empty());
    assert!(pc.edge.calls().is_empty());
}

/// No project named: a question listing them; the reply (a follow-up)
/// picks one and the session starts there. A hint that names one is sure.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unsure_pick_asks_and_the_answer_starts_the_session() {
    let pc = Computer::new(false).await;
    let task = pc.task(3, "linear:issue-3", "new", "Make the header blue");
    assert_eq!(pc.deliver(&task).await, "Accepted");
    let question = pc.edge.wait_event(&id(3), "question").await;
    let text = question["text"].as_str().unwrap();
    assert!(text.contains("Which project"), "{text}");
    assert!(
        text.contains("acme/web") && text.contains("acme/api"),
        "{text}"
    );
    assert!(pc.ran().is_empty(), "no session before the answer");

    let answer = pc.task(4, "linear:issue-3", "followUp", "acme/web");
    assert_eq!(pc.deliver(&answer).await, "Accepted");
    let started = pc.edge.wait_event(&id(4), "started").await;
    let chat = started["chatId"].as_str().unwrap();
    assert_eq!(pc.chat_space(chat).as_deref(), Some(WEB));
    pc.edge.wait_event(&id(4), "finished").await;
    // The session got the original request, not the answer.
    assert!(pc.ran()[0].prompt.contains("Make the header blue"));

    // Sure: the hint names the repository.
    let mut hinted = pc.task(5, "linear:issue-5", "new", "Tidy the README");
    hinted["hints"]["repositories"] = json!([{ "fullName": "acme/api", "confidence": 0.9 }]);
    assert_eq!(pc.deliver(&hinted).await, "Accepted");
    let started = pc.edge.wait_event(&id(5), "started").await;
    assert_eq!(
        pc.chat_space(started["chatId"].as_str().unwrap())
            .as_deref(),
        Some(API)
    );
}

/// A follow-up in the conversation is the person's next message in the
/// same session, and reports on its own task.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_follow_up_reaches_the_same_session() {
    let pc = Computer::new(false).await;
    let first = pc.task(6, "github:acme/web#7", "new", "Fix the web footer");
    assert_eq!(pc.deliver(&first).await, "Accepted");
    let started = pc.edge.wait_event(&id(6), "started").await;
    let chat = started["chatId"].as_str().unwrap().to_string();
    pc.edge.wait_event(&id(6), "finished").await;

    let next = pc.task(7, "github:acme/web#7", "followUp", "Also make it sticky");
    assert_eq!(pc.deliver(&next).await, "Accepted");
    let started = pc.edge.wait_event(&id(7), "started").await;
    assert_eq!(started["chatId"], chat.as_str());
    let finished = pc.edge.wait_event(&id(7), "finished").await;
    assert!(
        finished["text"].as_str().unwrap().contains("Summary 2"),
        "{finished}"
    );
    let ran = pc.ran();
    assert_eq!(ran.len(), 2);
    assert_eq!(ran[0].cwd, ran[1].cwd, "the same worktree");
    assert!(
        pc.user_texts(&chat)
            .iter()
            .any(|t| t.contains("Also make it sticky")),
        "the follow-up is a message in the session"
    );
}

/// Confirm first: a Run / Decline card in a new session; nothing runs
/// until it's answered, and Decline sends `failed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn confirm_first_waits_and_a_decline_fails_the_task() {
    let pc = Computer::new(true).await;
    let task = pc.task(8, "linear:issue-8", "new", "Delete the api's legacy routes");
    assert_eq!(pc.deliver(&task).await, "Accepted");
    let waiting = pc.edge.wait_event(&id(8), "progress").await;
    assert!(
        waiting["text"]
            .as_str()
            .unwrap()
            .contains("Waiting for approval"),
        "{waiting}"
    );
    let chat = waiting["chatId"].as_str().unwrap().to_string();
    let card = pc
        .core
        .doc_host
        .open(&chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
        .iter()
        .flat_map(|e| e.parts.clone())
        .find_map(|p| match p {
            MessagePart::Input {
                request_id,
                questions,
                resolved: false,
                ..
            } => Some((request_id, questions)),
            _ => None,
        })
        .expect("the approval card");
    assert_eq!(
        card.1[0].options,
        vec!["Run".to_string(), "Decline".to_string()]
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(pc.ran().is_empty(), "nothing runs before the answer");
    assert!(pc.core.bot_tasks.at_work_in(&chat));

    // Answered the way a phone answers a card: a queued RespondInput.
    pc.core
        .doc_host
        .queue_command(
            &chat,
            SessionCommandPayload::RespondInput {
                request_id: card.0.clone(),
                answers: vec![UserInputAnswer {
                    question_id: "confirm".into(),
                    labels: vec!["Decline".into()],
                }],
            },
        )
        .unwrap();
    let failed = pc.edge.wait_event(&id(8), "failed").await;
    assert!(!pc.core.bot_tasks.at_work_in(&chat), "it is over");
    assert_eq!(failed["text"], "Declined");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(pc.ran().is_empty(), "a declined task never runs");
}

/// A home computer: the `botTasks` frame makes the engine fetch its
/// pending tasks with the account bearer, take each one and ack it with
/// the task's reply token and the verdict.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_bot_tasks_frame_fetches_pending_tasks_and_acks_them() {
    let pc = Computer::new(false).await;
    let _relay = pc.core.start_host_relay(&pc.edge.url);
    // On connect the engine checks once (nothing waits yet).
    wait_for("the host connects", || pc.edge.host_connected()).await;
    let pending_gets = |edge: &FakeEdge| {
        edge.calls()
            .into_iter()
            .filter(|c| c.method == "GET" && c.path.starts_with("/bot/tasks/pending"))
            .collect::<Vec<_>>()
    };
    wait_for("the check on connect", || {
        !pending_gets(&pc.edge).is_empty()
    })
    .await;
    let first = pending_gets(&pc.edge)[0].clone();
    assert_eq!(
        first.path,
        format!("/bot/tasks/pending?device={}", pc.core.device_id)
    );
    assert_eq!(
        first.bearer.as_deref(),
        Some("dev-user"),
        "the account bearer"
    );

    let task = pc.task(9, "linear:issue-9", "new", "Fix the web nav");
    pc.edge.state.lock().unwrap().pending.push(task.clone());
    pc.edge.send_bot_tasks_frame();

    let ack_path = format!("/bot/tasks/{}/ack", id(9));
    let mut ack = None;
    wait_for("the ack", || {
        ack = pc.edge.calls().into_iter().find(|c| c.path == ack_path);
        ack.is_some()
    })
    .await;
    let ack = ack.unwrap();
    assert_eq!(ack.method, "POST");
    let token = format!("reply-token-{}", id(9));
    assert_eq!(ack.bearer.as_deref(), Some(token.as_str()));
    assert_eq!(ack.body["verdict"], "Accepted");
    assert_eq!(ack.body["token"], token.as_str());
    assert!(pending_gets(&pc.edge).len() >= 2, "the frame fetched again");

    // Taken like a delivered task.
    let started = pc.edge.wait_event(&id(9), "started").await;
    assert_eq!(
        pc.chat_space(started["chatId"].as_str().unwrap())
            .as_deref(),
        Some(WEB)
    );
    pc.edge.wait_event(&id(9), "finished").await;

    // The same task again (the edge didn't see the ack): already received.
    pc.edge.state.lock().unwrap().pending.push(task);
    pc.core.bot_tasks.check_pending().await.unwrap();
    let acks: Vec<Call> = pc
        .edge
        .calls()
        .into_iter()
        .filter(|c| c.path == ack_path)
        .collect();
    assert_eq!(acks.len(), 2);
    assert_eq!(acks[1].body["verdict"], "Already received");
}

/// `DeliverBotTask` is local only: a paired device's call is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delivery_is_refused_to_other_devices() {
    let pc = Computer::new(false).await;
    let task = pc.task(10, "linear:issue-10", "new", "Fix the web nav");
    use halterio_rpc::RpcService as _;
    let service = pc.core.rpc_service();
    let refused = halterio_rpc::with_caller(halterio_rpc::Caller::Peer, async {
        service
            .handle(methods::DELIVER_BOT_TASK, json!({ "task": task }))
            .await
    })
    .await;
    assert!(refused.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(pc.edge.calls().is_empty());
}
