//! Live check of IM1's two ways around a cold resume, against the REAL Claude
//! Code CLI. Ignored by default. Claude talks to the fake model server
//! (`scripts/fake-model-server.py`; no account, no sign-in), which answers "I
//! can see N user message(s)" and reports `$MOCK_INPUT_TOKENS` input tokens
//! per request, so the session measures as large as a real one:
//!
//! ```text
//! MOCK_INPUT_TOKENS=150000 MOCK_LOG=/path/to/log.jsonl scripts/fake-model-server.py 8765 &
//! ANTHROPIC_BASE_URL=http://127.0.0.1:8765 ANTHROPIC_API_KEY=unused \
//!   HALTERIO_IDLE_RESUME_LIVE_DIR=/path/to/project \
//!   cargo test -p halterio-engine --test idle_resume_live -- --ignored --nocapture
//! ```
//!
//! It does what the composer's choices do (`crates/ui/src/composer/
//! idle_resume.rs`):
//! - **Compact, then send**: `/compact` goes to the session as an ordinary
//!   message; the session's measured context must shrink (the composer sends
//!   the held message only then), and the held message then runs on the
//!   compacted session.
//! - **Start a new session from a summary**: `ForkChatAt { fromSummary }`
//!   makes a session of its own whose first turn starts a fresh Claude
//!   session with the handoff brief card in its seam.

use std::sync::Arc;
use std::time::Duration;

use halterio_doc::{ForkResume, MessagePart, MessageRole, SessionMessageEntry};
use halterio_engine::{EngineCore, default_registry};
use halterio_proto::{Chat, ChatConfig, HarnessId, RunRequest, SandboxLevel, SessionStatus};
use halterio_rpc::methods;

fn entries(core: &EngineCore, chat: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
}

fn context_tokens(core: &EngineCore, chat: &str) -> Option<u64> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .context_usage()
        .and_then(|usage| usage.tokens)
}

fn text(entry: &SessionMessageEntry) -> String {
    entry
        .parts
        .iter()
        .filter_map(|p| match p {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            MessagePart::Error { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn config() -> ChatConfig {
    ChatConfig {
        harness: HarnessId::ClaudeCode,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox: SandboxLevel::WorkspaceWrite,
        account: None,
    }
}

/// Send `prompt` as message `id` and wait for the turn to end; the text of
/// the assistant entries after it.
async fn send(core: &EngineCore, chat: &str, cwd: &str, id: &str, prompt: &str) -> String {
    core.sessions
        .dispatch(
            chat,
            HarnessId::ClaudeCode,
            RunRequest {
                mcp: None,
                prompt: prompt.into(),
                harness: Some(HarnessId::ClaudeCode),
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
            },
            Some(id.into()),
        )
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(240), async {
        // Past the dispatch, the turn is in flight until it ends.
        tokio::time::sleep(Duration::from_millis(500)).await;
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let idle = core
                .sessions
                .session_status(chat)
                .is_some_and(|s| s.status == SessionStatus::Idle)
                && !core.sessions.turn_in_flight(chat);
            let all = entries(core, chat);
            if idle && let Some(at) = all.iter().position(|e| e.id == id) {
                return all[at + 1..]
                    .iter()
                    .filter(|e| e.role == MessageRole::Assistant)
                    .map(text)
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{chat}: {prompt:?} timed out"));
    println!("{chat} <- {prompt:?}: {reply:?}");
    reply
}

#[tokio::test]
#[ignore = "needs the real Claude Code CLI and a fake model server; see the module docs"]
async fn compact_then_send_and_a_new_session_from_a_summary() {
    let project =
        std::env::var("HALTERIO_IDLE_RESUME_LIVE_DIR").expect("HALTERIO_IDLE_RESUME_LIVE_DIR");
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());

    // A large session: two turns, each measured at the server's input size.
    let main = "idle-main";
    core.workspace
        .create_chat(
            main,
            None,
            Some(&core.device_id),
            Some(config()),
            Some(project.clone()),
        )
        .unwrap();
    core.workspace.rename_chat(main, "Upload retries").unwrap();
    send(&core, main, &project, "u1", "Look at the upload path").await;
    let second = send(&core, main, &project, "u2", "Now find where it retries").await;
    assert!(second.contains("I can see 2 user message(s)"), "{second}");
    let before = context_tokens(&core, main).expect("the context is measured");
    println!("context before compaction: {before} tokens");
    assert!(
        before >= 100_000,
        "set MOCK_INPUT_TOKENS: measured {before}"
    );

    // Compact, then send: Claude Code's own /compact, as the card sends it.
    let compacted = send(&core, main, &project, "compact", "/compact").await;
    let after = context_tokens(&core, main);
    println!("context after compaction: {after:?} tokens; reply {compacted:?}");
    assert!(
        after.is_some_and(|after| after < before),
        "the composer sends the held message only once the context shrank"
    );
    let held = send(&core, main, &project, "u3", "Add a test for the retry").await;
    // The compacted session carries a summary, not the two earlier turns.
    assert!(!held.contains("I can see 3 user message(s)"), "{held}");
    assert!(held.contains("user message(s)"), "{held}");

    // Start a new session from a summary.
    let fork: Chat = client
        .call_as(
            methods::FORK_CHAT_AT,
            serde_json::json!({
                "chatId": "idle-continued", "sourceChatId": main, "messageId": "u3",
                "fromSummary": true,
            }),
        )
        .await
        .unwrap();
    assert_eq!(fork.parent_chat_id, None, "a session of its own");
    assert_eq!(
        fork.cwd.as_deref(),
        Some(project.as_str()),
        "the same checkout"
    );
    assert_eq!(fork.title.as_deref(), Some("Upload retries (continued)"));
    let seam = entries(&core, "idle-continued")
        .iter()
        .flat_map(|e| e.parts.clone())
        .find_map(|p| match p {
            MessagePart::Fork { seam, .. } => seam,
            _ => None,
        })
        .expect("a fork seam");
    assert_eq!(seam.resume, ForkResume::Summary);
    let first = send(
        &core,
        "idle-continued",
        &project,
        "n1",
        "Carry on with the test",
    )
    .await;
    // A fresh Claude session: the brief, the latest messages and this one
    // arrive as one user message.
    assert!(first.contains("I can see 1 user message(s)"), "{first}");
    let brief = entries(&core, "idle-continued")
        .iter()
        .flat_map(|e| e.parts.clone())
        .find_map(|p| match p {
            MessagePart::Handoff { brief, .. } => Some(brief),
            _ => None,
        })
        .expect("the brief card in the new session's seam");
    println!(
        "brief: goal {:?}, summary {:?} by {:?}",
        brief.goal, brief.summary, brief.summary_by
    );
    assert_eq!(brief.goal, "Look at the upload path");
    let stored = core
        .workspace
        .chat_harness_session("idle-continued")
        .unwrap();
    let source = core.workspace.chat_harness_session(main).unwrap();
    assert_ne!(
        stored.session_id, source.session_id,
        "not a copy of the old session"
    );
    // The old session stays as it was.
    assert!(entries(&core, main).iter().any(|e| e.id == "u3"));
    assert!(!entries(&core, main).iter().any(|e| e.id == "n1"));
    core.shutdown().await;
}
