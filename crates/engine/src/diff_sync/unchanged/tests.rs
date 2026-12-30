use super::*;

async fn git(cwd: &Path, args: &[&str]) {
    let output = tokio::process::Command::new("git")
        .args(["-c", "protocol.file.allow=always"])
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
    _tmp: tempfile::TempDir,
    root: PathBuf,
    git_dir: PathBuf,
    repos: Repos,
}

impl Fixture {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        git(&root, &["init", "-b", "main"]).await;
        std::fs::write(root.join(".gitignore"), "target/\nsrc/.gitattributes\n").unwrap();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(root.join("src/b c.txt"), "bee\n".repeat(20)).unwrap();
        std::fs::write(root.join("clean.txt"), "clean\n").unwrap();
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-m", "initial"]).await;
        let repos = Repos::with_worktrees_root(tmp.path(), "device", tmp.path().join("worktrees"));
        Self {
            git_dir: root.join(".git"),
            root,
            repos,
            _tmp: tmp,
        }
    }

    fn write(&self, path: &str, contents: &str) {
        std::fs::write(self.root.join(path), contents).unwrap();
    }

    /// Write `contents` and put the file's time back, as an edit within the
    /// file system's clock tick, or one by a tool that restores it, does.
    fn write_unnoticed(&self, path: &str, contents: &str) {
        let path = self.root.join(path);
        let before = std::fs::metadata(&path).unwrap();
        assert_eq!(before.len(), contents.len() as u64, "the same size");
        std::fs::write(&path, contents).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
    }

    /// A look, after checking that a capture made from it is the capture
    /// everyone else gets.
    async fn look(&self) -> Look {
        let look = look(&self.root, &self.git_dir, None).await.expect("a look");
        let known = Known {
            head: look.head.clone(),
            branch: look.branch.clone(),
            status: Some(look.status.clone()),
        };
        let from_look = capture_known(&self.root, None, known).await.unwrap();
        let plain = capture_diff(&self.repos, &self.root).await.unwrap();
        assert_eq!(from_look.checksum, plain.checksum);
        assert_eq!(from_look.git_status, plain.git_status);
        assert_eq!(from_look.branch, plain.branch);
        assert_eq!(from_look.head_sha, plain.head_sha);
        assert!(
            look.explains(
                &from_look,
                &look_again(&self.root, &self.git_dir, &look).await.unwrap()
            ),
            "nothing moved"
        );
        look
    }

    /// `what` just happened: the fingerprint has to say so.
    async fn changed(&self, before: &mut Look, what: &str) {
        let now = self.look().await;
        assert_ne!(before.fingerprint, now.fingerprint, "{what}");
        let again = self.look().await;
        assert_eq!(now.fingerprint, again.fingerprint, "after {what}");
        *before = now;
    }
}

#[tokio::test]
async fn every_edit_shows() {
    let repo = Fixture::new().await;
    let mut last = repo.look().await;

    repo.write("a.txt", "one\nTWO\n");
    repo.changed(&mut last, "an edit").await;
    repo.write_unnoticed("a.txt", "one\nwot\n");
    repo.changed(&mut last, "an edit of the same size and time")
        .await;
    repo.write("new file.txt", "abc\n");
    repo.changed(&mut last, "a new file").await;
    repo.write_unnoticed("new file.txt", "xyz\n");
    repo.changed(&mut last, "the same for an untracked file")
        .await;
    repo.write("clean.txt", "CLEAN\n");
    repo.changed(&mut last, "an edit of a clean file").await;
    std::fs::remove_file(repo.root.join("clean.txt")).unwrap();
    repo.changed(&mut last, "a deletion").await;
    std::fs::rename(repo.root.join("src/b c.txt"), repo.root.join("src/d e.txt")).unwrap();
    git(&repo.root, &["add", "-A", "src"]).await;
    repo.changed(&mut last, "a staged rename").await;
    repo.write("blob.bin", "\0\0\0");
    repo.changed(&mut last, "an untracked binary file").await;
}

#[tokio::test]
async fn what_only_git_holds_shows() {
    let repo = Fixture::new().await;
    repo.write("a.txt", "one\nTWO\n");
    let mut last = repo.look().await;

    git(&repo.root, &["add", "a.txt"]).await;
    repo.changed(&mut last, "staging").await;
    repo.write("a.txt", "one\nthree\n");
    repo.changed(&mut last, "an edit on top").await;
    git(&repo.root, &["update-index", "--chmod=+x", "a.txt"]).await;
    repo.changed(&mut last, "a mode in the index alone").await;
    git(
        &repo.root,
        &["commit", "--allow-empty", "--only", "-m", "empty"],
    )
    .await;
    repo.changed(&mut last, "a commit").await;
    git(&repo.root, &["switch", "-c", "other"]).await;
    repo.changed(&mut last, "another branch at the same commit")
        .await;
    git(&repo.root, &["switch", "--detach"]).await;
    repo.changed(&mut last, "a detached HEAD").await;
}

#[tokio::test]
async fn what_draws_the_diff_differently_shows() {
    let repo = Fixture::new().await;
    repo.write("src/b c.txt", "edited\n");
    let mut last = repo.look().await;

    git(&repo.root, &["config", "diff.noprefix", "true"]).await;
    repo.changed(&mut last, "the repository's configuration")
        .await;
    std::fs::create_dir_all(repo.git_dir.join("info")).unwrap();
    std::fs::write(repo.git_dir.join("info/attributes"), "*.txt -diff\n").unwrap();
    repo.changed(&mut last, "the repository's attributes").await;
    repo.write("src/.gitattributes", "*.txt diff\n");
    repo.changed(&mut last, "an ignored attributes file").await;
    let personal = repo.root.with_file_name("attributes");
    std::fs::write(&personal, "*.md -diff\n").unwrap();
    git(
        &repo.root,
        &["config", "core.attributesFile", &personal.to_string_lossy()],
    )
    .await;
    repo.changed(&mut last, "another attributes file").await;
    std::fs::write(&personal, "*.txt text\n").unwrap();
    repo.changed(&mut last, "what is in it").await;

    // The order of the files comes from one this doesn't follow.
    git(&repo.root, &["config", "diff.orderFile", "order"]).await;
    assert!(look(&repo.root, &repo.git_dir, None).await.is_none());
}

