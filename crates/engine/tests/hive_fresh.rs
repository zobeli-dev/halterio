//! A Hive lead starts a fresh provider session instead of compacting
//! (`halterio_engine::hive_fresh`): once its measured context passes the
//! threshold, its next turn doesn't resume the stored session and opens with
//! a brief pointing at its home and the end of the conversation; the turn
//! after that resumes the new session as usual. A session that isn't a bug
//! keeps resuming however large it gets, and a harness command isn't
//! touched.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::methods;

/// Records each request; every run starts a session named after the run's
/// number and reports `tokens` of context.
struct Capture {
    requests: Arc<Mutex<Vec<RunRequest>>>,
    tokens: Arc<Mutex<u64>>,
}

#[async_trait]
impl Harness for Capture {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Capture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let session = match &request.resume {
            Some(resumed) => resumed.clone(),
            None => format!("session-{}", self.requests.lock().unwrap().len() + 1),
        };
        let cwd = request.cwd.clone();
        self.requests.lock().unwrap().push(request);
        let tokens = *self.tokens.lock().unwrap();
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd,
                session_id: session.clone(),
                assistant_message_id: String::new(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "On it.".into(),
            }),
            Ok(AgentEvent::ContextUsage {
                tokens: Some(tokens),
                window: Some(200_000),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some(session),
            }),
        ])
        .boxed())
    }
}

fn run(prompt: &str, cwd: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: Some(HarnessId::Mock),
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        resume: None,
        attachments: vec![],
        worktree: None,
        env: Default::default(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lead_past_the_threshold_starts_a_fresh_session_with_its_home() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let tokens = Arc::new(Mutex::new(150_000));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Capture {
        requests: requests.clone(),
        tokens: tokens.clone(),
    }));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions.set_ipc_port(27698);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    let client = halterio_rpc::memory_client(core.rpc_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

    let cwd = dir.path().join("web");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(
        json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
        "path": cwd}),
    )
    .await
    .unwrap();
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let (bug, plain) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    for chat in [&bug, &plain] {
        mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space, "config": config}))
            .await
            .unwrap();
    }
    mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
        .await
        .unwrap();

    let send = |chat: &str, prompt: &str, id: &str| {
        let (core, cwd, requests) = (&core, cwd.clone(), requests.clone());
        let (chat, prompt, id) = (chat.to_owned(), prompt.to_owned(), id.to_owned());
        async move {
            let before = requests.lock().unwrap().len();
            core.sessions
                .dispatch(&chat, HarnessId::Mock, run(&prompt, &cwd), Some(id))
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let started = requests.lock().unwrap().len() > before;
                    if started && !core.sessions.turn_in_flight(&chat) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the run finished");
            // The Done's bookkeeping (session row, usage) lands just after.
            tokio::time::sleep(Duration::from_millis(150)).await;
            requests.lock().unwrap().last().cloned().unwrap()
        }
    };

    // The first turn: a new session, which measures 150k tokens.
    let first = send(&bug, "Ship the new checkout.", "u1").await;
    assert_eq!(first.resume, None);
    assert!(!first.prompt.contains("this is a fresh session"));

    // Past the threshold: the next turn starts over, handed its home and
    // the end of the conversation, and the person's message follows.
    *tokens.lock().unwrap() = 20_000;
    let second = send(&bug, "Any news on the checkout?", "u2").await;
    assert_eq!(second.resume, None, "a fresh session, not session-1");
    let home = data.join("hive").join(&bug);
    let home = home.to_string_lossy();
    assert!(
        second
            .prompt
            .starts_with("[Halterio: you are Checkout, and this is a fresh session."),
        "{}",
        second.prompt
    );
    assert!(
        second
            .prompt
            .contains(&format!("{home}: your notes and the newest entries of your journal"))
    );
    assert!(
        second
            .prompt
            .contains("Message:\nShip the new checkout.\n\nYou:\nOn it."),
        "{}",
        second.prompt
    );
    assert!(
        second
            .prompt
            .contains("</recent_conversation>\n\nAny news on the checkout?\n\n[Halterio: you are Checkout, a lead in the Hive."),
        "{}",
        second.prompt
    );

    // The new session is small: the turn after resumes it, with no brief.
    let third = send(&bug, "Thanks.", "u3").await;
    assert_eq!(third.resume.as_deref(), Some("session-2"));
    assert!(!third.prompt.contains("this is a fresh session"));

    // A harness command is left alone, however large the session is.
    *tokens.lock().unwrap() = 150_000;
    send(&bug, "Thanks again.", "u4").await;
    let command = send(&bug, "/compact", "u5").await;
    assert_eq!(command.resume.as_deref(), Some("session-2"));
    assert_eq!(command.prompt, "/compact");

    // A session that isn't a bug keeps resuming.
    send(&plain, "Hello.", "p1").await;
    let plain_second = send(&plain, "Hello again.", "p2").await;
    assert!(plain_second.resume.is_some());
    assert!(!plain_second.prompt.contains("fresh session"));

    // Every turn left an entry in the bug's journal: the mock never writes
    // one, so the host wrote each.
    let home_dir = data.join("hive").join(&bug);
    let journal = std::fs::read_to_string(home_dir.join("JOURNAL.md")).unwrap();
    assert!(
        journal.contains("Asked: “Ship the new checkout.” Replied: “On it.” (written by Halterio)"),
        "{journal}"
    );

    // Back after a break: a small session still starts over, from the notes
    // and the journal rather than the old conversation.
    *tokens.lock().unwrap() = 20_000;
    // (The session measured 150k above, so this one starts over for that.)
    send(&bug, "Quick one.", "u6").await;
    let before = send(&bug, "Quick two.", "u6b").await;
    assert!(before.resume.is_some(), "minutes later, the same session");
    let two_hours_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 60 * 60 + 30);
    let ms = two_hours_ago
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    std::fs::write(home_dir.join(".turn-ends").join(&bug), ms.to_string()).unwrap();
    let back = send(&bug, "Good morning.", "u7").await;
    assert_eq!(back.resume, None, "a fresh session after the break");
    assert!(back.prompt.contains("You were away for 2 hours"), "{}", back.prompt);
    assert!(
        back.prompt.contains("<journal>\n- ") && back.prompt.contains("Asked: “Quick one.”"),
        "{}",
        back.prompt
    );
    // The turn after resumes the new session.
    let after = send(&bug, "And?", "u8").await;
    assert!(after.resume.is_some());
    assert!(!after.prompt.contains("this is a fresh session"));
}
