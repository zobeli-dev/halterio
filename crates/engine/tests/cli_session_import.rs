//! Plan Q10 end to end through the engine: CLI sessions recorded from the
//! real Claude Code, Codex and opencode CLIs are listed and imported over
//! the RPCs, and the imported chat's first run resumes the same native
//! session. A chat that changes provider gets a handoff card written by the
//! outgoing harness, and the incoming harness is handed the same brief.

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_engine::session_import::{Stores, set_stores};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::session_import::ListCliSessionsResponse;
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};
use halterio_rpc::methods;

type Seen = Arc<Mutex<Vec<(HarnessId, RunRequest)>>>;

/// A provider that records what it is asked, answers once, and keeps the
/// session it was told to resume. `summary` answers text-only runs.
struct Fake {
    id: HarnessId,
    name: &'static str,
    seen: Seen,
    summaries: Arc<Mutex<Vec<String>>>,
    summary: Option<&'static str>,
}

#[async_trait]
impl Harness for Fake {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        self.name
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
    async fn run_text(
        &self,
        request: RunRequest,
        _: RunControls,
        _: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let Some(summary) = self.summary else {
            return Err(HarnessError::Protocol("no text-only path".into()));
        };
        self.summaries.lock().unwrap().push(request.prompt);
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: summary.into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            }),
        ])
        .boxed())
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let session = request
            .resume
            .clone()
            .unwrap_or_else(|| format!("{}-new", self.name.to_lowercase()));
        let cwd = request.cwd.clone();
        self.seen.lock().unwrap().push((self.id, request));
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: self.id,
                model: "m".into(),
                tools: vec![],
                cwd,
                session_id: session.clone(),
                assistant_message_id: format!("{}-a", self.name),
            }),
            Ok(AgentEvent::TextDelta {
                text: format!("{} answer", self.name),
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

struct Rig {
    core: EngineCore,
    seen: Seen,
    summaries: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

fn rig(summary_from_claude: Option<&'static str>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let seen: Seen = Arc::default();
    let summaries = Arc::default();
    let registry = HarnessRegistry::new();
    for (id, name, summary) in [
        (HarnessId::ClaudeCode, "Claude", summary_from_claude),
        (HarnessId::Codex, "Codex", None),
        (HarnessId::Opencode, "OpenCode", None),
    ] {
        registry.register(Arc::new(Fake {
            id,
            name,
            seen: seen.clone(),
            summaries: Arc::clone(&summaries),
            summary,
        }));
    }
    let core =
        EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::ClaudeCode, None).unwrap();
    Rig {
        core,
        seen,
        summaries,
        _dir: dir,
    }
}

fn request(harness: HarnessId, prompt: &str, cwd: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: Some(harness),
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

impl Rig {
    /// A sent message and its turn: the request the provider received.
    async fn turn(
        &self,
        chat: &str,
        harness: HarnessId,
        prompt: &str,
        id: &str,
        cwd: &str,
    ) -> RunRequest {
        self.core
            .doc_host
            .open(chat)
            .unwrap()
            .doc()
            .push_message(&SessionMessageEntry {
                id: id.into(),
                role: MessageRole::User,
                parts: vec![MessagePart::Text {
                    id: format!("{id}-t"),
                    text: prompt.into(),
                }],
                created_at: 0,
                device_id: "phone".into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        let before = self.seen.lock().unwrap().len();
        self.core
            .sessions
            .dispatch(
                chat,
                harness,
                request(harness, prompt, cwd),
                Some(id.into()),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while self.seen.lock().unwrap().len() <= before
                || self.core.sessions.session_status(chat).is_some_and(|s| {
                    matches!(
                        s.status,
                        SessionStatus::Working | SessionStatus::AwaitingInput
                    )
                })
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("turn settles");
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.seen.lock().unwrap()[before].1.clone()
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
}

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/session_import");
const CLAUDE_SESSION: &str = "5eec66ef-3321-4ba8-bbf8-ee99d739e97e";
const CODEX_THREAD: &str = "01a1c02b-6259-7ad1-8c8e-ec2f50c0a8ed";
const OPENCODE_SESSION: &str = "ses_e3fd4455affeV9XcP98idDG6B9";

/// The three recorded sessions in the stores each CLI uses, laid out the
/// way the CLIs lay them out.
fn stores(root: &std::path::Path) -> Stores {
    let read = |name: &str| std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    let claude = root.join("claude");
    let project = claude.join("projects/-home-user-rec-proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(format!("{CLAUDE_SESSION}.jsonl")),
        read("claude-2.1.319.jsonl"),
    )
    .unwrap();
    let codex = root.join("codex");
    let day = codex.join("sessions/2026/11/09");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(
        day.join(format!("rollout-2026-11-09T11-57-11-{CODEX_THREAD}.jsonl")),
        read("codex-0.167.0.jsonl"),
    )
    .unwrap();
    let db = root.join("opencode.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(&read("opencode-1.19.5.sql"))
        .unwrap();
    Stores {
        claude: vec![claude],
        codex: vec![codex],
        opencode: vec![db],
    }
}

#[tokio::test]
async fn recorded_cli_sessions_import_and_resume_natively() {
    let rig = rig(None);
    let store_dir = tempfile::tempdir().unwrap();
    set_stores(Some(stores(store_dir.path())));
    let client = halterio_rpc::memory_client(rig.core.rpc_service());

    let listed: ListCliSessionsResponse = client
        .call_as(methods::LIST_CLI_SESSIONS, serde_json::json!({}))
        .await
        .unwrap();
    let ids: Vec<_> = listed
        .sessions
        .iter()
        .map(|s| (s.harness, s.session_id.as_str()))
        .collect();
    assert_eq!(listed.sessions.len(), 3, "{ids:?}");
    for (harness, id) in [
        (HarnessId::ClaudeCode, CLAUDE_SESSION),
        (HarnessId::Codex, CODEX_THREAD),
        (HarnessId::Opencode, OPENCODE_SESSION),
    ] {
        assert!(ids.contains(&(harness, id)), "{harness:?} missing: {ids:?}");
    }
    assert!(listed.sources.iter().all(|s| s.found && s.error.is_none()));
    // Filtered to one project folder.
    let one: ListCliSessionsResponse = client
        .call_as(
            methods::LIST_CLI_SESSIONS,
            serde_json::json!({ "cwd": "/home/user/rec/cproj" }),
        )
        .await
        .unwrap();
    assert_eq!(one.sessions.len(), 1);
    assert_eq!(one.sessions[0].harness, HarnessId::Codex);

    for (n, (harness, id, cwd)) in [
        (HarnessId::ClaudeCode, CLAUDE_SESSION, "/home/user/rec/proj"),
        (HarnessId::Codex, CODEX_THREAD, "/home/user/rec/cproj"),
        (
            HarnessId::Opencode,
            OPENCODE_SESSION,
            "/home/user/rec/oproj",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let chat_id = format!("imported-{n}");
        let params = serde_json::json!({
            "chatId": chat_id,
            "harness": harness,
            "sessionId": id,
            "targetDeviceId": rig.core.device_id,
        });
        let chat: halterio_proto::Chat = client
            .call_as(methods::IMPORT_CLI_SESSION, params.clone())
            .await
            .unwrap();
        assert_eq!(chat.harness_session_id.as_deref(), Some(id));
        assert_eq!(chat.harness_session_cwd.as_deref(), Some(cwd));
        assert_eq!(
            chat.harness_session_harness.as_deref(),
            Some(harness.as_str())
        );
        assert_eq!(chat.cwd.as_deref(), Some(cwd));
        assert_eq!(chat.config.as_ref().map(|c| c.harness), Some(harness));
        assert!(
            chat.title
                .as_deref()
                .unwrap()
                .contains("Please use a tool to write notes.txt")
        );
        assert!(chat.on_chat2());

        // The transcript: both turns, the tool call settled with its output.
        let entries = rig.entries(&chat_id);
        let roles: Vec<_> = entries.iter().map(|e| e.role).collect();
        assert_eq!(
            roles,
            [
                MessageRole::User,
                MessageRole::Assistant,
                MessageRole::User,
                MessageRole::Assistant
            ],
            "{harness:?}"
        );
        assert!(entries[1].parts.iter().any(|p| matches!(
            p,
            MessagePart::Tool { resolved: true, output: Some(o), .. } if o == "imported"
        )));

        // Importing again answers with the same chat; nothing is copied twice.
        let again: halterio_proto::Chat = client
            .call_as(
                methods::IMPORT_CLI_SESSION,
                serde_json::json!({
                    "chatId": format!("other-{n}"),
                    "harness": harness,
                    "sessionId": id,
                }),
            )
            .await
            .unwrap();
        assert_eq!(again.id, chat_id);
        assert_eq!(rig.entries(&chat_id).len(), 4);

        // The first run resumes the CLI's own session, where it ran.
        let sent = rig
            .turn(&chat_id, harness, "Carry on", &format!("u-{n}"), cwd)
            .await;
        assert_eq!(
            sent.resume.as_deref(),
            Some(id),
            "{harness:?} resumes natively"
        );
        assert_eq!(
            sent.prompt, "Carry on",
            "no history replay for a native resume"
        );
        let row = rig.core.workspace.chat(&chat_id).unwrap().unwrap();
        assert_eq!(row.harness_session_id.as_deref(), Some(id));
    }

    // Listed again, each session names the chat holding it.
    let listed: ListCliSessionsResponse = client
        .call_as(methods::LIST_CLI_SESSIONS, serde_json::json!({}))
        .await
        .unwrap();
    assert!(
        listed.sessions.iter().all(|s| s.chat_id.is_some()),
        "{listed:?}"
    );

    // An unknown session fails plainly.
    let missing = client
        .call(
            methods::IMPORT_CLI_SESSION,
            serde_json::json!({ "chatId": "x", "harness": "codex", "sessionId": "0000-0000" }),
        )
        .await;
    assert!(missing.is_err());
    assert!(rig.core.workspace.chat("x").unwrap().is_none());
    set_stores(None);
}

fn seam_parts(entries: &[SessionMessageEntry]) -> Vec<MessagePart> {
    entries
        .iter()
        .find(|e| {
            e.parts
                .iter()
                .any(|p| matches!(p, MessagePart::Switch { .. }))
        })
        .map(|e| e.parts.clone())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_provider_switch_writes_a_handoff_card_and_hands_the_brief_over() {
    let rig = rig(Some("notes.txt is written; a test for it is next."));
    rig.core
        .workspace
        .create_chat(
            "main",
            None,
            Some(&rig.core.device_id),
            None,
            Some("/tmp".into()),
        )
        .unwrap();
    let first = rig
        .turn(
            "main",
            HarnessId::ClaudeCode,
            "Add a notes file. Should it be markdown?",
            "u1",
            "/tmp",
        )
        .await;
    assert!(first.resume.is_none());
    let second = rig
        .turn("main", HarnessId::Codex, "Now add a test", "u2", "/tmp")
        .await;

    let parts = seam_parts(&rig.entries("main"));
    let Some(MessagePart::Handoff {
        from,
        to,
        from_harness,
        to_harness,
        brief,
        ..
    }) = parts
        .iter()
        .find(|p| matches!(p, MessagePart::Handoff { .. }))
    else {
        panic!("no handoff card in the seam: {parts:?}");
    };
    assert_eq!((from.as_str(), to.as_str()), ("Claude", "Codex"));
    assert_eq!(from_harness.as_deref(), Some("claude-code"));
    assert_eq!(to_harness.as_deref(), Some("codex"));
    assert_eq!(brief.goal, "Add a notes file. Should it be markdown?");
    assert_eq!(
        brief.summary.as_deref(),
        Some("notes.txt is written; a test for it is next.")
    );
    assert_eq!(brief.summary_by.as_deref(), Some("claude-code"));

    // The outgoing harness read the conversation, not the new request. (Its
    // other text-only runs are the chat's title.)
    let handoffs = || -> Vec<String> {
        rig.summaries
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.starts_with(halterio_engine::handoff_brief::HANDOFF_INSTRUCTIONS))
            .cloned()
            .collect()
    };
    let asked = handoffs();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].contains("Add a notes file"));
    assert!(!asked[0].contains("Now add a test"));

    // The incoming harness got the brief ahead of the history, once.
    assert!(second.resume.is_none());
    assert!(
        second.prompt.contains("<handoff_brief from=\"Claude\">")
            && second.prompt.contains("Claude's summary")
            && second.prompt.contains("<conversation>"),
        "{}",
        second.prompt
    );
    let third = rig
        .turn("main", HarnessId::Codex, "Thanks", "u3", "/tmp")
        .await;
    assert!(!third.prompt.contains("<handoff_brief"));
    assert_eq!(handoffs().len(), 1);

    // Switching back: a second card, built without a summary (Codex has no
    // text-only path here). Claude resumes its own session and is handed
    // only what it missed, without a brief.
    let back = rig
        .turn("main", HarnessId::ClaudeCode, "Back to you", "u4", "/tmp")
        .await;
    let cards: Vec<_> = rig
        .entries("main")
        .iter()
        .flat_map(|e| e.parts.clone())
        .filter_map(|p| match p {
            MessagePart::Handoff {
                brief, to_harness, ..
            } => Some((to_harness, brief)),
            _ => None,
        })
        .collect();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[1].0.as_deref(), Some("claude-code"));
    assert!(cards[1].1.summary.is_none());
    assert_eq!(back.resume.as_deref(), Some("claude-new"));
    assert!(!back.prompt.contains("<handoff_brief"), "{}", back.prompt);
    assert!(back.prompt.contains("Now add a test"), "{}", back.prompt);
}
