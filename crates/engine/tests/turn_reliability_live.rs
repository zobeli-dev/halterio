//! Live check of IM20 (turn reliability) against the REAL Claude Code and
//! Codex CLIs. Ignored by default. Each CLI talks to the fake model server
//! (`scripts/fake-model-server.py`, no account), which `$MOCK_FAULTS` makes
//! answer 529 or 500, drop the connection, or never answer. Setup as in
//! `cli_session_import_live.rs` (a `$HOME` whose Codex config points at the
//! server), then:
//!
//! ```text
//! MOCK_FAULTS=/path/faults.json MOCK_LOG=/path/log.jsonl \
//!   python3 scripts/fake-model-server.py 8765 &
//! HOME=/path/to/home ANTHROPIC_BASE_URL=http://127.0.0.1:8765 \
//!   ANTHROPIC_API_KEY=unused MOCK_KEY=unused MOCK_FAULTS=/path/faults.json \
//!   CLAUDE_CODE_MAX_RETRIES=1 \
//!   HALTERIO_RELIABILITY_LIVE=claude-code,codex HALTERIO_RELIABILITY_DIR=/path/to/project \
//!   HALTERIO_TURN_START_TIMEOUT_MS=20000 HALTERIO_TURN_RETRY_DELAYS_MS=500,500,500 \
//!   cargo test -p halterio-engine --test turn_reliability_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `CLAUDE_CODE_MAX_RETRIES=1` keeps Claude Code's own retries short (it
//! retries 10 times by default); the Codex provider in `config.toml` should set
//! `request_max_retries = 1` and `stream_max_retries = 1` for the same reason.
//! What reaches Halterio is the same either way: the CLI's last error.
//!
//! The cases, per CLI:
//! - `transient_errors_retry_and_the_turn_finishes`: 529, then 500, then a
//!   dropped connection; each turn fails (or the CLI recovers by itself), is
//!   retried by the engine, and finishes on the same message.
//! - `a_turn_that_never_starts_fails_after_the_start_timeout`: the server
//!   never answers; the turn fails with the start-timeout message.
//! - `a_harness_that_exits_mid_turn_fails_with_its_crash`: the CLI is killed
//!   while its request hangs; the turn fails with the crash text and no retry.
//! - `stop_while_starting_ends_the_turn`: Stop during a hanging start.

use std::sync::Arc;
use std::time::{Duration, Instant};

use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};
use halterio_engine::{EngineCore, default_registry};
use halterio_proto::{ChatConfig, HarnessId, RunRequest, SandboxLevel, SessionStatus};

fn harnesses() -> Vec<HarnessId> {
    std::env::var("HALTERIO_RELIABILITY_LIVE")
        .expect("HALTERIO_RELIABILITY_LIVE")
        .split(',')
        .map(|slug| HarnessId::from_slug(slug).expect("harness slug"))
        .collect()
}

fn slug(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::Codex => "codex",
        _ => "claude",
    }
}

fn project() -> String {
    std::env::var("HALTERIO_RELIABILITY_DIR").expect("HALTERIO_RELIABILITY_DIR")
}

fn set_faults(faults: &[&str]) {
    let path = std::env::var("MOCK_FAULTS").expect("MOCK_FAULTS");
    std::fs::write(path, serde_json::to_string(faults).unwrap()).unwrap();
}

fn faults_left() -> usize {
    let path = std::env::var("MOCK_FAULTS").expect("MOCK_FAULTS");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .map_or(0, |faults| faults.len())
}

fn model(harness: HarnessId) -> Option<String> {
    (harness == HarnessId::Codex).then(|| "mock-model".into())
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

fn entries(core: &EngineCore, chat: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
}

/// The transcript, one line per entry: role, then its text and errors.
fn transcript(core: &EngineCore, chat: &str) -> Vec<String> {
    entries(core, chat)
        .iter()
        .map(|entry| {
            let parts: Vec<String> = entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(format!("text {text:?}")),
                    MessagePart::Error { message, .. } => Some(format!("error {message:?}")),
                    _ => None,
                })
                .collect();
            let role = match entry.role {
                MessageRole::User => "user",
                _ => "assistant",
            };
            format!("{role} [{}] {}", entry.id, parts.join(" | "))
        })
        .collect()
}

async fn assemble() -> (EngineCore, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    (core, dir)
}

async fn start(core: &EngineCore, chat: &str, harness: HarnessId, id: &str, prompt: &str) {
    let project = project();
    if core.workspace.chat(chat).ok().flatten().is_none() {
        core.workspace
            .create_chat(
                chat,
                None,
                Some(&core.device_id),
                Some(config(harness)),
                Some(project.clone()),
            )
            .unwrap();
    }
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
                cwd: project,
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
}

/// Whether the session is at rest: no run in flight, no retry pending.
fn settled(core: &EngineCore, chat: &str) -> bool {
    let row = core.sessions.session_status(chat);
    let resting = row.as_ref().is_some_and(|s| {
        matches!(s.status, SessionStatus::Idle | SessionStatus::Errored)
            && s.last_turn_outcome
                .is_some_and(|o| o.retry.is_none_or(|retry| !retry.state.pending()))
    });
    resting && !core.sessions.turn_in_flight(chat)
}

