//! A `gh pr create` links its pull request, from the URL it printed or, when a
//! harness reports no output, from what `gh pr view` finds where it ran. The
//! sweep then fills in its state. `gh` is a script on PATH, so nothing reaches
//! GitHub.
//!
//! These tests set PATH, so this binary has no others beside them. The live one
//! runs a real agent:
//! HALTERIO_TEST_HARNESS=claude HALTERIO_TEST_MODEL=claude-haiku-4-5 cargo test -p halterio-engine --test session_pull_request_links -- --ignored --nocapture

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use halterio_doc::SessionCommandPayload;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{ClaudeHarness, CodexHarness, Harness};
use halterio_proto::session_pull_requests::{PullRequestLinkSource, SessionPullRequest};
use halterio_proto::{
    ChangeRequestState, ChatConfig, HarnessId, RunRequest, SandboxLevel,
};

const URL: &str = "https://github.com/acme/app/pull/90";

/// A `gh` that opens pull request 90 and then finds it, first on PATH, merged
/// once a file named `merged` sits beside its folder. Returns its folder.
fn fake_gh(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        format!(
            r##"#!/bin/sh
case "$1 $2" in
  "pr create") echo "{URL}" ;;
  "pr view")
    state=OPEN
    [ -e "{merged}" ] && state=MERGED
    printf '%s\n' '{{"number":90,"title":"Attach it","url":"{URL}","state":"'"$state"'","baseRefName":"main","headRefName":"feature","updatedAt":"'"$(date -u +%Y-%m-%dT%H:%M:%SZ)"'","isCrossRepository":false,"headRepositoryOwner":{{"login":"acme"}}}}' ;;
  *) exit 1 ;;
esac
"##,
            merged = dir.join("merged").display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(bin.clone()).chain(std::env::split_paths(&path));
    // SAFETY: set before the engine starts, and nothing else in this binary
    // reads the environment concurrently.
    unsafe {
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        std::env::set_var("HALTERIO_NO_LOGIN_SHELL", "1");
    }
    bin
}

fn links(core: &EngineCore, chat: &str) -> Vec<SessionPullRequest> {
    core.workspace
        .sidebar_preferences_snapshot()
        .pull_requests
        .into_iter()
        .filter(|link| link.session_id == chat)
        .collect()
}

/// Wait for `chat`'s link to be made and read, then check it.
async fn assert_linked_and_read(core: &EngineCore, chat: &str, seconds: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    while links(core, chat).first().is_none_or(|link| link.summary.is_none()) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no read link: {:#?}\nevents: {:#?}",
            links(core, chat),
            core.sessions.subscribe(chat, 0).map(|(events, _)| events),
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let links = links(core, chat);
    assert_eq!(links.len(), 1, "{links:#?}");
    assert_eq!(links[0].url, URL);
    assert_eq!(links[0].source, PullRequestLinkSource::Created);
    let summary = links[0].summary.as_ref().unwrap();
    assert_eq!(summary.state, ChangeRequestState::Open);
    assert_eq!(summary.title, "Attach it");
}

#[tokio::test]
async fn a_create_with_no_output_links_what_gh_finds_in_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    fake_gh(dir.path());
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    for chat in ["here", "after-cd", "elsewhere"] {
        core.workspace
            .create_chat(chat, None, Some(&core.device_id), None, Some("/tmp".into()))
            .unwrap();
    }
    let cwd = dir.path().to_str().unwrap();
    let finished = core.session_pull_requests.clone();

    finished.note_command("here", cwd, "gh pr create --fill", None);
    assert_linked_and_read(&core, "here", 10).await;

    // Agents often `cd` to the session's own folder first.
    let cd = format!("cd {cwd}\ngh pr create --fill");
    finished.note_command("after-cd", "/tmp", &cd, None);
    assert_linked_and_read(&core, "after-cd", 10).await;

    // Aimed at another repo, the folder's pull request isn't the one it opened.
    finished.note_command("elsewhere", cwd, "gh pr create --repo=acme/other --fill", None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(links(&core, "elsewhere"), []);
    core.shutdown().await;
}

/// The real sweep rereads an open pull request once a minute, so this takes
/// that long:
/// cargo test -p halterio-engine --test session_pull_request_links -- --ignored a_merge_settles
#[tokio::test]
#[ignore = "waits for the sweep's one-minute cadence"]
async fn a_merge_settles_the_session() {
    let dir = tempfile::tempdir().unwrap();
    fake_gh(dir.path());
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_chat("here", None, Some(&core.device_id), None, Some("/tmp".into()))
        .unwrap();
    let cwd = dir.path().to_str().unwrap();
    core.session_pull_requests
        .note_command("here", cwd, "gh pr create --fill", None);
    assert_linked_and_read(&core, "here", 10).await;
    assert!(!core.workspace.chat("here").unwrap().unwrap().archived);

    std::fs::write(dir.path().join("merged"), "").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    while !core.workspace.chat("here").unwrap().unwrap().archived {
        assert!(tokio::time::Instant::now() < deadline, "{:#?}", links(&core, "here"));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let link = links(&core, "here").remove(0);
    assert_eq!(link.summary.unwrap().state, ChangeRequestState::Merged);
    core.shutdown().await;
}

#[tokio::test]
#[ignore = "uses real model quota; select harness and inexpensive model explicitly"]
async fn a_real_agent_running_gh_pr_create_links_it() {
    let name = std::env::var("HALTERIO_TEST_HARNESS").expect("select harness");
    let model = std::env::var("HALTERIO_TEST_MODEL").ok();
    let harness: Arc<dyn Harness> = match name.as_str() {
        "claude" => Arc::new(ClaudeHarness::new()),
        "codex" => Arc::new(CodexHarness::new()),
        _ => panic!("this test is for the harnesses whose commands it can name"),
    };
    let dir = tempfile::tempdir().unwrap();
    let gh = fake_gh(dir.path()).join("gh");
    let id = harness.id();
    let registry = HarnessRegistry::new();
    registry.register(harness);
    let core =
        EngineCore::assemble(&dir.path().join("engine"), Arc::new(registry), id, None).unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir(&cwd).unwrap();
    let cwd = cwd.to_str().unwrap().to_owned();
    core.workspace
        .create_space("audit", &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat("audit", Some("audit"), None, None, None)
        .unwrap();
    core.workspace
        .set_chat_config(
            "audit",
            &ChatConfig {
                account: None,
                harness: id,
                model: model.clone(),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::DangerFullAccess,
            },
        )
        .unwrap();
    // The full path to `gh`: a login shell puts the real one first on PATH. The
    // shape agents use: a `cd` first, then a step after the create that fails,
    // as `gh pr checks` does while checks run.
    let prompt = format!(
        "This is an automated test in a disposable folder. Run exactly `cd {cwd} && {gh} pr create \
         --fill && {gh} pr checks` once with your shell tool. It is meant to exit with an error. \
         Then reply DONE.",
        gh = gh.display()
    );
    core.doc_host
        .queue_command(
            "audit",
            SessionCommandPayload::Run {
                message_id: "opening".into(),
                request: RunRequest {
                    account: None,
                    mcp: None,
                    prompt,
                    harness: Some(id),
                    model,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd,
                    sandbox: SandboxLevel::DangerFullAccess,
                    auto_approve: true,
                    attachments: vec![],
                    worktree: None,
                    resume: None,
                    env: Default::default(),
                },
            },
        )
        .unwrap();
    assert_linked_and_read(&core, "audit", 180).await;
    println!("{name}: linked {URL}");
    core.shutdown().await;
}
