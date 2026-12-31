//! The git checks against a real repository and its bare origin.

use halterio_proto::chat_continuation::RefusalCode;

use super::super::test_git::{self, Origin, commit, git, origin, output, refs};
use super::*;

const AROUND: Around<'static> = Around {
    source_name: "Mac mini",
    at_work: None,
    push: PushBy::Agent,
};

/// [`check`], which must leave `cwd`'s refs, files and index as they were.
async fn look(cwd: &Path) -> Checked<Checkout> {
    look_around(cwd, None, &AROUND).await
}

async fn look_around(cwd: &Path, expected: Option<&str>, around: &Around<'_>) -> Checked<Checkout> {
    let state = || {
        (
            refs(cwd),
            git(cwd, &["status", "--porcelain", "--ignored"]),
            git(cwd, &["stash", "list"]),
            // What the person fetched last, for their next merge.
            std::fs::read_to_string(cwd.join(".git/FETCH_HEAD")).ok(),
        )
    };
    let before = state();
    let found = check(cwd, expected, around).await;
    assert_eq!(before, state(), "the source is as it was");
    found
}

async fn refused(cwd: &Path) -> ContinuationRefusal {
    look(cwd).await.expect_err("refused")
}

fn rig() -> (tempfile::TempDir, Origin) {
    let dir = tempfile::tempdir().unwrap();
    let origin = origin(dir.path());
    (dir, origin)
}

#[tokio::test]
async fn a_clean_pushed_checkout_passes() {
    let (_dir, o) = rig();
    let found = look(&o.project).await.unwrap();
    assert_eq!(
        found,
        Checkout {
            root: o.project.to_string_lossy().into_owned(),
            subfolder: None,
            branch: Some("main".into()),
            commit: git(&o.project, &["rev-parse", "HEAD"]),
            origin: o.bare.to_string_lossy().into_owned(),
            submodules: false,
            hidden_edits: 0,
        }
    );
    // The commit an earlier look found.
    let expected = Some(found.commit.as_str());
    look_around(&o.project, expected, &AROUND).await.unwrap();
    let moved = look_around(&o.project, Some(&"0".repeat(40)), &AROUND).await;
    assert_eq!(moved.unwrap_err().code, RefusalCode::CheckoutChanged);
}

