//! Live check of plan Q10 against the REAL Claude Code, Codex and opencode
//! CLIs: sessions those CLIs recorded are imported, then the chat's next turn
//! runs through Halterio's own drivers and must continue the CLI's native
//! session. Ignored by default. It needs the three CLIs, their stores under
//! `$HOME` holding the sessions named below, and each CLI pointed at a fake
//! model server that answers with how many user messages it was sent
//! (`scripts/fake-model-server.py`; no account, no sign-in):
//!
//! ```text
//! HOME=/path/to/recording-home ANTHROPIC_BASE_URL=http://127.0.0.1:8765 \
//!   ANTHROPIC_API_KEY=unused MOCK_KEY=unused \
//!   HALTERIO_IMPORT_LIVE="claude-code=<id>,codex=<id>,opencode=<id>" \
//!   cargo test -p halterio-engine --test cli_session_import_live -- --ignored --nocapture
//! ```
//!
//! Recording such sessions (how the fixtures were made): run the server
//! (`MOCK_LOG=… scripts/fake-model-server.py 8765`), give Codex a provider in
//! `$HOME/.codex/config.toml` (`model = "mock-model"`, `model_provider =
//! "mock"`, `[model_providers.mock]` with `base_url =
//! "http://127.0.0.1:8765/v1"`, `wire_api = "responses"`, `env_key =
//! "MOCK_KEY"`) and opencode one in `$HOME/.config/opencode/opencode.json`
//! (`provider.mock` with `npm: "@ai-sdk/openai-compatible"` and the same
//! `baseURL`, `model: "mock/mock-model"`), then in a project folder run
//! `claude -p "Please use a tool to write notes.txt"`, `codex exec …` and
//! `opencode run …`, and once more each with `--resume <id>`, `codex exec
//! resume <id> …` and `opencode run --session <id> …`.
//!
//! A resumed session sends the CLI's own history, so the fake model counts
//! the session's user messages plus this one; a fresh session would count
//! one. Run it on the CLIs' own stores, not a copy: Codex records each
//! rollout's absolute path (`state_5.sqlite`) and appends to that file.

use std::sync::Arc;
use std::time::Duration;

use halterio_doc::{MessagePart, MessageRole};
use halterio_engine::session_import::{self, ImportTarget};
use halterio_engine::{EngineCore, default_registry};
use halterio_proto::{HarnessId, RunRequest, SandboxLevel, SessionStatus};

