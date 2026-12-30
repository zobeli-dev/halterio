//! Plan Q12: fork from any message, and edit and resend, through the RPCs,
//! against a scripted harness that can (or can't) fork its sessions.

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use std::sync::{Arc, Mutex};

use halterio_doc::{
    ForkKind, ForkResume, MessagePart, MessageRole, MessageStatus, SessionMessageEntry,
};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{ForkedSession, Harness, HarnessError, RunControls, SessionFork};
use halterio_proto::chat_fork::EditChatMessageResponse;
use halterio_proto::{
    AgentEvent, Chat, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest,
    SandboxLevel, SteeringMode,
};
use halterio_rpc::methods;

#[derive(Default)]
struct Log {
    runs: Vec<RunRequest>,
    forks: Vec<(RunRequest, SessionFork)>,
}

/// A harness whose sessions fork natively when `native` is set.
struct Forker {
    native: bool,
    log: Arc<Mutex<Log>>,
}

#[async_trait]
impl Harness for Forker {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Forker"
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
    async fn fork_session(
        &self,
        request: &RunRequest,
        fork: &SessionFork,
    ) -> Result<Option<ForkedSession>, HarnessError> {
        let mut log = self.log.lock().unwrap();
        log.forks.push((request.clone(), fork.clone()));
        Ok(self.native.then(|| ForkedSession {
            session_id: format!("forked-{}", log.forks.len()),
        }))
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let session = request
            .resume
            .clone()
            .unwrap_or_else(|| "fresh-session".into());
        self.log.lock().unwrap().runs.push(request);
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: "Answer".into(),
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

/// `main` was continued from another computer and went on on a third
/// (DAN-130).
fn link(s: &Setup) -> (halterio_proto::ChatLink, halterio_proto::ChatLink) {
    let link = |chat_id: &str| halterio_proto::ChatLink {
        chat_id: chat_id.into(),
        device_id: "elsewhere".into(),
        device_name: "Studio".into(),
        title: "Main".into(),
        at: chrono::DateTime::from_timestamp(1, 0).unwrap(),
        dismissed_at: None,
    };
    let mut chat = s.core.workspace.chat("main").unwrap().unwrap();
    chat.continued_from = Some(link("before"));
    chat.continued_to = Some(link("after"));
    s.core.workspace.import_chat_row(&chat).unwrap();
    (link("before"), link("after"))
}

/// The links say which session was continued: a copy isn't it, and an edited
/// session, which keeps its id, still is.
#[tokio::test]
async fn copies_drop_the_continuation_links_and_an_edited_session_keeps_them() {
    let s = setup(true);
    let (from, to) = link(&s);
    let fork: Chat = s
        .client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({ "chatId": "fork", "sourceChatId": "main", "messageId": "u2" }),
        )
        .await
        .unwrap();
    let side: Chat = s
        .client
        .call_as(
            methods::FORK_SIDE_CHAT,
            serde_json::json!({ "chatId": "side", "sourceChatId": "main" }),
        )
        .await
        .unwrap();
    let edited: EditChatMessageResponse = s
        .client
        .call_as(
            methods::EDIT_CHAT_MESSAGE,
            serde_json::json!({ "chatId": "main", "messageId": "u2", "keptChatId": "kept" }),
        )
        .await
        .unwrap();
    for copy in [&fork, &side, &edited.kept] {
        let stored = s.core.workspace.chat(&copy.id).unwrap().unwrap();
        assert_eq!(
            (stored.continued_from, stored.continued_to),
            (None, None),
            "{}",
            copy.id
        );
    }
    let main = s.core.workspace.chat("main").unwrap().unwrap();
    assert_eq!(
        (main.continued_from, main.continued_to),
        (Some(from), Some(to))
    );
    s.core.shutdown().await;
}

fn message(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        duration_ms: None,
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: text.into(),
        }],
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    core: EngineCore,
    log: Arc<Mutex<Log>>,
    client: halterio_rpc::RpcClient,
}