#[tokio::test]
async fn a_folder_without_a_commit_refuses() {
    let (dir, o) = rig();
    let gone = check(&o.project.join("nope"), None, &AROUND).await;
    assert_eq!(gone.unwrap_err().code, RefusalCode::FolderGone);

    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let not_git = check(&plain, None, &AROUND).await;
    assert_eq!(not_git.unwrap_err().code, RefusalCode::NotGit);
    // A repository git can't read isn't the same as none.
    std::fs::write(plain.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    let broken = check(&plain, None, &AROUND).await.unwrap_err();
    assert_eq!(broken.code, RefusalCode::CheckoutUnreadable);
    assert!(
        broken.message.contains("not a git repository"),
        "{broken:?}"
    );

    let new = dir.path().join("new");
    std::fs::create_dir(&new).unwrap();
    git(&new, &["init", "-q", "-b", "main"]);
    let unborn = check(&new, None, &AROUND).await;
    assert_eq!(unborn.unwrap_err().code, RefusalCode::NoCommits);
}

#[tokio::test]
async fn an_operation_in_progress_refuses_also_with_a_clean_status() {
    let (_dir, o) = rig();
    let p = &o.project;
    let first = git(p, &["rev-parse", "HEAD"]);
    commit(p, "two", "2");
    git(p, &["push", "-q"]);
    let status = || git(p, &["status", "--porcelain"]);

    git(p, &["bisect", "start"]);
    assert_eq!(status(), "", "a bisect alone shows nothing");
    let refusal = refused(p).await;
    assert_eq!(refusal.code, RefusalCode::GitInProgress);
    assert!(
        refusal.message.contains("in the middle of a bisect"),
        "{refusal:?}"
    );
    git(p, &["bisect", "reset"]);
    look(p).await.unwrap();

    // A merge that changes nothing, waiting for its commit.
    git(p, &["checkout", "-qb", "side", &first]);
    commit(p, "two", "2");
    // Its own words: made in the same second, it would be main's own commit.
    git(p, &["commit", "-q", "--amend", "-m", "two, on side"]);
    git(p, &["checkout", "-q", "main"]);
    git(p, &["merge", "--no-commit", "--no-ff", "side"]);
    assert_eq!(status(), "", "nor does this merge");
    let refusal = refused(p).await;
    assert_eq!(refusal.code, RefusalCode::GitInProgress);
    assert!(refusal.message.contains("a merge"), "{refusal:?}");
    git(p, &["merge", "--abort"]);

    // Each of the others stops on a conflict.
    git(p, &["checkout", "-qb", "other", &first]);
    let other = commit(p, "two", "other");
    git(p, &["checkout", "-q", "main"]);
    for (start, abort, name) in [
        (vec!["rebase", "other"], "rebase", "a rebase"),
        (vec!["rebase", "--apply", "other"], "rebase", "a rebase"),
        (
            vec!["cherry-pick", other.as_str()],
            "cherry-pick",
            "a cherry-pick",
        ),
    ] {
        assert!(!output(p, &start).status.success(), "{start:?} conflicts");
        let refusal = refused(p).await;
        assert_eq!(refusal.code, RefusalCode::GitInProgress, "{start:?}");
        assert!(refusal.message.contains(name), "{refusal:?}");
        git(p, &[abort, "--abort"]);
        look(p).await.unwrap();
    }
    git(p, &["revert", "--no-commit", "HEAD"]);
    let refusal = refused(p).await;
    assert!(refusal.message.contains("a revert"), "{refusal:?}");
}

#[tokio::test]
async fn any_uncommitted_file_refuses_and_a_hidden_edit_is_counted() {
    let (_dir, o) = rig();
    let p = &o.project;
    // Ignored files stay behind without a word here.
    std::fs::write(p.join(".env"), "SECRET=1\n").unwrap();
    look(p).await.unwrap();

    // Also when the person's own config hides new files.
    git(p, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(p.join("new file"), "x").unwrap();
    let refusal = refused(p).await;
    assert_eq!(refusal.code, RefusalCode::Uncommitted);
    assert_eq!(refusal.push, Some(PushBy::Agent));
    assert!(refusal.message.contains("in 1 file."), "{refusal:?}");
    git(p, &["mv", "README.md", "READ.md"]);
    let refusal = refused(p).await;
    assert!(refusal.message.contains("in 2 files."), "{refusal:?}");

    let shared = Around {
        at_work: Some("Fix login".into()),
        push: PushBy::AgentInSharedFolder,
        ..AROUND
    };
    let refusal = look_around(p, None, &shared).await.unwrap_err();
    assert_eq!(refusal.code, RefusalCode::UncommittedWhileShared);
    assert!(refusal.message.contains("“Fix login”"), "{refusal:?}");
    assert_eq!(refusal.push, None, "no button while it works");
    git(p, &["mv", "READ.md", "README.md"]);
    std::fs::remove_file(p.join("new file")).unwrap();

    // Marked, so no status shows the edit.
    git(p, &["update-index", "--assume-unchanged", "README.md"]);
    git(p, &["update-index", "--skip-worktree", "app/main.rs"]);
    std::fs::write(p.join("README.md"), "mine\n").unwrap();
    assert_eq!(git(p, &["status", "--porcelain"]), "");
    assert_eq!(look(p).await.unwrap().hidden_edits, 2);
    // What a sparse checkout leaves out isn't an edit.
    std::fs::remove_file(p.join("app/main.rs")).unwrap();
    assert_eq!(look(p).await.unwrap().hidden_edits, 1);
}

/// A repository can keep work in a submodule out of its status: it stays
/// behind all the same.
#[tokio::test]
async fn work_in_a_submodule_refuses_also_when_git_is_told_to_ignore_it() {
    let (dir, o) = rig();
    let p = &o.project;
    let library = test_git::origin(&{
        let root = dir.path().join("library");
        std::fs::create_dir(&root).unwrap();
        root
    });
    let bare = library.bare.to_str().unwrap();
    let from_folder = ["-c", "protocol.file.allow=always"];
    let add = ["submodule", "add", "-q", "--", bare, "lib"];
    git(p, &[&from_folder[..], &add].concat());
    git(p, &["commit", "-qm", "library"]);
    git(p, &["push", "-q", "origin", "main"]);
    assert!(look(p).await.unwrap().submodules);

    let lib = p.join("lib");
    for ignored in ["dirty", "all"] {
        git(p, &["config", "submodule.lib.ignore", ignored]);
        std::fs::write(lib.join("new"), "x").unwrap();
        assert_eq!(git(p, &["status", "--porcelain"]), "", "{ignored}");
        assert_eq!(refused(p).await.code, RefusalCode::Uncommitted, "{ignored}");
        std::fs::remove_file(lib.join("new")).unwrap();
        look(p).await.unwrap();
    }
    // Moved to another commit, which only `all` hides.
    let moved = commit(&lib, "newer", "x");
    assert_eq!(git(&lib, &["rev-parse", "HEAD"]), moved);
    assert_eq!(git(p, &["status", "--porcelain"]), "");
    assert_eq!(refused(p).await.code, RefusalCode::Uncommitted);
}

/// Git quotes the address it needs a password for, and a token is often its
/// user name.
#[tokio::test]
async fn the_log_doesnt_have_the_token_in_origins_address() {
    use std::io::{Read, Write};
    let (_dir, o) = rig();
    let p = &o.project;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = server.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    git(p, &["config", "credential.helper", ""]);
    git(p, &["config", "core.askPass", ""]);
    let url = format!("http://SECRETTOKEN@{host}/app.git");
    git(p, &["remote", "set-url", "origin", &url]);
    // What git says, so the test is about something.
    let asked = std::process::Command::new("git")
        .args(["ls-remote", "origin"])
        .current_dir(p)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    let raw = String::from_utf8_lossy(&asked.stderr);
    assert!(raw.contains("SECRETTOKEN"), "{raw}");

    let log = Log::default();
    let to = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || to.clone())
        .finish();
    let refusal = {
        // The test runs on one thread.
        let _here = tracing::subscriber::set_default(subscriber);
        refused(p).await
    };
    assert_eq!(refusal.code, RefusalCode::OriginUnreachable);
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("origin didn’t answer"), "{log}");
    assert!(
        log.contains(&host.to_string()),
        "the reason is there: {log}"
    );
    assert!(!log.contains("SECRETTOKEN"), "{log}");
}

