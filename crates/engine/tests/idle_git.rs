//! How many times the engine launches git while nothing happens (DAN-135,
//! DAN-150). A counting `git` goes in front of the real one on `PATH`, so the
//! numbers are what the machine sees, whichever part of the engine asked.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use halterio_engine::{EngineCore, HarnessRegistry};

/// The counter's log: one `<directory>\t<arguments>` line for each launch.
fn git_log() -> &'static Path {
    static LOG: OnceLock<PathBuf> = OnceLock::new();
    LOG.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt as _;
        let path = std::env::var_os("PATH").expect("PATH");
        let real = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .expect("git on PATH");
        let dir = tempfile::tempdir().expect("wrapper dir").keep();
        let log = dir.join("launches.log");
        std::fs::write(&log, "").unwrap();
        let wrapper = dir.join("git");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nprintf '%s\\t%s\\n' \"$PWD\" \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
                log.display(),
                real.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = std::iter::once(dir).chain(std::env::split_paths(&path));
        // SAFETY: the first thing every test here does, under the `OnceLock`.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        log
    })
}

/// Launches so far that name `root` (tests in this file run side by side).
fn launches(root: &Path) -> Vec<String> {
    let root = root.to_string_lossy();
    std::fs::read_to_string(git_log())
        .unwrap()
        .lines()
        .filter(|line| line.contains(root.as_ref()))
        .map(str::to_owned)
        .collect()
}

/// Wait until `root` sees no launch for two seconds.
async fn settle(root: &Path) -> usize {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut last = launches(root).len();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let now = launches(root).len();
        if now == last {
            return now;
        }
        assert!(tokio::time::Instant::now() < deadline, "git never settles");
        last = now;
    }
}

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

fn assemble(dir: &Path) -> EngineCore {
    std::fs::create_dir_all(dir).expect("data dir");
    EngineCore::assemble(
        dir,
        Arc::new(HarnessRegistry::new()),
        halterio_proto::HarnessId::Mock,
        None,
    )
    .expect("engine assembles")
}

async fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A project whose folder is no repository, asked about by the file watch, the
/// Git status watch and the palette every two seconds or so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_project_folder_is_asked_about_once() {
    git_log();
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let folder = root.join("plain");
    std::fs::create_dir_all(&folder).unwrap();
    let core = assemble(&root.join("data"));
    core.workspace
        .create_space(
            "space",
            &core.device_id,
            &folder.to_string_lossy(),
            None,
            false,
        )
        .unwrap();
    settle(&root).await;

    let ask = || async {
        let checkout = || core.repos.workspace_checkout(&folder, &folder);
        let identity = || core.repos.checkout_identity(&folder);
        let (a, b, c, d, e) =
            tokio::join!(checkout(), checkout(), checkout(), identity(), identity());
        for found in [a, b, c] {
            assert_eq!(
                found.as_deref(),
                Some(folder.as_path()),
                "the root itself is fine"
            );
        }
        assert!(d.is_err() && e.is_err());
        assert!(!core.repos.is_repo(&folder).await);
        assert!(core.repos.current_branch(&folder).await.is_err());
    };
    let before = launches(&root).len();
    for _ in 0..40 {
        ask().await;
    }
    let after = launches(&root);
    println!(
        "plain project, 40 groups of checks: {} launches",
        after.len() - before
    );
    assert_eq!(after.len(), before, "{:#?}", &after[before..]);
    assert!(
        !after
            .iter()
            .any(|line| line.ends_with("worktree list --porcelain")),
        "the form for git before 2.36 is only for a git that doesn't know -z"
    );

    // Asked by eight at once for the first time, and as a repository.
    for (name, most) in [("fresh", 1), ("checkout", 2)] {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        if name == "checkout" {
            git(&folder, &["init", "-b", "main"]).await;
        }
        let before = launches(&folder).len();
        let asking = (0..8).map(|_| core.repos.workspace_checkout(&folder, &folder));
        futures::future::join_all(asking).await;
        let started = launches(&folder).len() - before;
        println!("eight checks of {name} at once: {started} launches");
        assert!((1..=most).contains(&started));
    }

    // The folder becomes a repository: the next check sees it.
    git(&folder, &["init", "-b", "main"]).await;
    assert!(core.repos.is_repo(&folder).await);
    assert_eq!(core.repos.current_branch(&folder).await.unwrap(), "main");
    assert_eq!(
        core.repos.checkout_identity(&folder).await.unwrap().root,
        folder
    );
    core.shutdown().await;
}

