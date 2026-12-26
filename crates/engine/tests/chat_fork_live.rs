//! Live check of plan Q12 against the REAL Claude Code, Codex and opencode
//! CLIs. Ignored by default. Each CLI talks to the fake model server
//! (`scripts/fake-model-server.py`; no account, no sign-in), which answers
//! "I can see N user message(s)" with the number of user messages the CLI
//! sent it: a session forked natively at a message shows the turns it kept.
//! Setup as in `cli_session_import_live.rs` (a `$HOME` whose Codex and
//! opencode configs point at the server), then:
//!
//! ```text
//! HOME=/path/to/home ANTHROPIC_BASE_URL=http://127.0.0.1:8765 \
//!   ANTHROPIC_API_KEY=unused MOCK_KEY=unused MOCK_LOG=/path/to/log.jsonl \
//!   HALTERIO_FORK_LIVE=claude-code,codex,opencode HALTERIO_FORK_LIVE_DIR=/path/to/project \
//!   cargo test -p halterio-engine --test chat_fork_live -- --ignored --nocapture
//! ```
//!
//! Per CLI: three turns in a chat; "Fork from here" at the second message
//! (the fork's next turn must see 3 messages: two kept + its own), the same
//! into a new worktree (opencode: a summary fork, 1); "Edit
//! and resend" of the second message (the resend sees 2; the kept copy's
//! next turn sees 4). With Claude Code and Codex both listed it also proves
//! the summary fallback: a chat that moved from Claude Code to Codex is
//! forked before the switch, which Codex's session can't cut at, so the
//! fork starts a fresh Codex session handed a brief.

use std::sync::Arc;
use std::time::Duration;

use halterio_doc::{ForkResume, MessagePart, MessageRole, SessionMessageEntry};
use halterio_engine::{EngineCore, default_registry};
use halterio_proto::chat_fork::EditChatMessageResponse;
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

fn model(harness: HarnessId) -> Option<String> {
    match harness {
        HarnessId::Codex => Some("mock-model".into()),
        HarnessId::Opencode => Some("mock/mock-model".into()),
        _ => None,
    }
}

fn config(harness: HarnessId) -> ChatConfig {
    ChatConfig {
        harness,
        model: model(harness),
        reasoning: None,
        model_options: Default::default(),
        sandbox: SandboxLevel::WorkspaceWrite,
        account: None,
    }
}

