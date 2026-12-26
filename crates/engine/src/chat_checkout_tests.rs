use std::path::{Path, PathBuf};

use super::*;

async fn git(cwd: &Path, args: &[&str]) {
    let output = tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .await
        .expect("git spawns");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Fixture {
    _dir: tempfile::TempDir,
    repos: Repos,
    project: PathBuf,
    worktree: PathBuf,
    branch: String,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]).await;
    std::fs::write(project.join("README.md"), "hello\n").unwrap();
    git(&project, &["add", "."]).await;
    git(&project, &["commit", "-qm", "init"]).await;
    let repos = Repos::with_worktrees_root(
        &dir.path().join("data"),
        "device-1",
        dir.path().join("worktrees"),
    );
    let made = repos.create_worktree(&project, "HEAD").await.unwrap();
    Fixture {
        repos,
        project,
        worktree: PathBuf::from(made.path),
        branch: made.branch,
        _dir: dir,
    }
}

async fn commit(cwd: &Path, file: &str, text: &str) {
    std::fs::write(cwd.join(file), text).unwrap();
    git(cwd, &["add", "."]).await;
    git(cwd, &["commit", "-qm", file]).await;
}

#[tokio::test]
async fn a_fresh_worktree_is_clean_and_safe_to_remove() {
    let f = fixture().await;
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    assert_eq!(checkout.kind, Kind::Worktree);
    assert_eq!(checkout.branch.as_deref(), Some(f.branch.as_str()));
    assert!(f.branch.starts_with("halterio/"));
    assert_eq!(checkout.base.as_ref().unwrap().r#ref, "main");
    assert_eq!(checkout.ahead, Some(0));
    assert_eq!(checkout.unmerged, Some(0));
    assert!(!checkout.dirty);
    assert_eq!(checkout.diff_stat.files, 0);
    assert_eq!(refusal(&checkout, &[], false), None);
}

#[tokio::test]
async fn uncommitted_and_lonely_work_is_kept_unless_forced() {
    let f = fixture().await;
    std::fs::write(f.worktree.join("draft.txt"), "a\nb\n").unwrap();
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    assert!(checkout.dirty);
    assert_eq!(checkout.diff_stat.files, 1);
    assert_eq!(checkout.diff_stat.insertions, 2);
    let why = refusal(&checkout, &[], false).unwrap();
    assert!(why.contains("uncommitted changes (1 file)"), "{why}");

    git(&f.worktree, &["add", "."]).await;
    git(&f.worktree, &["commit", "-qm", "draft"]).await;
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    assert!(!checkout.dirty);
    assert_eq!(checkout.ahead, Some(1));
    assert_eq!(checkout.unmerged, Some(1));
    assert_eq!(checkout.diff_stat.files, 1, "the branch's changes count");
    let why = refusal(&checkout, &[], false).unwrap();
    assert!(why.contains("1 commit on halterio/"), "{why}");
    assert!(why.contains("force: true"), "{why}");
    assert_eq!(refusal(&checkout, &[], true), None);
}

#[tokio::test]
async fn merged_or_cherry_picked_commits_are_not_lost() {
    let f = fixture().await;
    commit(&f.worktree, "one.txt", "1\n").await;
    git(&f.project, &["merge", "-q", "--ff-only", &f.branch]).await;
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    assert_eq!(checkout.ahead, Some(0), "the base moved up to the branch");
    assert_eq!(checkout.unmerged, Some(0));
    assert_eq!(refusal(&checkout, &[], false), None);

    commit(&f.worktree, "two.txt", "2\n").await;
    let head = f.repos.git(&["rev-parse", "HEAD"], Some(&f.worktree)).await.unwrap();
    commit(&f.project, "other.txt", "x\n").await;
    git(&f.project, &["cherry-pick", &head]).await;
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    assert_eq!(checkout.ahead, Some(1));
    assert_eq!(checkout.unmerged, Some(0), "cherry-picked onto main");
    assert_eq!(refusal(&checkout, &[], false), None);
}

#[tokio::test]
async fn a_commit_on_another_branch_is_not_lonely() {
    let f = fixture().await;
    commit(&f.worktree, "one.txt", "1\n").await;
    git(&f.worktree, &["branch", "keep-this"]).await;
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    assert_eq!(checkout.ahead, Some(1));
    assert_eq!(checkout.unmerged, Some(0));
}

#[tokio::test]
async fn the_project_checkout_is_never_removed() {
    let f = fixture().await;
    std::fs::write(f.project.join("README.md"), "changed\n").unwrap();
    let checkout = inspect(&f.repos, &f.project).await.unwrap();
    assert_eq!(checkout.kind, Kind::Project);
    assert_eq!(checkout.branch.as_deref(), Some("main"));
    assert!(checkout.dirty);
    assert_eq!(checkout.diff_stat.files, 1);
    assert_eq!(checkout.base, None);
    assert!(refusal(&checkout, &[], true).unwrap().contains("project checkout"));
}

#[tokio::test]
async fn a_shared_worktree_is_kept() {
    let f = fixture().await;
    let checkout = inspect(&f.repos, &f.worktree).await.unwrap();
    let why = refusal(&checkout, &["Beta".to_owned()], false).unwrap();
    assert!(why.contains("other chats still work in it: Beta"), "{why}");
}

#[tokio::test]
async fn a_removed_worktree_is_reported_gone() {
    let f = fixture().await;
    f.repos.delete_worktree(&f.project, &f.worktree).await.unwrap();
    let error = inspect(&f.repos, &f.worktree).await.unwrap_err();
    assert!(error.contains("no longer exists"), "{error}");
}

#[tokio::test]
async fn a_projectless_chat_is_read_in_this_hosts_scratch_folder() {
    let f = fixture().await;
    // createChat names the folder with `~`; the host keeps it in its data dir.
    let cwd = crate::repos::chat_cwd_path(
        "~/.halterio/scratch/2026-11-08-86b0e729",
        &f.repos.scratch_root(),
    )
    .unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let error = inspect(&f.repos, &cwd).await.unwrap_err();
    assert_eq!(error, format!("{} is not a git checkout", cwd.display()));
    git(&cwd, &["init", "-q", "-b", "main"]).await;
    commit(&cwd, "notes.md", "hi\n").await;
    let checkout = inspect(&f.repos, &cwd).await.unwrap();
    assert_eq!(checkout.kind, Kind::Project);
    assert_eq!(checkout.branch.as_deref(), Some("main"));
}