/// Idle sessions in folders that are no checkouts, while other sessions'
/// rows change and the repair tick comes round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_session_folders_are_not_probed_again() {
    git_log();
    const FOLDERS: usize = 55;
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let core = assemble(&root.join("data"));
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    core.workspace
        .create_space(
            "space",
            &core.device_id,
            &home.to_string_lossy(),
            None,
            false,
        )
        .unwrap();
    for i in 0..FOLDERS {
        let cwd = root.join(format!("session-{i}"));
        std::fs::create_dir_all(&cwd).unwrap();
        core.workspace
            .create_chat(
                &format!("chat-{i}"),
                Some("space"),
                None,
                None,
                Some(cwd.to_string_lossy().into_owned()),
            )
            .unwrap();
    }
    wait_for("the chats are listed", || {
        core.workspace.watch_chats().borrow().len() == FOLDERS
    })
    .await;
    core.diff_sync.reconcile_now().await;
    settle(&root).await;

    let before = launches(&root).len();
    for _ in 0..10 {
        core.diff_sync.reconcile_now().await;
    }
    let passes = launches(&root).len();
    for _ in 0..2 {
        core.diff_sync.repair_now().await;
    }
    let after = launches(&root).len();
    println!(
        "{FOLDERS} plain session folders: {} launches in 10 passes, {} in 2 repairs",
        passes - before,
        after - passes
    );
    assert_eq!(after, before);

    // One of them becomes a checkout, and the next pass tracks it.
    let cwd = root.join("session-7");
    git(&cwd, &["init", "-b", "main"]).await;
    core.diff_sync.reconcile_now().await;
    assert_eq!(core.diff_sync.tracked_checkouts()[0].0, cwd);
    core.shutdown().await;
}

/// A checkout with uncommitted work that nobody touches: writes git ignores
/// kick the watcher, and the repair tick kicks it anyway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unchanged_checkout_is_not_captured_again() {
    git_log();
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("target")).unwrap();
    git(&repo, &["init", "-b", "main"]).await;
    std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    git(&repo, &["add", "."]).await;
    git(&repo, &["commit", "-m", "initial"]).await;
    std::fs::write(repo.join("a.txt"), "one\nedited\n").unwrap();
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();

    let core = assemble(&root.join("data"));
    core.workspace
        .create_space(
            "space",
            &core.device_id,
            &repo.to_string_lossy(),
            None,
            true,
        )
        .unwrap();
    core.workspace
        .create_chat("chat", Some("space"), None, None, None)
        .unwrap();
    wait_for("the diff is published", || {
        core.diff_sync.watch_diffs().borrow().len() == 1
    })
    .await;
    settle(&root).await;

    let before = launches(&root).len();
    for i in 0..5 {
        std::fs::write(repo.join("target/out"), format!("{i}")).unwrap();
        tokio::time::sleep(Duration::from_millis(1_500)).await;
    }
    settle(&root).await;
    let kicks = launches(&root).len();
    for _ in 0..3 {
        core.diff_sync.repair_now().await;
        settle(&root).await;
    }
    let after = launches(&root);
    let patches = |lines: &[String]| lines.iter().filter(|l| l.contains("--unified=3")).count();
    println!(
        "unchanged checkout: {} launches ({} patches) for 5 ignored writes, {} ({}) for 3 repairs",
        kicks - before,
        patches(&after[before..kicks]),
        after.len() - kicks,
        patches(&after[kicks..]),
    );
    assert_eq!(patches(&after[before..]), 0, "{:#?}", &after[before..]);

    // A real edit is captured at once.
    let old = core.diff_sync.watch_diffs().borrow()[0].checksum.clone();
    std::fs::write(repo.join("a.txt"), "one\nEDITED\n").unwrap();
    wait_for("the edit is published", || {
        let diffs = core.diff_sync.watch_diffs();
        let diffs = diffs.borrow();
        diffs[0].checksum != old && diffs[0].patch.contains("+EDITED")
    })
    .await;
    core.shutdown().await;
}