#[tokio::test]
async fn a_submodule_that_moves_shows() {
    let repo = Fixture::new().await;
    let library = repo.root.with_file_name("library");
    std::fs::create_dir_all(&library).unwrap();
    git(&library, &["init", "-b", "main"]).await;
    git(&library, &["commit", "--allow-empty", "-m", "first"]).await;
    git(
        &repo.root,
        &["submodule", "add", &library.to_string_lossy(), "library"],
    )
    .await;
    git(&repo.root, &["commit", "-m", "submodule"]).await;
    let mut last = repo.look().await;

    let inside = repo.root.join("library");
    git(&inside, &["commit", "--allow-empty", "-m", "second"]).await;
    repo.changed(&mut last, "a commit in the submodule").await;
    // Git's status says the same as before: "another commit than the index".
    git(&inside, &["commit", "--allow-empty", "-m", "third"]).await;
    repo.changed(&mut last, "one more").await;
    std::fs::write(inside.join("loose"), "").unwrap();
    repo.changed(&mut last, "an untracked file in the submodule")
        .await;

    // Drawn with what changed inside, which git's status doesn't tell apart.
    git(&repo.root, &["config", "diff.submodule", "diff"]).await;
    assert!(look(&repo.root, &repo.git_dir, None).await.is_none());
    git(&repo.root, &["config", "diff.submodule", "short"]).await;
    assert!(look(&repo.root, &repo.git_dir, None).await.is_some());
}

#[tokio::test]
async fn what_changes_no_diff_does_not_show() {
    let repo = Fixture::new().await;
    repo.write("a.txt", "one\nTWO\n");
    repo.write("new.txt", "new\n");
    let before = repo.look().await;

    std::fs::create_dir_all(repo.root.join("target")).unwrap();
    repo.write("target/out", "built");
    for file in ["a.txt", "clean.txt", "new.txt"] {
        let file = std::fs::File::options()
            .write(true)
            .open(repo.root.join(file))
            .unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
    }
    git(
        &repo.root,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    )
    .await;
    assert_eq!(repo.look().await.fingerprint, before.fingerprint);
}

/// The capture ran while a file was edited and put back: what it showed is
/// not what the checkout is, though it looks the same before and after.
#[tokio::test]
async fn an_edit_undone_during_the_capture_is_not_trusted() {
    let repo = Fixture::new().await;
    repo.write("a.txt", "one\nTWO\n");
    let before = repo.look().await;

    repo.write("clean.txt", "edited\n");
    let snapshot = capture_diff(&repo.repos, &repo.root).await.unwrap();
    repo.write("clean.txt", "clean\n");
    let after = look_again(&repo.root, &repo.git_dir, &before)
        .await
        .unwrap();
    assert_eq!(before.fingerprint, after.fingerprint);
    assert!(!before.explains(&snapshot, &after));

    #[cfg(unix)]
    {
        repo.write_unnoticed("a.txt", "one\nwot\n");
        let snapshot = capture_diff(&repo.repos, &repo.root).await.unwrap();
        repo.write_unnoticed("a.txt", "one\nTWO\n");
        let after = look_again(&repo.root, &repo.git_dir, &before)
            .await
            .unwrap();
        assert_eq!(before.fingerprint, after.fingerprint);
        assert!(!before.explains(&snapshot, &after));
    }
}

#[tokio::test]
async fn a_repository_without_commits_and_a_conflict_look_right() {
    let repo = Fixture::new().await;
    let empty = repo.root.with_file_name("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-b", "main"]).await;
    std::fs::write(empty.join("first"), "1\n").unwrap();
    let new = Fixture {
        git_dir: empty.join(".git"),
        root: empty,
        repos: repo.repos.clone(),
        _tmp: tempfile::tempdir().unwrap(),
    };
    let mut last = new.look().await;
    assert_eq!((last.head.as_str(), last.branch.as_str()), ("", "main"));
    git(&new.root, &["add", "."]).await;
    new.changed(&mut last, "staging the first file").await;

    git(&repo.root, &["switch", "-c", "theirs"]).await;
    repo.write("a.txt", "one\ntheirs\n");
    git(&repo.root, &["commit", "-am", "theirs"]).await;
    git(&repo.root, &["switch", "main"]).await;
    repo.write("a.txt", "one\nours\n");
    git(&repo.root, &["commit", "-am", "ours"]).await;
    let _ = tokio::process::Command::new("git")
        .args(["merge", "theirs"])
        .current_dir(&repo.root)
        .output()
        .await
        .unwrap();
    let conflict = look(&repo.root, &repo.git_dir, None).await.unwrap();
    let plain = capture_diff(&repo.repos, &repo.root).await.unwrap();
    assert_eq!(
        git_status::parse(&conflict.status, false),
        plain.git_status.unwrap()
    );
    repo.write("a.txt", "one\nresolved\n");
    let resolved = look(&repo.root, &repo.git_dir, None).await.unwrap();
    assert_ne!(conflict.fingerprint, resolved.fingerprint);
}
