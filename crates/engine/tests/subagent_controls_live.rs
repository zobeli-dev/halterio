//! Live check of per-subagent Stop against the REAL Claude Code and Codex
//! CLIs. Ignored by default. Each CLI talks to the fake model server
//! (`scripts/fake-model-server.py`, no account): "spawn an agent" makes the
//! model call the CLI's own subagent tool, and the subagent then runs a
//! shell command that sleeps ($MOCK_AGENT_COMMAND), so it is still working
//! when the test stops it through `SessionsEngine::stop_subagent` — Claude
//! Code's `stop_task`, Codex's `turn/interrupt` on the child thread.
//!
//! Setup as in `turn_reliability_live.rs`: a `$HOME` whose Codex config
//! points at the server, with multi-agent on (`[features] multi_agent = true`
//! and `multi_agent_v2 = true`, `[agents] enabled = true`), then:
//!
//! ```text
//! MOCK_AGENT_COMMAND='python3 -c "import time; time.sleep(300)"' \
//!   MOCK_LOG=/path/log.jsonl python3 scripts/fake-model-server.py 8765 &
//! HOME=/path/to/home ANTHROPIC_BASE_URL=http://127.0.0.1:8765 \
//!   ANTHROPIC_API_KEY=unused MOCK_KEY=unused CLAUDE_CODE_MAX_RETRIES=1 \
//!   HALTERIO_SUBAGENT_LIVE=claude-code,codex HALTERIO_SUBAGENT_DIR=/path/to/project \
//!   cargo test -p halterio-engine --test subagent_controls_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! (Claude Code refuses a bare `sleep 300` in a Bash call, hence Python.)
//! For each CLI: the subagent's transcript streams, Stop ends it `aborted`
//! within seconds, the chip stops running, and the session comes to rest.
//! Claude Code runs the agent in the background; with
//! `HALTERIO_SUBAGENT_PROMPT="Please spawn an agent in the foreground."` it
//! runs it in the parent's turn, which the stop must let finish. Set
//! `multi_agent_v2 = false` for Codex's v1 agents.

use std::sync::Arc;
use std::time::{Duration, Instant};

use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, SubagentStatus};
use halterio_engine::sessions::SubagentStop;
use halterio_engine::{EngineCore, default_registry};
use halterio_proto::{ChatConfig, HarnessId, RunRequest, SandboxLevel};

fn harnesses() -> Vec<HarnessId> {
    std::env::var("HALTERIO_SUBAGENT_LIVE")
        .expect("HALTERIO_SUBAGENT_LIVE")
        .split(',')
        .map(|slug| HarnessId::from_slug(slug).expect("harness slug"))
        .collect()
}

fn project() -> String {
    std::env::var("HALTERIO_SUBAGENT_DIR").expect("HALTERIO_SUBAGENT_DIR")
}

fn model(harness: HarnessId) -> Option<String> {
    (harness == HarnessId::Codex).then(|| "mock-model".into())
}

fn entries(core: &EngineCore, doc: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(doc)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap_or_default()
}

/// The chat's spawn chips: (spawn id, subagent doc, status).
fn chips(core: &EngineCore, chat: &str) -> Vec<(String, Option<String>, Option<SubagentStatus>)> {
    entries(core, chat)
        .iter()
        .flat_map(|e| e.parts.clone())
        .filter_map(|part| match part {
            MessagePart::Tool {
                id,
                call,
                subagent_ref,
                subagent_status,
                ..
            } if call.is_subagent_spawn() => Some((id, subagent_ref, subagent_status)),
            _ => None,
        })
        .collect()
}

fn last_status(core: &EngineCore, doc: &str) -> Option<MessageStatus> {
    entries(core, doc)
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)
        .and_then(|e| e.status)
}

async fn wait_for(what: &str, limit: Duration, mut check: impl FnMut() -> bool) -> Duration {
    let began = Instant::now();
    while !check() {
        assert!(began.elapsed() < limit, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    began.elapsed()
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn stop_ends_one_live_subagent_in_the_real_clis() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    for harness in harnesses() {
        let chat = format!("live-sub-stop-{}", harness.as_str());
        core.workspace
            .create_chat(
                &chat,
                None,
                Some(&core.device_id),
                Some(ChatConfig {
                    harness,
                    model: model(harness),
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    account: None,
                }),
                Some(project()),
            )
            .unwrap();
        core.sessions
            .dispatch(
                &chat,
                harness,
                RunRequest {
                    mcp: None,
                    prompt: std::env::var("HALTERIO_SUBAGENT_PROMPT")
                        .unwrap_or_else(|_| "Please spawn an agent.".into()),
                    harness: Some(harness),
                    model: model(harness),
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: project(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: true,
                    resume: None,
                    attachments: vec![],
                    worktree: None,
                    env: Default::default(),
                    account: None,
                },
                Some(format!("{chat}-m1")),
            )
            .await
            .unwrap();
        // The subagent is working (its shell call sleeps).
        let mut doc = String::new();
        wait_for(
            "a running subagent with a transcript",
            Duration::from_secs(60),
            || match chips(&core, &chat).first() {
                Some((_, Some(sub), Some(SubagentStatus::Running)))
                    if last_status(&core, sub) == Some(MessageStatus::Streaming) =>
                {
                    doc = sub.clone();
                    true
                }
                _ => false,
            },
        )
        .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(
            chips(&core, &chat).first().and_then(|c| c.2),
            Some(SubagentStatus::Running),
            "{harness:?}: the subagent ended before the stop"
        );
        assert_eq!(
            core.sessions.stop_subagent(&chat, &doc).unwrap(),
            SubagentStop::Sent,
            "{harness:?}"
        );
        let took = wait_for(
            "the stopped subagent to end",
            Duration::from_secs(30),
            || {
                last_status(&core, &doc) == Some(MessageStatus::Aborted)
                    && chips(&core, &chat)
                        .first()
                        .is_some_and(|c| c.2 != Some(SubagentStatus::Running))
            },
        )
        .await;
        eprintln!(
            "{harness:?}: subagent stopped in {took:?}; session {:?}; chips {:?}",
            core.sessions.session_status(&chat).map(|s| s.status),
            chips(&core, &chat)
        );
        // Whatever the CLI does next (Claude wakes the parent with the
        // stopped task's notification), the session comes to rest.
        wait_for(
            "the session to come to rest",
            Duration::from_secs(60),
            || !core.sessions.turn_in_flight(&chat),
        )
        .await;
        eprintln!(
            "{harness:?}: at rest; transcript tail {:?}",
            entries(&core, &chat)
                .last()
                .map(|e| (e.role, e.status, e.parts.len()))
        );
    }
}
