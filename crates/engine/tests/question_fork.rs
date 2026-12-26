//! IM40, answer an agent's question two ways: while a session waits on a
//! question, `ForkChatAt` at the turn's user message makes a fork, and the
//! fork's first message (`halterio_proto::question_fork::fork_prompt`)
//! carries the question and the second answer. The session itself still
//! takes its own answer afterwards.

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, Chat, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest,
    SandboxLevel, SessionStatus, SteeringMode, UserInputAnswer, UserInputQuestion,
};
use halterio_rpc::methods;

const ASK: &str = "Set up storage for the app";

fn question() -> UserInputQuestion {
    UserInputQuestion {
        id: "q1".into(),
        header: "Storage".into(),
        question: "Which database should I use?".into(),
        options: vec!["Postgres".into(), "SQLite".into()],
        multi_select: false,
        prefill: None,
        multiline: false,
        option_details: Vec::new(),
    }
}

/// A harness that asks [`question`] when told [`ASK`] and says what it was
/// told otherwise. It can't fork its sessions natively.
struct Asker {
    runs: Arc<Mutex<Vec<RunRequest>>>,
}

#[async_trait]
impl Harness for Asker {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Asker"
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let asks = request.prompt.ends_with(ASK);
        self.runs.lock().unwrap().push(request);
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        tokio::spawn(async move {
            let reply = if asks {
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: "Before I start: ".into(),
                    }))
                    .await;
                let answers = (controls.request_input)(vec![question()])
                    .await
                    .unwrap_or_default();
                let picked = answers
                    .first()
                    .and_then(|a| a.labels.first().cloned())
                    .unwrap_or_else(|| "nothing".into());
                format!("Using {picked}.")
            } else {
                "Carrying on.".into()
            };
            let _ = tx.send(Ok(AgentEvent::TextDelta { text: reply })).await;
            let _ = tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some("asker-session".into()),
                }))
                .await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

async fn wait_for(mut done: impl FnMut() -> bool, what: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn entries(core: &EngineCore, chat: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap_or_default()
}

fn text_of(entries: &[SessionMessageEntry]) -> String {
    entries
        .iter()
        .flat_map(|e| e.parts.iter())
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn request(cwd: &str, prompt: &str) -> RunRequest {
    RunRequest {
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
        account: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_of_a_session_waiting_on_a_question_gets_the_question_and_the_second_answer() {
    let dir = tempfile::tempdir().unwrap();
    let runs = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Asker { runs: runs.clone() }));
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None).unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    core.workspace
        .create_chat(
            "main",
            None,
            Some(&core.device_id),
            Some(ChatConfig {
                harness: HarnessId::Mock,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                account: None,
            }),
            Some(cwd.clone()),
        )
        .unwrap();
    core.workspace.rename_chat("main", "Storage").unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());

    // The session asks, and waits.
    core.sessions
        .dispatch(
            "main",
            HarnessId::Mock,
            request(&cwd, ASK),
            Some("u1".into()),
        )
        .await
        .unwrap();
    // The status flips on the event; the question lands in the doc on the
    // next fold.
    wait_for(
        || {
            core.sessions.session_status("main").map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
                && entries(&core, "main").iter().any(|e| {
                    e.parts.iter().any(|p| {
                        matches!(
                            p,
                            MessagePart::Input {
                                resolved: false,
                                ..
                            }
                        )
                    })
                })
        },
        "the question",
    )
    .await;
    let asked = entries(&core, "main");
    let user = asked
        .iter()
        .find(|e| e.role == MessageRole::User)
        .expect("the turn's user message");
    let request_id = asked
        .iter()
        .flat_map(|e| e.parts.iter())
        .find_map(|p| match p {
            MessagePart::Input {
                request_id,
                resolved: false,
                ..
            } => Some(request_id.clone()),
            _ => None,
        })
        .expect("the pending question");

    // The second answer: a fork at the turn's user message.
    let fork: Chat = client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({
                "chatId": "fork", "sourceChatId": "main", "messageId": user.id,
                "parentChatId": "main", "worktree": false,
            }),
        )
        .await
        .expect("a session waiting on a question can be forked at its turn");
    assert_eq!(fork.parent_chat_id.as_deref(), Some("main"));
    // The question came along, resolved: the fork's panel doesn't ask it.
    let copied = entries(&core, "fork");
    assert!(copied.iter().any(|e| e.parts.iter().any(|p| matches!(
        p,
        MessagePart::Input { request_id: id, resolved: true, .. } if *id == request_id
    ))));
    assert!(!copied.iter().any(|e| e.parts.iter().any(|p| matches!(
        p,
        MessagePart::Input {
            resolved: false,
            ..
        }
    ))));
    // The parked segment came along closed: nothing writes it in the fork.
    assert!(
        copied
            .iter()
            .any(|e| text_of(std::slice::from_ref(e)).contains("Before I start"))
    );
    assert!(
        !copied
            .iter()
            .any(|e| e.status == Some(halterio_doc::MessageStatus::Streaming))
    );

    let prompt = halterio_proto::question_fork::fork_prompt(&question(), "SQLite");
    let before = runs.lock().unwrap().len();
    core.sessions
        .dispatch(
            "fork",
            HarnessId::Mock,
            request(&cwd, &prompt),
            Some("f1".into()),
        )
        .await
        .unwrap();
    wait_for(|| runs.lock().unwrap().len() > before, "the fork's run").await;
    let run = runs.lock().unwrap()[before].clone();
    assert!(
        run.prompt.contains("Which database should I use?"),
        "{}",
        run.prompt
    );
    assert!(
        run.prompt.contains("My answer here: SQLite"),
        "{}",
        run.prompt
    );
    // The fork starts its own harness session, handed the history.
    assert_eq!(run.resume, None);
    assert!(
        run.prompt.contains(ASK),
        "the turn's request rides the history: {}",
        run.prompt
    );
    wait_for(
        || text_of(&entries(&core, "fork")).contains("Carrying on."),
        "the fork's reply",
    )
    .await;

    // The session still takes the first answer.
    let answered = core
        .sessions
        .respond_input(
            "main",
            &request_id,
            vec![UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["Postgres".into()],
            }],
        )
        .unwrap();
    assert!(
        answered,
        "the session still waits on its question after the fork"
    );
    wait_for(
        || text_of(&entries(&core, "main")).contains("Using Postgres."),
        "the session's own answer",
    )
    .await;
    assert!(!text_of(&entries(&core, "main")).contains("SQLite"));
    core.shutdown().await;
}