/// A chat "main" of three settled turns (one/two/three) whose harness
/// session is `main-session`.
fn setup(native: bool) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let log = Arc::new(Mutex::new(Log::default()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Forker {
        native,
        log: log.clone(),
    }));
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
    core.workspace.rename_chat("main", "Main").unwrap();
    core.workspace
        .set_chat_harness_session("main", "main-session", &cwd, Some(HarnessId::Mock));
    let doc = core.doc_host.open("main").unwrap();
    for (id, role, text) in [
        ("u1", MessageRole::User, "one"),
        ("a1", MessageRole::Assistant, "first answer"),
        ("u2", MessageRole::User, "two"),
        ("a2", MessageRole::Assistant, "second answer"),
        ("u3", MessageRole::User, "three"),
        ("a3", MessageRole::Assistant, "third answer"),
    ] {
        doc.doc().push_message(&message(id, role, text)).unwrap();
    }
    let client = halterio_rpc::memory_client(core.rpc_service());
    Setup {
        _dir: dir,
        core,
        log,
        client,
    }
}

impl Setup {
    fn cwd(&self) -> String {
        self.core
            .workspace
            .chat("main")
            .unwrap()
            .unwrap()
            .cwd
            .unwrap()
    }

    fn ids(&self, chat: &str) -> Vec<String> {
        self.entries(chat).into_iter().map(|e| e.id).collect()
    }

    fn entries(&self, chat: &str) -> Vec<SessionMessageEntry> {
        self.core
            .doc_host
            .open(chat)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
    }

    fn seam(&self, chat: &str) -> (String, halterio_doc::ForkSeam) {
        self.entries(chat)
            .iter()
            .rev()
            .flat_map(|e| e.parts.clone())
            .find_map(|p| match p {
                MessagePart::Fork {
                    source_chat_id,
                    seam,
                    ..
                } => Some((source_chat_id, seam.expect("a Q12 seam"))),
                _ => None,
            })
            .expect("a fork seam")
    }

    /// Send `prompt` in `chat` and return the request its harness got.
    async fn send(&self, chat: &str, prompt: &str) -> RunRequest {
        let before = self.log.lock().unwrap().runs.len();
        self.core
            .sessions
            .dispatch(
                chat,
                HarnessId::Mock,
                RunRequest {
                    mcp: None,
                    prompt: prompt.into(),
                    harness: Some(HarnessId::Mock),
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: self.cwd(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: true,
                    resume: None,
                    attachments: vec![],
                    worktree: None,
                    env: Default::default(),
                    account: None,
                },
                Some(format!("{chat}-{}", before + 1)),
            )
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if self.log.lock().unwrap().runs.len() > before {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the run started");
        // Let the turn settle.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while self.core.sessions.turn_in_flight(chat) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        self.log.lock().unwrap().runs[before].clone()
    }

    fn handoff(&self, chat: &str) -> Option<halterio_doc::HandoffBrief> {
        self.entries(chat)
            .iter()
            .flat_map(|e| e.parts.clone())
            .find_map(|p| match p {
                MessagePart::Handoff { brief, .. } => Some(brief),
                _ => None,
            })
    }
}

#[tokio::test]
async fn a_fork_from_a_message_resumes_a_native_fork_of_the_session() {
    let s = setup(true);
    let fork: Chat = s
        .client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({ "chatId": "fork", "sourceChatId": "main", "messageId": "u2" }),
        )
        .await
        .unwrap();
    assert_eq!(fork.parent_chat_id.as_deref(), Some("main"));
    assert_eq!(fork.harness_session_id.as_deref(), Some("forked-1"));
    assert_eq!(s.ids("fork"), ["u1", "a1", "u2", "a2", "fork:fork"]);
    let (source, seam) = s.seam("fork");
    assert_eq!(source, "main");
    assert_eq!(seam.kind, ForkKind::At);
    assert_eq!(seam.resume, ForkResume::Native);
    assert_eq!(seam.message_id.as_deref(), Some("u2"));
    {
        let log = s.log.lock().unwrap();
        let (request, spec) = &log.forks[0];
        assert_eq!(request.resume.as_deref(), Some("main-session"));
        assert_eq!(spec.drop_turns, 1);
        assert_eq!(spec.expect.as_deref(), Some("three"));
        assert_eq!(spec.cwd, s.cwd());
    }
    // The source is untouched.
    assert_eq!(s.ids("main").len(), 6);
    // Idempotent by chat id.
    let again: Chat = s
        .client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({ "chatId": "fork", "sourceChatId": "main", "messageId": "u2" }),
        )
        .await
        .unwrap();
    assert_eq!(again.id, "fork");
    assert_eq!(s.log.lock().unwrap().forks.len(), 1);
    // The fork's first turn resumes the forked session: no history replayed.
    let run = s.send("fork", "And then?").await;
    assert_eq!(run.resume.as_deref(), Some("forked-1"));
    assert_eq!(run.prompt, "And then?");
    assert!(s.handoff("fork").is_none());
    s.core.shutdown().await;
}