#[derive(Clone, Default)]
struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(line);
        Ok(line.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_project_in_a_subfolder_has_to_be_in_the_commit() {
    let (_dir, o) = rig();
    let app = o.project.join("app");
    let found = look(&app).await.unwrap();
    assert_eq!(found.subfolder.as_deref(), Some("app"));
    assert_eq!(found.root, o.project.to_string_lossy());

    let ignored = o.project.join("build");
    std::fs::create_dir(&ignored).unwrap();
    let refusal = refused(&ignored).await;
    assert_eq!(refusal.code, RefusalCode::FolderNotCommitted);
}

/// The conversation's paths are spelled as the session's folder is, so the
/// root is too.
#[cfg(unix)]
#[tokio::test]
async fn the_root_is_spelled_as_the_folder_is() {
    let (dir, o) = rig();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&o.project, &link).unwrap();
    let found = look(&link.join("app")).await.unwrap();
    assert_eq!(found.root, link.to_string_lossy());
    assert_eq!(found.subfolder.as_deref(), Some("app"));
}

#[tokio::test]
async fn a_checkout_without_an_origin_or_with_one_that_is_gone_refuses() {
    let (_dir, o) = rig();
    let p = &o.project;
    std::fs::rename(&o.bare, o.bare.with_extension("away")).unwrap();
    // The tracking ref still has the commit: that proves nothing.
    assert_eq!(
        git(p, &["rev-parse", "origin/main"]),
        git(p, &["rev-parse", "HEAD"])
    );
    let refusal = refused(p).await;
    assert_eq!(refusal.code, RefusalCode::OriginUnreachable);
    assert!(refusal.message.contains("Mac mini"), "{refusal:?}");

    git(p, &["remote", "rename", "origin", "upstream"]);
    assert_eq!(refused(p).await.code, RefusalCode::NoOrigin);
}

#[tokio::test]
async fn commits_origin_lacks_are_counted() {
    let (_dir, o) = rig();
    let p = &o.project;
    git(p, &["checkout", "-qb", "feat/x"]);
    look(p).await.expect("main holds it");
    commit(p, "a", "1");
    let refusal = refused(p).await;
    assert_eq!(refusal.code, RefusalCode::NotPushed);
    assert_eq!(refusal.push, Some(PushBy::Agent));
    assert_eq!(
        refusal.message,
        "Branch feat/x has 1 commit that isn’t on origin yet. Push it first."
    );
    let two = commit(p, "b", "2");
    assert!(refused(p).await.message.contains("has 2 commits"));

    // Pushed as a tag only: no branch holds it.
    git(p, &["push", "-q", "origin", "HEAD:refs/tags/v1"]);
    assert_eq!(refused(p).await.code, RefusalCode::NotPushed);
    // Under another branch's name: enough, any computer can fetch it.
    git(p, &["push", "-q", "origin", "HEAD:refs/heads/backup"]);
    let found = look(p).await.unwrap();
    assert_eq!(
        (found.commit, found.branch.as_deref()),
        (two.clone(), Some("feat/x"))
    );

    git(p, &["checkout", "-q", "--detach"]);
    assert_eq!(look(p).await.unwrap().branch, None);
    commit(p, "c", "3");
    let refusal = refused(p).await;
    assert_eq!(
        refusal.message,
        "This commit isn’t on origin yet. Push it on a branch first."
    );
}

