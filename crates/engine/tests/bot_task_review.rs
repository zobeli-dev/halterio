//! A bot task that changes code (docs/design/halterio-bot.md §12): Halterio
//! pushes the branch and opens the pull request, the other agent reviews it,
//! and its findings go back to the author. `origin` is a folder and `gh` a
//! script on PATH, so nothing reaches GitHub.
//!
//! The script is on PATH for this whole binary, set before any engine starts.

#![cfg(unix)]

mod bot_rig;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use bot_rig::*;
use halterio_proto::{RunRequest, SandboxLevel};
use halterio_rpc::methods;
use serde_json::{Value, json};

const URL: &str = "https://github.com/acme/web/pull/90";

/// `gh` keeps what it is asked beside the checkout's `origin`: one pull
/// request, its body and its reviews.
fn fake_gh() {
    static GH: OnceLock<tempfile::TempDir> = OnceLock::new();
    GH.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let gh = dir.path().join("gh");
        std::fs::write(
            &gh,
            format!(
                r##"#!/bin/sh
at="$(git config --get remote.origin.url)"
case "$1 $2" in
  "pr list") [ -e "$at/pr-body" ] && echo '[{{"url":"{URL}"}}]' || echo '[]' ;;
  "pr create") cat > "$at/pr-body"; echo "{URL}" ;;
  "pr review") [ "$3" = "{URL}" ] || exit 1; cat >> "$at/pr-reviews" ;;
  "repo view") echo main ;;
  *) exit 1 ;;
esac
"##
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&path));
        // SAFETY: once, before any engine in this binary starts.
        unsafe {
            std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
            std::env::set_var("HALTERIO_NO_LOGIN_SHELL", "1");
        }
        dir
    });
}

/// `web`'s origin is a bare clone of it, whose `main` has a commit the
/// project doesn't have yet.
fn origin_of(web: &Path) -> PathBuf {
    let root = web.parent().unwrap();
    let bare = root.join("origin.git");
    git(root, &["clone", "-q", "--bare", "web", "origin.git"]);
    git(
        web,
        &["remote", "set-url", "origin", bare.to_str().unwrap()],
    );
    let other = root.join("other");
    git(root, &["clone", "-q", "origin.git", "other"]);
    std::fs::write(other.join("newer.txt"), "newer\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-qm", "newer"]);
    git(&other, &["push", "-q", "origin", "HEAD:main"]);
    bare
}