/// IM1 "Start a new session from a summary": a session of its own, never a
/// copy of the harness session, even from a harness that could fork it.
#[tokio::test]
async fn a_new_session_from_a_summary_never_copies_the_harness_session() {
    let s = setup(true);
    let fork: Chat = s
        .client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({
                "chatId": "continued", "sourceChatId": "main", "messageId": "u3",
                "fromSummary": true,
            }),
        )
        .await
        .unwrap();
    assert_eq!(fork.parent_chat_id, None, "listed on its own, not as a side chat");
    assert_eq!(fork.harness_session_id, None);
    assert_eq!(fork.title.as_deref(), Some("Main (continued)"));
    assert_eq!(fork.cwd.as_deref(), Some(s.cwd().as_str()));
    assert!(s.log.lock().unwrap().forks.is_empty(), "no native fork asked for");
    assert_eq!(s.seam("continued").1.resume, ForkResume::Summary);
    // Idempotent by chat id.
    let again: Chat = s
        .client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({
                "chatId": "continued", "sourceChatId": "main", "messageId": "u3",
                "fromSummary": true,
            }),
        )
        .await
        .unwrap();
    assert_eq!(again.id, "continued");
    let run = s.send("continued", "And now?").await;
    assert_eq!(run.resume, None, "a fresh harness session");
    assert!(run.prompt.contains("<handoff_brief"), "{}", run.prompt);
    assert!(run.prompt.ends_with("And now?"));
    assert!(s.handoff("continued").is_some(), "the seam got its brief card");
    // The source is untouched.
    assert_eq!(s.ids("main").len(), 6);
    s.core.shutdown().await;
}

#[tokio::test]
async fn a_fork_the_harness_cannot_make_starts_fresh_with_a_brief_and_the_history() {
    let s = setup(false);
    let fork: Chat = s
        .client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({ "chatId": "fork", "sourceChatId": "main", "messageId": "u2" }),
        )
        .await
        .unwrap();
    assert_eq!(fork.harness_session_id, None);
    assert_eq!(s.seam("fork").1.resume, ForkResume::Summary);
    let run = s.send("fork", "And then?").await;
    assert_eq!(run.resume, None);
    assert!(run.prompt.contains("<handoff_brief"), "{}", run.prompt);
    assert!(run.prompt.contains("second answer"));
    assert!(!run.prompt.contains("three"));
    assert!(run.prompt.ends_with("And then?"));
    let brief = s.handoff("fork").expect("the seam got its handoff card");
    assert_eq!(brief.goal, "one");
    // The card rides the seam's own entry.
    let entries = s.entries("fork");
    let seam_entry = entries.iter().find(|e| e.id == "fork:fork").unwrap();
    assert!(
        seam_entry
            .parts
            .iter()
            .any(|p| matches!(p, MessagePart::Handoff { .. }))
    );
    s.core.shutdown().await;
}

