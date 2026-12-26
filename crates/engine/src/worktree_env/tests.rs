//! `.worktreeinclude` against real temporary repositories, and the rules
//! that keep a variable's value on this device. The whole flow over RPC is in
//! `tests/worktree_env.rs`.

use std::path::Path;

use halterio_proto::worktree_env::{
    IncludeSkipReason, MAX_INCLUDE_FILE_BYTES, MAX_INCLUDE_TOTAL_BYTES,
};

use super::include;

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A committed repository and an empty folder standing in for the new
/// worktree (the copy only needs a destination).
fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("repo");
    let worktree = temp.path().join("wt");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    for (path, text) in files {
        let path = source.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "--allow-empty", "-m", "init"]);
    (temp, source, worktree)
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[tokio::test]
async fn no_file_or_an_empty_one_copies_nothing() {
    let (_t, source, worktree) = repo(&[("a.txt", "a")]);
    write(&source, ".env", "A=1");
    assert!(include::copy_into(&source, &worktree).await.is_none());
    assert!(!include::exists(&source));

    write(&source, ".worktreeinclude", "# only a comment\n\n");
    assert!(include::exists(&source));
    assert!(include::copy_into(&source, &worktree).await.is_none());
    assert!(!worktree.join(".env").exists());
}

#[tokio::test]
async fn patterns_follow_gitignore_rules() {
    let (_t, source, worktree) = repo(&[
        (
            ".worktreeinclude",
            ".env*\n!.env.example\n/secrets/\n**/local.json\n",
        ),
        (".env.example", "tracked"),
    ]);
    write(&source, ".env", "root");
    write(&source, ".env.example.bak", "matches .env*");
    write(&source, "secrets/a/key", "k");
    write(&source, "nested/secrets/key", "not anchored at the root");
    write(&source, "app/config/local.json", "{}");
    write(&source, "other.txt", "not named");
    let report = include::copy_into(&source, &worktree).await.unwrap();
    assert_eq!(
        report.copied,
        vec![
            ".env",
            ".env.example.bak",
            "app/config/local.json",
            "secrets/a/key"
        ]
    );
    assert_eq!(report.skipped_count, 0);
    assert!(!worktree.join("nested").exists());
    assert!(!worktree.join("other.txt").exists());
    assert!(
        !worktree.join(".env.example").exists(),
        "tracked, so not a candidate"
    );
}

#[tokio::test]
async fn a_tracked_or_existing_file_is_never_overwritten() {
    let (_t, source, worktree) = repo(&[
        (".worktreeinclude", "*.local\nconfig.json\n"),
        ("config.json", "committed"),
    ]);
    write(&source, "config.json", "dirty in the checkout");
    write(&source, "db.local", "from the checkout");
    write(&worktree, "db.local", "already in the worktree");
    let report = include::copy_into(&source, &worktree).await.unwrap();
    assert_eq!(report.copied_count, 0);
    assert_eq!(report.skipped[0].path, "db.local");
    assert_eq!(report.skipped[0].reason, IncludeSkipReason::Exists);
    assert_eq!(
        std::fs::read_to_string(worktree.join("db.local")).unwrap(),
        "already in the worktree"
    );
    // config.json is tracked: Git doesn't list it at all.
    assert!(!worktree.join("config.json").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_are_not_followed_either_way() {
    let (temp, source, worktree) = repo(&[(".worktreeinclude", ".env*\nconf/*.local\n")]);
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret"), "outside").unwrap();
    std::os::unix::fs::symlink(outside.join("secret"), source.join(".env")).unwrap();
    write(&source, "conf/app.local", "x");
    // In the worktree, `conf` leads outside.
    std::os::unix::fs::symlink(&outside, worktree.join("conf")).unwrap();
    let report = include::copy_into(&source, &worktree).await.unwrap();
    let reasons: Vec<_> = report
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect();
    assert_eq!(
        reasons,
        vec![
            (".env", IncludeSkipReason::Symlink),
            ("conf/app.local", IncludeSkipReason::Outside),
        ]
    );
    assert!(!worktree.join(".env").exists());
    assert!(
        !outside.join("app.local").exists(),
        "wrote through a symlink"
    );
}

#[tokio::test]
async fn the_size_limits_hold() {
    let (_t, source, worktree) = repo(&[(".worktreeinclude", "*.bin\n")]);
    let sparse = |name: &str, len: u64| {
        std::fs::File::create(source.join(name))
            .unwrap()
            .set_len(len)
            .unwrap();
    };
    sparse("0-too-big.bin", MAX_INCLUDE_FILE_BYTES + 1);
    // Eleven files a little under the single-file cap pass the total cap.
    let each = MAX_INCLUDE_FILE_BYTES - 1024;
    let fits = (MAX_INCLUDE_TOTAL_BYTES / each) as usize;
    for ix in 0..=fits {
        sparse(&format!("{ix:02}.bin"), each);
    }
    let report = include::copy_into(&source, &worktree).await.unwrap();
    assert_eq!(report.copied_count, fits);
    assert!(report.copied_bytes <= MAX_INCLUDE_TOTAL_BYTES);
    let reasons: Vec<_> = report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(
        reasons,
        // Sorted by path: `0-too-big.bin` comes first.
        vec![IncludeSkipReason::TooLarge, IncludeSkipReason::OverLimit],
        "{report:?}"
    );
    assert!(report.note().unwrap().contains("Skipped 2 files"));
}

#[test]
fn create_default_never_replaces_a_file() {
    let temp = tempfile::tempdir().unwrap();
    include::create_default(temp.path()).unwrap();
    let text = std::fs::read_to_string(temp.path().join(".worktreeinclude")).unwrap();
    assert!(text.lines().any(|line| line == ".env*"));
    std::fs::write(temp.path().join(".worktreeinclude"), "mine\n").unwrap();
    assert!(include::create_default(temp.path()).is_err());
    assert_eq!(
        std::fs::read_to_string(temp.path().join(".worktreeinclude")).unwrap(),
        "mine\n"
    );
}

#[test]
fn a_value_never_crosses_the_account_relay() {
    use halterio_rpc::methods;
    assert!(crate::secret_requests::refused_over_relay(
        methods::SET_PROJECT_VARIABLES
    ));
    // Security review 2026-11-26, A-04: nor does a revealed value.
    assert!(crate::secret_requests::refused_over_relay(
        methods::REVEAL_PROJECT_VARIABLE
    ));
    assert!(!crate::secret_requests::refused_over_relay(
        methods::GET_PROJECT_ENVIRONMENT
    ));
    use halterio_remote::policy::{Rule, check, rule};
    assert_eq!(rule(methods::REVEAL_PROJECT_VARIABLE), Rule::LocalOnly);
    let every: halterio_remote::Scopes = halterio_remote::Scope::EVERY.into_iter().collect();
    assert!(
        check(
            every,
            "host",
            methods::REVEAL_PROJECT_VARIABLE,
            &serde_json::json!({})
        )
        .is_err()
    );
    assert!(
        check(
            every,
            "host",
            methods::GET_PROJECT_ENVIRONMENT,
            &serde_json::json!({})
        )
        .is_ok()
    );
}