fn reply(core: &EngineCore, chat: &str) -> Option<String> {
    let entries = core.doc_host.open(chat).ok()?.doc().read_entries().ok()?;
    let last = entries.last()?;
    (last.role == MessageRole::Assistant).then(|| {
        last.parts
            .iter()
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                MessagePart::Error { message, .. } => Some(message.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[tokio::test]
#[ignore = "needs the real CLIs and a fake model server; see the module docs"]
async fn imported_sessions_continue_natively_in_the_real_clis() {
    let spec = std::env::var("HALTERIO_IMPORT_LIVE").expect("HALTERIO_IMPORT_LIVE");
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    let stores = session_import::Stores::from_env();
    let listed = session_import::list(&stores, None, &Default::default());
    println!("listed {} sessions", listed.sessions.len());
    for pair in spec.split(',') {
        let (slug, id) = pair.split_once('=').expect("harness=session");
        let harness = HarnessId::from_slug(slug).expect("harness slug");
        assert!(
            listed
                .sessions
                .iter()
                .any(|s| s.harness == harness && s.session_id == id),
            "{slug} {id} not listed"
        );
        let loaded = session_import::load(&stores, harness, id, &core.device_id).unwrap();
        let before = loaded.entries.len();
        let asked = loaded
            .entries
            .iter()
            .filter(|e| e.role == MessageRole::User)
            .count();
        let cwd = loaded.session.cwd.clone();
        let chat_id = format!("live-{slug}");
        let chat = session_import::import(
            ImportTarget {
                workspace: &core.workspace,
                doc_host: &core.doc_host,
            },
            &chat_id,
            None,
            loaded,
        )
        .unwrap();
        let model = chat.config.as_ref().and_then(|c| c.model.clone());
        println!("{slug}: imported {before} entries, model {model:?}, cwd {cwd}");
        core.sessions
            .dispatch(
                &chat_id,
                harness,
                RunRequest {
                    account: None,
                    mcp: None,
                    prompt: "Do you remember what we did?".into(),
                    harness: Some(harness),
                    model,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: cwd.clone(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: true,
                    resume: None,
                    attachments: vec![],
                    worktree: None,
                    env: Default::default(),
                },
                Some(format!("{slug}-u")),
            )
            .await
            .unwrap();
        let text = tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let idle = core
                    .sessions
                    .session_status(&chat_id)
                    .is_some_and(|s| s.status == SessionStatus::Idle)
                    && !core.sessions.turn_in_flight(&chat_id);
                if idle && let Some(text) = reply(&core, &chat_id) {
                    return text;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{slug} turn timed out"));
        println!("{slug}: replied {text:?}");
        let expected = format!("I can see {} user message(s)", asked + 1);
        assert!(
            text.contains(&expected),
            "{slug} did not continue its native session ({expected}): {text}"
        );
        let row = core.workspace.chat(&chat_id).unwrap().unwrap();
        assert_eq!(
            row.harness_session_id.as_deref(),
            Some(id),
            "{slug} kept its session id"
        );
        // The CLI's own store has the new turn: the terminal sees it too.
        let reloaded = session_import::load(&stores, harness, id, &core.device_id).unwrap();
        assert!(
            reloaded.entries.len() >= before + 2,
            "{slug}: the CLI's store has {} entries, had {before}",
            reloaded.entries.len()
        );
    }
    // Switch the imported Claude Code chat to Codex: the real Claude CLI
    // writes the handoff summary through its text-only path, and Codex
    // starts from the brief.
    if spec.contains("claude-code=") && spec.contains("codex=") {
        let chat_id = "live-claude-code";
        let cwd = core.workspace.chat(chat_id).unwrap().unwrap().cwd.unwrap();
        core.sessions
            .dispatch(
                chat_id,
                HarnessId::Codex,
                RunRequest {
                    account: None,
                    mcp: None,
                    prompt: "Take it from here.".into(),
                    harness: Some(HarnessId::Codex),
                    model: Some("mock-model".into()),
                    reasoning: None,
                    model_options: Default::default(),
                    cwd,
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: true,
                    resume: None,
                    attachments: vec![],
                    worktree: None,
                    env: Default::default(),
                },
                Some("switch-u".into()),
            )
            .await
            .unwrap();
        let card = tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let entries = core
                    .doc_host
                    .open(chat_id)
                    .unwrap()
                    .doc()
                    .read_entries()
                    .unwrap();
                let card = entries
                    .iter()
                    .flat_map(|e| e.parts.clone())
                    .find_map(|p| match p {
                        MessagePart::Handoff { brief, .. } => Some(brief),
                        _ => None,
                    });
                let idle = core
                    .sessions
                    .session_status(chat_id)
                    .is_some_and(|s| s.status == SessionStatus::Idle);
                if idle && let Some(card) = card {
                    return card;
                }
            }
        })
        .await
        .expect("handoff turn timed out");
        println!("handoff card: {card:#?}");
        assert_eq!(
            card.summary_by.as_deref(),
            Some("claude-code"),
            "Claude wrote the summary"
        );
        assert!(card.summary.as_deref().is_some_and(|s| !s.is_empty()));
        assert_eq!(card.goal, "Please use a tool to write notes.txt");
        let reply = reply(&core, chat_id).unwrap_or_default();
        println!("codex after the handoff: {reply:?}");
        // Codex answered after the brief (what it says is the fake model's).
        assert!(!reply.trim().is_empty());
    }
    core.shutdown().await;
}