#[tokio::test]
async fn an_edit_keeps_the_dropped_turns_in_a_copy_that_owns_the_old_session() {
    let s = setup(true);
    let edited: EditChatMessageResponse = s
        .client
        .call_as(
            methods::EDIT_CHAT_MESSAGE,
            serde_json::json!({ "chatId": "main", "messageId": "u2", "keptChatId": "kept" }),
        )
        .await
        .unwrap();
    // The chat lost the edited message and what followed it.
    assert_eq!(s.ids("main"), ["u1", "a1", "edit:kept"]);
    let (source, seam) = s.seam("main");
    assert_eq!(source, "kept");
    assert_eq!(seam.kind, ForkKind::Edited);
    assert_eq!(seam.resume, ForkResume::Native);
    assert_eq!(edited.chat.harness_session_id.as_deref(), Some("forked-1"));
    // Nothing was deleted: the copy holds all of it, and the old session.
    assert_eq!(
        s.ids("kept"),
        ["u1", "a1", "u2", "a2", "u3", "a3", "fork:kept"]
    );
    assert_eq!(s.seam("kept").1.kind, ForkKind::Kept);
    assert_eq!(edited.kept.parent_chat_id.as_deref(), Some("main"));
    assert_eq!(edited.kept.title.as_deref(), Some("Main (before edit)"));
    assert_eq!(
        edited.kept.harness_session_id.as_deref(),
        Some("main-session")
    );
    {
        let log = s.log.lock().unwrap();
        let (_, spec) = &log.forks[0];
        assert_eq!(spec.drop_turns, 2);
        assert_eq!(spec.expect.as_deref(), Some("two"));
    }
    // The resent message runs on the cut session.
    let run = s.send("main", "two, edited").await;
    assert_eq!(run.resume.as_deref(), Some("forked-1"));
    assert_eq!(run.prompt, "two, edited");
    // The copy continues the original session, with nothing replayed.
    let run = s.send("kept", "four").await;
    assert_eq!(run.resume.as_deref(), Some("main-session"));
    assert_eq!(run.prompt, "four");
    s.core.shutdown().await;
}

#[tokio::test]
async fn an_edit_the_harness_cannot_fork_starts_fresh_with_a_brief() {
    let s = setup(false);
    let edited: EditChatMessageResponse = s
        .client
        .call_as(
            methods::EDIT_CHAT_MESSAGE,
            serde_json::json!({ "chatId": "main", "messageId": "u3", "keptChatId": "kept" }),
        )
        .await
        .unwrap();
    assert_eq!(s.seam("main").1.resume, ForkResume::Summary);
    assert_eq!(edited.chat.harness_session_id.as_deref(), Some(""));
    let run = s.send("main", "three, edited").await;
    assert_eq!(run.resume, None);
    assert!(run.prompt.contains("second answer"));
    assert!(!run.prompt.contains("third answer"));
    assert!(run.prompt.contains("<handoff_brief"));
    assert_eq!(s.handoff("main").expect("a brief").goal, "one");
    // The next turn continues the new session without replaying again.
    let next = s.send("main", "four").await;
    assert_eq!(next.resume.as_deref(), Some("fresh-session"));
    assert_eq!(next.prompt, "four");
    s.core.shutdown().await;
}

#[tokio::test]
async fn editing_the_first_message_starts_over_and_refuses_replies() {
    let s = setup(true);
    let err = s
        .client
        .call_as::<EditChatMessageResponse>(
            methods::EDIT_CHAT_MESSAGE,
            serde_json::json!({ "chatId": "main", "messageId": "a1", "keptChatId": "kept" }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("your own messages"), "{err}");
    let _: EditChatMessageResponse = s
        .client
        .call_as(
            methods::EDIT_CHAT_MESSAGE,
            serde_json::json!({ "chatId": "main", "messageId": "u1", "keptChatId": "kept" }),
        )
        .await
        .unwrap();
    assert_eq!(s.ids("main"), ["edit:kept"]);
    assert_eq!(s.seam("main").1.resume, ForkResume::Empty);
    assert!(s.log.lock().unwrap().forks.is_empty());
    let run = s.send("main", "one, edited").await;
    assert_eq!(run.resume, None);
    assert_eq!(run.prompt, "one, edited");
    s.core.shutdown().await;
}