/// Send `prompt` as message `id` in `chat` on `harness`; the reply's text.
async fn send(
    core: &EngineCore,
    chat: &str,
    harness: HarnessId,
    cwd: &str,
    id: &str,
    prompt: &str,
) -> String {
    core.workspace
        .set_chat_config(chat, &config(harness))
        .unwrap();
    core.sessions
        .dispatch(
            chat,
            harness,
            RunRequest {
                mcp: None,
                prompt: prompt.into(),
                harness: Some(harness),
                model: model(harness),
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
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let idle = core
                .sessions
                .session_status(chat)
                .is_some_and(|s| s.status == SessionStatus::Idle)
                && !core.sessions.turn_in_flight(chat);
            let all = entries(core, chat);
            let Some(at) = all.iter().position(|e| e.id == id) else {
                continue;
            };
            if idle
                && let Some(reply) = all[at + 1..]
                    .iter()
                    .rev()
                    .find(|e| e.role == MessageRole::Assistant)
            {
                return text(reply);
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{chat}: {prompt:?} timed out"));
    println!("{chat} <- {prompt:?}: {reply:?}");
    reply
}

fn seam_resume(core: &EngineCore, chat: &str) -> ForkResume {
    entries(core, chat)
        .iter()
        .rev()
        .flat_map(|e| e.parts.clone())
        .find_map(|p| match p {
            MessagePart::Fork { seam, .. } => seam.map(|s| s.resume),
            _ => None,
        })
        .expect("a Q12 seam")
}

fn sees(reply: &str, n: usize) -> bool {
    reply.contains(&format!("I can see {n} user message(s)"))
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn forks_and_edits_resume_natively_and_fall_back_to_a_summary() {
    let spec = std::env::var("HALTERIO_FORK_LIVE").expect("HALTERIO_FORK_LIVE");
    let project = std::env::var("HALTERIO_FORK_LIVE_DIR").expect("HALTERIO_FORK_LIVE_DIR");
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());
    for slug in spec.split(',') {
        let harness = HarnessId::from_slug(slug).expect("harness slug");
        let main = format!("main-{slug}");
        core.workspace
            .create_chat(
                &main,
                None,
                Some(&core.device_id),
                Some(config(harness)),
                Some(project.clone()),
            )
            .unwrap();
        for (n, prompt) in ["one", "two", "three"].iter().enumerate() {
            let reply = send(
                &core,
                &main,
                harness,
                &project,
                &format!("{main}-u{}", n + 1),
                prompt,
            )
            .await;
            assert!(sees(&reply, n + 1), "{slug}: turn {} saw {reply}", n + 1);
        }

        // Fork from the second message: the fork keeps two turns natively.
        let fork_id = format!("fork-{slug}");
        let fork: Chat = client
            .call_as(
                methods::FORK_CHAT_AT,
                serde_json::json!({ "chatId": fork_id, "sourceChatId": main, "messageId": format!("{main}-u2") }),
            )
            .await
            .unwrap();
        println!("{slug}: fork session {:?}", fork.harness_session_id);
        assert_eq!(
            seam_resume(&core, &fork_id),
            ForkResume::Native,
            "{slug} forked natively"
        );
        let reply = send(
            &core,
            &fork_id,
            harness,
            &project,
            &format!("{fork_id}-u1"),
            "forked",
        )
        .await;
        assert!(sees(&reply, 3), "{slug}: the fork saw {reply}");

        // The same fork into a new worktree: Claude Code and Codex move the
        // session there; opencode's sessions belong to their folder.
        let tree_id = format!("tree-{slug}");
        let tree: Chat = client
            .call_as(
                methods::FORK_CHAT_AT,
                serde_json::json!({ "chatId": tree_id, "sourceChatId": main, "messageId": format!("{main}-u2"), "worktree": true }),
            )
            .await
            .unwrap();
        let tree_cwd = tree.cwd.clone().unwrap();
        println!(
            "{slug}: worktree fork in {tree_cwd}, session {:?}",
            tree.harness_session_id
        );
        assert_ne!(tree_cwd, project);
        let reply = send(
            &core,
            &tree_id,
            harness,
            &tree_cwd,
            &format!("{tree_id}-u1"),
            "forked",
        )
        .await;
        if harness == HarnessId::Opencode {
            assert_eq!(seam_resume(&core, &tree_id), ForkResume::Summary);
            assert!(sees(&reply, 1), "{slug}: the worktree fork saw {reply}");
        } else {
            assert_eq!(seam_resume(&core, &tree_id), ForkResume::Native);
            assert!(sees(&reply, 3), "{slug}: the worktree fork saw {reply}");
        }

        // Edit and resend the second message: one turn stays, natively;
        // the kept copy continues the original session.
        let kept_id = format!("kept-{slug}");
        let edited: EditChatMessageResponse = client
            .call_as(
                methods::EDIT_CHAT_MESSAGE,
                serde_json::json!({ "chatId": main, "messageId": format!("{main}-u2"), "keptChatId": kept_id }),
            )
            .await
            .unwrap();
        println!(
            "{slug}: edited session {:?}, kept {:?}",
            edited.chat.harness_session_id, edited.kept.harness_session_id
        );
        assert_eq!(
            seam_resume(&core, &main),
            ForkResume::Native,
            "{slug} edited natively"
        );
        let reply = send(
            &core,
            &main,
            harness,
            &project,
            &format!("{main}-e2"),
            "two, edited",
        )
        .await;
        assert!(sees(&reply, 2), "{slug}: the resend saw {reply}");
        let reply = send(
            &core,
            &kept_id,
            harness,
            &project,
            &format!("{kept_id}-u4"),
            "four",
        )
        .await;
        assert!(sees(&reply, 4), "{slug}: the kept copy saw {reply}");
    }

    // The summary fallback: two turns on Claude Code, a third on Codex,
    // then a fork at the second message, which the Codex thread doesn't
    // hold.
    if spec.contains("claude-code") && spec.contains("codex") {
        let chat = "switched";
        core.workspace
            .create_chat(
                chat,
                None,
                Some(&core.device_id),
                Some(config(HarnessId::ClaudeCode)),
                Some(project.clone()),
            )
            .unwrap();
        send(
            &core,
            chat,
            HarnessId::ClaudeCode,
            &project,
            "s-u1",
            "ALPHA-1",
        )
        .await;
        send(
            &core,
            chat,
            HarnessId::ClaudeCode,
            &project,
            "s-u2",
            "BRAVO-2",
        )
        .await;
        send(&core, chat, HarnessId::Codex, &project, "s-u3", "CHARLIE-3").await;
        let _: Chat = client
            .call_as(
                methods::FORK_CHAT_AT,
                serde_json::json!({ "chatId": "summary-fork", "sourceChatId": chat, "messageId": "s-u2" }),
            )
            .await
            .unwrap();
        assert_eq!(seam_resume(&core, "summary-fork"), ForkResume::Summary);
        let log = std::env::var("MOCK_LOG").ok();
        let logged = || {
            log.as_ref()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map_or(0, |text| text.lines().count())
        };
        let before = logged();
        let reply = send(
            &core,
            "summary-fork",
            HarnessId::Codex,
            &project,
            "f-u1",
            "forked",
        )
        .await;
        // A fresh session: the brief and history ride one prompt.
        assert!(sees(&reply, 1), "summary fork saw {reply}");
        let brief = entries(&core, "summary-fork")
            .iter()
            .flat_map(|e| e.parts.clone())
            .find_map(|p| match p {
                MessagePart::Handoff { brief, .. } => Some(brief),
                _ => None,
            })
            .expect("the fork's seam has a handoff card");
        println!("summary fork brief: {brief:#?}");
        assert_eq!(brief.goal, "ALPHA-1");
        if let Some(path) = &log {
            let text = std::fs::read_to_string(path).unwrap();
            let sent: Vec<&str> = text.lines().skip(before).collect();
            assert!(
                sent.iter().any(|l| l.contains("handoff_brief")),
                "Codex got the brief"
            );
            assert!(
                sent.iter()
                    .any(|l| l.contains("handoff_brief") && l.contains("BRAVO-2")),
                "the brief and history reach the fork point"
            );
            assert!(
                !sent
                    .iter()
                    .any(|l| l.contains("handoff_brief") && l.contains("CHARLIE-3")),
                "the brief stops at the fork point"
            );
        }
    }
    core.shutdown().await;
}