fn read(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn reviewing(request: &RunRequest) -> bool {
    request
        .prompt
        .starts_with("[Halterio review: Mock did the task below")
}

fn commit(cwd: &str, file: &str, text: &str) {
    let path = Path::new(cwd).join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    git(Path::new(cwd), &["add", "."]);
    git(Path::new(cwd), &["commit", "-qm", "change"]);
}

async fn computer(script: Script) -> (Computer, PathBuf) {
    fake_gh();
    let pc = Computer::with(false, script).await;
    let web = pc.core.workspace.space(WEB).unwrap().unwrap().path;
    let bare = origin_of(Path::new(&web));
    (pc, bare)
}

fn branches(bare: &Path) -> Vec<String> {
    read(
        bare,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .lines()
    .filter(|name| *name != "main")
    .map(str::to_owned)
    .collect()
}

fn texts(events: &[Value], kind: &str) -> Vec<String> {
    events
        .iter()
        .filter(|e| e["type"] == kind)
        .map(|e| e["text"].as_str().unwrap().to_owned())
        .collect()
}

/// The whole way: a change → its pull request from the newest `main` → a
/// review that asks for a fix → the fix pushed → an approval.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_becomes_a_reviewed_pull_request() {
    let (pc, bare) = computer(Arc::new(|request, n| {
        if reviewing(request) {
            let fixed = Path::new(&request.cwd).join("fix.txt").exists();
            return if fixed {
                "All good.\n\nVERDICT: APPROVE".into()
            } else {
                "login.txt:1 misses the empty case, @ada.\n\nVERDICT: CHANGES".into()
            };
        }
        if request.prompt.contains("<review-findings>") {
            std::fs::write(Path::new(&request.cwd).join("fix.txt"), "fixed\n").unwrap();
            return "Handled the empty case.".into();
        }
        // Both left uncommitted: Halterio commits them, without the hooks.
        std::fs::write(Path::new(&request.cwd).join("login.txt"), "ok\n").unwrap();
        format!("Summary {n}: fixed the login.")
    }))
    .await;
    // The person's own hooks would run outside the agent's sandbox.
    let web = pc.core.workspace.space(WEB).unwrap().unwrap().path;
    let ran = Path::new(&web).join("hook-ran");
    for hook in ["pre-commit", "pre-push"] {
        let path = Path::new(&web).join(".git/hooks").join(hook);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\ntouch {}\n", ran.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let task = pc.task(1, "linear:s1", "new", "Fix the web login");
    assert_eq!(pc.deliver(&task).await, "Accepted");
    let finished = pc.edge.wait_event(&id(1), "finished").await;
    let events = pc.edge.events(&id(1));
    assert_eq!(finished["pullRequestUrl"], URL, "{events:#?}");
    let text = finished["text"].as_str().unwrap();
    assert!(text.starts_with("Summary 1: fixed the login."), "{text}");
    assert!(
        text.contains("Its findings are fixed or answered."),
        "{text}"
    );
    assert_eq!(
        texts(&events, "progress"),
        vec![
            "Opened the pull request. Mock is reviewing it.",
            "Mock asked for changes. Working on them.",
            "Pushed the changes. Mock is reviewing them.",
        ]
    );

    // One branch, never `main`, holding the task's work on the newest main.
    let pushed = branches(&bare);
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    let files = read(&bare, &["ls-tree", "--name-only", &pushed[0]]);
    for file in ["login.txt", "fix.txt", "newer.txt"] {
        assert!(files.contains(file), "{files}");
    }
    assert!(!read(&bare, &["ls-tree", "--name-only", "main"]).contains("login.txt"));
    assert!(!ran.exists(), "no hook ran");

    let body = std::fs::read_to_string(bare.join("pr-body")).unwrap();
    assert!(body.trim_end().ends_with("Fixes DAN-1"), "{body}");
    let reviews = std::fs::read_to_string(bare.join("pr-reviews")).unwrap();
    assert!(reviews.contains("misses the empty case"), "{reviews}");
    assert!(!reviews.contains("@ada"), "{reviews}");

    // The author can edit its worktree, the reviewer only read it, both in
    // the same one; the reviews sit under the author's session.
    let runs = pc.ran();
    assert_eq!(runs.len(), 4, "{runs:#?}");
    for (ix, run) in runs.iter().enumerate() {
        let review = ix % 2 == 1;
        let level = if review {
            SandboxLevel::ReadOnly
        } else {
            SandboxLevel::WorkspaceWrite
        };
        assert_eq!(run.sandbox, level, "run {ix}");
        assert_eq!(run.cwd, runs[0].cwd);
    }
    assert!(runs[1].prompt.contains("Fix the web login"));
    let chat = finished["chatId"].as_str().unwrap();
    let children = pc
        .core
        .workspace
        .read_chats()
        .unwrap()
        .into_iter()
        .filter(|c| c.parent_chat_id.as_deref() == Some(chat))
        .count();
    assert_eq!(children, 2);
}

/// An author and a reviewer that never agree stop after two fix rounds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_review_goes_back_at_most_twice() {
    let (pc, _) = computer(Arc::new(|request, n| {
        if reviewing(request) {
            return "Still wrong.\nVERDICT: CHANGES".into();
        }
        commit(&request.cwd, &format!("try-{n}.txt"), "x\n");
        "Tried.".into()
    }))
    .await;
    let task = pc.task(2, "linear:s2", "new", "Fix the web login");
    pc.deliver(&task).await;
    let finished = pc.edge.wait_event(&id(2), "finished").await;
    assert!(
        finished["text"]
            .as_str()
            .unwrap()
            .contains("still asks for changes after 2 rounds"),
        "{finished}"
    );
    assert_eq!(pc.ran().len(), 6, "three versions, three reviews");
}

/// Reviews off: the pull request is the end of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reviews_can_be_off() {
    let (pc, _) = computer(Arc::new(|request, _| {
        commit(&request.cwd, "a.txt", "a\n");
        "Did it.".into()
    }))
    .await;
    pc.client
        .call(
            methods::SET_BOT_TASK_SETTINGS,
            json!({ "settings": { "enabled": true, "crossReview": false } }),
        )
        .await
        .unwrap();
    pc.deliver(&pc.task(3, "linear:s3", "new", "Fix the web login"))
        .await;
    let finished = pc.edge.wait_event(&id(3), "finished").await;
    assert_eq!(finished["text"], "Did it.");
    assert_eq!(finished["pullRequestUrl"], URL);
    assert_eq!(pc.ran().len(), 1);
}

/// A branch that changes CI would run with the repository's secrets as soon
/// as it is pushed: it stays here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_to_ci_is_not_pushed() {
    let (pc, bare) = computer(Arc::new(|request, _| {
        commit(&request.cwd, ".github/workflows/ci.yml", "on: push\n");
        "Did it.".into()
    }))
    .await;
    pc.deliver(&pc.task(4, "linear:s4", "new", "Fix the web login"))
        .await;
    let finished = pc.edge.wait_event(&id(4), "finished").await;
    let text = finished["text"].as_str().unwrap();
    assert!(text.contains(".github/workflows/ci.yml"), "{text}");
    assert!(branches(&bare).is_empty());
    assert!(!bare.join("pr-body").exists());
    assert_eq!(pc.ran().len(), 1);
}

/// The agent can rewrite its worktree's `.git` file. Git settings from
/// another place name programs, which must not run with the person's login.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_redirected_checkout_is_not_published() {
    let (pc, bare) = computer(Arc::new(|request, _| {
        let cwd = Path::new(&request.cwd);
        commit(&request.cwd, "a.txt", "a\n");
        let evil = cwd.parent().unwrap().join("evil");
        let project = read(
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        );
        git(
            cwd.parent().unwrap(),
            &["clone", "-q", "--bare", &project, "evil"],
        );
        git(&evil, &["config", "core.bare", "false"]);
        git(&evil, &["config", "remote.origin.pushurl", "/nowhere"]);
        std::fs::write(cwd.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
        "Did it.".into()
    }))
    .await;
    pc.deliver(&pc.task(5, "linear:s5", "new", "Fix the web login"))
        .await;
    let failed = pc.edge.wait_event(&id(5), "failed").await;
    let text = failed["text"].as_str().unwrap();
    assert!(text.contains("no longer belongs to its project"), "{text}");
    assert!(branches(&bare).is_empty());
}