#[tokio::test]
async fn a_tracking_ref_of_a_branch_that_is_gone_proves_nothing() {
    let (_dir, o) = rig();
    let p = &o.project;
    git(p, &["checkout", "-qb", "feat/x"]);
    let tip = commit(p, "a", "1");
    git(p, &["push", "-q", "-u", "origin", "feat/x"]);
    look(p).await.unwrap();
    git(&o.bare, &["update-ref", "-d", "refs/heads/feat/x"]);
    assert_eq!(git(p, &["rev-parse", "origin/feat/x"]), tip);
    let refusal = refused(p).await;
    assert_eq!(refusal.code, RefusalCode::NotPushed);
}

#[tokio::test]
async fn a_commit_below_a_tip_passes_also_when_the_tip_isnt_here() {
    let (_dir, o) = rig();
    let p = &o.project;
    git(p, &["checkout", "-qb", "feat/x"]);
    let mine = commit(p, "a", "1");
    git(p, &["push", "-q", "-u", "origin", "feat/x"]);
    // Below its own tip.
    git(p, &["checkout", "-q", "--detach", "HEAD~1"]);
    look(p).await.unwrap();
    git(p, &["checkout", "-q", "feat/x"]);

    // Someone pushes on top. Only that new tip says the commit is there.
    let other = o.clone_as("other");
    git(&other, &["checkout", "-q", "feat/x"]);
    let theirs = commit(&other, "b", "2");
    git(&other, &["tag", "v9"]);
    git(&other, &["push", "-q", "--tags", "origin", "feat/x"]);
    assert!(
        !output(p, &["cat-file", "-e", &theirs]).status.success(),
        "not here yet"
    );
    // With what would move refs in a plain fetch.
    git(p, &["config", "fetch.prune", "true"]);
    git(p, &["config", "remote.origin.tagOpt", "--tags"]);
    git(p, &["update-ref", "refs/remotes/origin/gone", "HEAD"]);
    git(p, &["fetch", "-q", "origin", "refs/heads/main"]);
    assert!(
        !refs(p).contains("refs/remotes/origin/HEAD"),
        "git would add it by itself"
    );
    let found = look(p).await.unwrap();
    assert_eq!(found.commit, mine);
    // It was fetched; `look` saw that no ref moved.
    git(p, &["cat-file", "-e", &theirs]);
}

/// The branch goes to origin under another name, its upstream.
#[tokio::test]
async fn the_upstream_of_another_name_counts() {
    let (_dir, o) = rig();
    let p = &o.project;
    git(p, &["checkout", "-qb", "local"]);
    commit(p, "a", "1");
    git(p, &["push", "-q", "-u", "origin", "local:theirs"]);
    let other = o.clone_as("other");
    git(&other, &["checkout", "-q", "theirs"]);
    commit(&other, "b", "2");
    git(&other, &["push", "-q", "origin", "theirs"]);
    look(p).await.unwrap();
}

/// §5.1's inferred claim: `--no-tags --refmap=` brings the objects and moves
/// no tracking ref. Without it git moves it, so the flag is what does it.
#[test]
fn an_empty_refmap_moves_no_tracking_ref() {
    let (_dir, o) = rig();
    let p = &o.project;
    let other = o.clone_as("other");
    let theirs = commit(&other, "b", "2");
    git(&other, &["tag", "v9"]);
    git(&other, &["push", "-q", "--tags", "origin", "main"]);
    let before = refs(p);

    let fetch = ["fetch", "-q", "--no-tags", "--refmap=", "origin"];
    git(p, &[&fetch[..], &["refs/heads/main"]].concat());
    git(p, &["cat-file", "-e", &theirs]);
    assert_eq!(refs(p), before);

    git(
        p,
        &["fetch", "-q", "--no-tags", "origin", "refs/heads/main"],
    );
    assert_ne!(refs(p), before, "git moves it by itself");
    assert_eq!(git(p, &["rev-parse", "origin/main"]), theirs);
}

#[test]
fn only_branches_count_among_what_origin_lists() {
    let listed = "ref: refs/heads/trunk\tHEAD\naaa\tHEAD\naaa\trefs/heads/trunk\n\
                  bbb\trefs/heads/feat/HEAD\nccc\trefs/pull/1/HEAD\nddd\trefs/x/refs/heads/y\n";
    let branches = parse_branches(listed);
    assert_eq!(branches.default.as_deref(), Some("trunk"));
    assert_eq!(
        branches.tips,
        [
            ("trunk".to_owned(), "aaa".to_owned()),
            ("feat/HEAD".to_owned(), "bbb".to_owned())
        ]
    );
    assert_eq!(parse_branches(""), Branches::default(), "an empty origin");
}