async fn wait_settled(core: &EngineCore, chat: &str, limit: Duration) -> Duration {
    let began = Instant::now();
    // Past the first status change.
    tokio::time::sleep(Duration::from_millis(500)).await;
    while !settled(core, chat) {
        assert!(
            began.elapsed() < limit,
            "{chat}: not settled after {limit:?}: {:#?}\n{:#?}",
            core.sessions.session_status(chat),
            transcript(core, chat)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    began.elapsed()
}

fn report(core: &EngineCore, chat: &str, took: Duration) {
    let retried = std::fs::read_to_string(std::env::var("MOCK_LOG").unwrap_or_default())
        .map(|log| {
            log.lines()
                .filter(|l| l.contains("\"path\": \"fault\""))
                .count()
        })
        .unwrap_or(0);
    println!("    (faults served so far: {retried})");
    println!(
        "--- {chat}: settled after {:.1}s, row {:?}",
        took.as_secs_f32(),
        core.sessions
            .session_status(chat)
            .map(|s| (s.status, s.last_turn_outcome))
    );
    for line in transcript(core, chat) {
        println!("    {line}");
    }
}

fn last_assistant_text(core: &EngineCore, chat: &str) -> String {
    entries(core, chat)
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::Assistant)
        .map(|entry| {
            entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn transient_errors_retry_and_the_turn_finishes() {
    let (core, _dir) = assemble().await;
    for harness in harnesses() {
        for fault in ["529", "500", "drop"] {
            let chat = format!("retry-{}-{fault}", slug(harness));
            // A first turn, so the retry has a provider session to resume.
            set_faults(&[]);
            start(&core, &chat, harness, &format!("{chat}-u1"), "hello").await;
            wait_settled(&core, &chat, Duration::from_secs(120)).await;
            // Enough faults for the CLI's own retries to give up at least
            // once, and few enough for the engine's three retries to get
            // through (Claude Code spends two per try with one retry of its
            // own; a dropped stream it recovers from by itself).
            set_faults(&[fault; 4]);
            start(&core, &chat, harness, &format!("{chat}-u2"), "again").await;
            let took = wait_settled(&core, &chat, Duration::from_secs(300)).await;
            report(&core, &chat, took);
            let row = core.sessions.session_status(&chat).unwrap();
            let outcome = row.last_turn_outcome.unwrap();
            assert_eq!(
                outcome.status,
                halterio_proto::DoneStatus::Completed,
                "{chat}: the retried turn finished"
            );
            assert!(
                last_assistant_text(&core, &chat).contains("I can see"),
                "{chat}: a reply came after the retry"
            );
            let users = entries(&core, &chat)
                .iter()
                .filter(|entry| entry.role == MessageRole::User)
                .count();
            assert_eq!(users, 2, "{chat}: the retry wrote no user message");
            assert_eq!(faults_left(), 0, "{chat}: every fault was served");
        }
    }
    core.shutdown().await;
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn a_turn_that_never_starts_fails_after_the_start_timeout() {
    let (core, _dir) = assemble().await;
    for harness in harnesses() {
        let chat = format!("hang-{}", slug(harness));
        set_faults(&["hang"; 40]);
        start(&core, &chat, harness, &format!("{chat}-u1"), "hello").await;
        let took = wait_settled(&core, &chat, Duration::from_secs(600)).await;
        report(&core, &chat, took);
        let row = core.sessions.session_status(&chat).unwrap();
        assert_eq!(row.status, SessionStatus::Errored, "{chat}");
        assert!(
            transcript(&core, &chat)
                .iter()
                .any(|line| line.contains("didn’t start")),
            "{chat}: the timeout says so"
        );
        set_faults(&[]);
    }
    core.shutdown().await;
}

/// The CLI processes this test started, by pid.
fn cli_children(name: &str) -> Vec<i32> {
    let me = std::process::id().to_string();
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
        let ppid = after.split_whitespace().nth(1).unwrap_or("");
        let cmdline = std::fs::read_to_string(entry.path().join("cmdline")).unwrap_or_default();
        if ppid == me && cmdline.contains(name) {
            found.push(pid);
        }
    }
    found
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn a_harness_that_exits_mid_turn_fails_with_its_crash() {
    let (core, _dir) = assemble().await;
    for harness in harnesses() {
        let chat = format!("crash-{}", slug(harness));
        set_faults(&[]);
        start(&core, &chat, harness, &format!("{chat}-u1"), "hello").await;
        wait_settled(&core, &chat, Duration::from_secs(120)).await;
        set_faults(&["hang"; 4]);
        start(&core, &chat, harness, &format!("{chat}-u2"), "again").await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        let name = match harness {
            HarnessId::Codex => "codex",
            _ => "claude",
        };
        let pids = cli_children(name);
        println!("{chat}: killing {pids:?}");
        assert!(!pids.is_empty(), "{chat}: found the CLI");
        for pid in pids {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let took = wait_settled(&core, &chat, Duration::from_secs(60)).await;
        report(&core, &chat, took);
        let row = core.sessions.session_status(&chat).unwrap();
        assert_eq!(row.status, SessionStatus::Errored, "{chat}");
        assert!(
            row.last_turn_outcome.unwrap().retry.is_none(),
            "{chat}: a crash is not retried"
        );
        set_faults(&[]);
    }
    core.shutdown().await;
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn stop_while_starting_ends_the_turn() {
    let (core, _dir) = assemble().await;
    for harness in harnesses() {
        let chat = format!("stop-{}", slug(harness));
        set_faults(&["hang"; 4]);
        start(&core, &chat, harness, &format!("{chat}-u1"), "hello").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let stopped = core.sessions.interrupt(&chat).await.unwrap();
        let took = wait_settled(&core, &chat, Duration::from_secs(60)).await;
        report(&core, &chat, took);
        println!("{chat}: interrupt returned {stopped}");
        let row = core.sessions.session_status(&chat).unwrap();
        assert_eq!(row.status, SessionStatus::Idle, "{chat}");
        assert!(
            !core.sessions.has_run(&chat),
            "{chat}: nothing left running"
        );
        set_faults(&[]);
    }
    core.shutdown().await;
}
