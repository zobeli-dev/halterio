//! Live check of IM17 against the REAL Claude Code CLI. Ignored by default.
//! Claude talks to the fake model server (`scripts/fake-model-server.py`; no
//! account), which answers "use a tool" with one shell call: the command in
//! `$MOCK_SHELL_COMMAND`.
//!
//! ```text
//! MOCK_SHELL_COMMAND='printf "var=%s\n" "$IM17_LIVE" > agent-env.txt; ls -a >> agent-env.txt' \
//!   scripts/fake-model-server.py 8765 &
//! ANTHROPIC_BASE_URL=http://127.0.0.1:8765 ANTHROPIC_API_KEY=unused \
//!   cargo test -p halterio-engine --test worktree_env_live -- --ignored --nocapture
//! ```
//!
//! The session starts the way the composer starts one in a new worktree: a
//! Run command carrying a `WorktreeSpec`, materialized by the host. The
//! project has an untracked `.env` named by `.worktreeinclude`, and a project
//! variable. The agent's own shell must see both: the file in its worktree,
//! the variable in its environment.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use halterio_doc::{MessageRole, MessageStatus, SessionCommandPayload};
use halterio_engine::{EngineCore, default_registry};
use halterio_proto::{HarnessId, RunRequest, SandboxLevel, WorktreeSpec};
use halterio_rpc::methods;

const CHAT: &str = "im17-live";
const SPACE: &str = "space-im17-live";

fn git(cwd: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the real Claude Code CLI and a fake model server; see the module docs"]
async fn an_agent_in_a_new_worktree_sees_the_copied_env_and_the_project_variable() {
    let tmp = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HALTERIO_WORKTREES_DIR", tmp.path().join("worktrees")) };
    let repo = tmp.path().join("shop");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "# shop\n").unwrap();
    std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(repo.join(".worktreeinclude"), ".env*\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    std::fs::write(
        repo.join(".env"),
        "DATABASE_URL=postgres://localhost/shop\n",
    )
    .unwrap();
    let repo_path = repo.to_string_lossy().to_string();

    let data = tmp.path().join("data");
    let core = EngineCore::assemble(
        &data,
        Arc::new(default_registry()),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    let client = halterio_rpc::memory_client(core.rpc_service());
    core.workspace
        .create_space(SPACE, &core.device_id, &repo_path, None, true)
        .unwrap();
    client
        .call(
            methods::SET_PROJECT_VARIABLES,
            serde_json::json!({
                "spaceId": SPACE,
                "set": [{"name": "IM17_LIVE", "value": "set-for-the-agent"}],
            }),
        )
        .await
        .unwrap();
    client
        .call(
            methods::MUTATE,
            serde_json::json!({"op": "createChat", "chatId": CHAT, "deviceId": core.device_id}),
        )
        .await
        .unwrap();
    core.workspace.rename_chat(CHAT, "Live IM17").unwrap();

    let command = core
        .doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: RunRequest {
                    account: None,
                    mcp: None,
                    prompt: "Please use a tool".into(),
                    harness: Some(HarnessId::ClaudeCode),
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: repo_path.clone(),
                    sandbox: SandboxLevel::DangerFullAccess,
                    auto_approve: true,
                    attachments: Vec::new(),
                    resume: None,
                    worktree: Some(WorktreeSpec {
                        repo_path: repo_path.clone(),
                        base: "main".into(),
                        space_id: Some(SPACE.into()),
                    }),
                    env: Default::default(),
                },
                message_id: "m1".into(),
            },
        )
        .unwrap();

    let done = tokio::time::timeout(Duration::from_secs(240), async {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let entries = core
                .doc_host
                .open(CHAT)
                .ok()
                .and_then(|h| h.doc().read_entries().ok())
                .unwrap_or_default();
            if entries.iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            }) && !core.sessions.turn_in_flight(CHAT)
            {
                return;
            }
        }
    })
    .await;
    assert!(done.is_ok(), "the turn didn't finish");

    let cwd = PathBuf::from(
        core.workspace
            .chat(CHAT)
            .unwrap()
            .unwrap()
            .cwd
            .expect("the session has a cwd"),
    );
    println!("session cwd: {}", cwd.display());
    assert_ne!(cwd, repo, "the session runs in a new worktree");
    assert!(cwd.join(".git").is_file(), "a linked worktree");

    let handoff = core
        .project_actions
        .take_setup_handoff(&command, CHAT)
        .expect("the setup handoff");
    let report = handoff.worktree_include.expect("an include report");
    println!("session note: {}", report.note().unwrap());
    assert_eq!(report.copied, vec![".env"]);

    let seen = std::fs::read_to_string(cwd.join("agent-env.txt"))
        .expect("the agent's shell call wrote agent-env.txt");
    println!("agent-env.txt:\n{seen}");
    assert!(seen.contains("var=set-for-the-agent"), "{seen}");
    assert!(seen.lines().any(|line| line == ".env"), "{seen}");
    assert_eq!(
        std::fs::read_to_string(cwd.join(".env")).unwrap(),
        "DATABASE_URL=postgres://localhost/shop\n"
    );
}
