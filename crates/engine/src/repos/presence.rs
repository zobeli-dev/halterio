//! Which folders are no Git repository, remembered (DAN-135, DAN-150).
//!
//! A project or a session may live in a plain folder, and much of the engine
//! asks git about its folder again and again: the file and Git status
//! watches, the palette, every reconcile of the diff sync. Git's "not a git
//! repository" is worth remembering, because what would change it shows in
//! the file system: a `.git` in the folder or above it. So a remembered
//! folder costs a few `stat`s instead of a git process, and is asked about
//! again as soon as those find something.
//!
//! Only that one answer is remembered. A bare repository, a refusal
//! (`safe.directory`), a permission error, a git that is missing or a caller
//! that gave up all say nothing about the folder, and are asked again.
//!
//! Checks of one folder that are running are shared too ([`Lanes`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Repos, disposable_worker, worktree_half_written};
use crate::EngineError;

/// Folders remembered at most. Past it everything is forgotten, which costs
/// one check each.
const MAX_FOLDERS: usize = 4_096;

/// Why a read-only git command failed.
#[derive(Debug, Clone)]
pub(super) enum GitFailure {
    /// Git looked in the folder and everything above it: no repository.
    NotARepository(String),
    /// This git doesn't know an option it was given.
    UnknownOption(String),
    Other(String),
}

impl From<GitFailure> for EngineError {
    fn from(failure: GitFailure) -> Self {
        match failure {
            GitFailure::NotARepository(message)
            | GitFailure::UnknownOption(message)
            | GitFailure::Other(message) => EngineError::Other(message),
        }
    }
}

impl GitFailure {
    /// `stderr` is git's untranslated one ([`Repos::git_read`] sees to it).
    fn from_exit(code: Option<i32>, stderr: &str, message: String) -> Self {
        // "(or any of the parent directories)", or "(or any parent up to
        // mount point …)": what discovery ends with when it found nothing.
        // The same words with a path behind them are about a broken `.git`
        // file or `GIT_DIR` instead.
        if code == Some(128) && stderr.contains("fatal: not a git repository (or any ") {
            GitFailure::NotARepository(message)
        } else if code == Some(129)
            && (stderr.contains("error: unknown switch")
                || stderr.contains("error: unknown option"))
        {
            GitFailure::UnknownOption(message)
        } else {
            GitFailure::Other(message)
        }
    }
}

/// The folder a "not a repository" was about: the path it resolves to now,
/// and which directory that is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlainFolder {
    canonical: PathBuf,
    #[cfg(unix)]
    inode: (u64, u64),
    created: Option<std::time::SystemTime>,
}

/// `path` as a plain folder: `None` if it, or a folder above it, has anything
/// git could take for a repository, or if that can't be told. Blocking.
fn plain_folder(path: &Path) -> Option<PlainFolder> {
    // Git resolves links first and then walks up, so this does.
    let canonical = std::fs::canonicalize(path).ok()?;
    let metadata = std::fs::metadata(&canonical).ok()?;
    for folder in canonical.ancestors() {
        // A bare repository has its `HEAD` right in the folder.
        for marker in [".git", "HEAD"] {
            match std::fs::symlink_metadata(folder.join(marker)) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                _ => return None,
            }
        }
    }
    Some(PlainFolder {
        canonical,
        #[cfg(unix)]
        inode: {
            use std::os::unix::fs::MetadataExt as _;
            (metadata.dev(), metadata.ino())
        },
        created: metadata.created().ok(),
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One command in one folder, by the folder's path as it was asked for.
type LaneKey = (PathBuf, String);

/// Runs of one command in one folder, one after the other.
#[derive(Default)]
struct Lane {
    started: AtomicU64,
    /// The last run's number and its answer.
    last: tokio::sync::Mutex<Option<(u64, Result<String, GitFailure>)>>,
}

#[derive(Default)]
pub(super) struct Presence {
    /// Path as asked for → the folder git said is in no repository, and its
    /// words.
    plain: Mutex<HashMap<PathBuf, (PlainFolder, String)>>,
    lanes: Mutex<HashMap<LaneKey, Arc<Lane>>>,
}

/// Leaves the lane, which goes with the last one in it, also when the caller
/// gave up.
struct InLane<'a> {
    presence: &'a Presence,
    key: LaneKey,
    lane: Arc<Lane>,
}

impl Drop for InLane<'_> {
    fn drop(&mut self) {
        let mut lanes = lock(&self.presence.lanes);
        // Let go of it under the lock: of two leaving at once, one is last.
        drop(std::mem::take(&mut self.lane));
        if lanes
            .get(&self.key)
            .is_some_and(|lane| Arc::strong_count(lane) == 1)
        {
            lanes.remove(&self.key);
        }
    }
}

impl Presence {
    fn enter(&self, args: &[&str], path: &Path) -> InLane<'_> {
        let key = (path.to_path_buf(), args.join(" "));
        let lane = lock(&self.lanes).entry(key.clone()).or_default().clone();
        InLane {
            presence: self,
            key,
            lane,
        }
    }

    /// Git's words, if `path` is a folder it said is in no repository and
    /// nothing has changed about that.
    async fn known_plain(&self, path: &Path) -> Option<String> {
        let (known, message) = lock(&self.plain).get(path).cloned()?;
        if look(path).await.as_ref() == Some(&known) {
            return Some(message);
        }
        lock(&self.plain).remove(path);
        None
    }

    async fn remember(&self, path: &Path, message: &str) {
        // The look comes after git's answer: a repository made in between is
        // seen here, or by the look before the next answer.
        let Some(folder) = look(path).await else {
            return;
        };
        let mut plain = lock(&self.plain);
        if plain.len() >= MAX_FOLDERS {
            plain.clear();
        }
        plain.insert(path.to_path_buf(), (folder, message.to_owned()));
    }
}

/// [`plain_folder`] off the async workers: a folder can be a dead mount.
async fn look(path: &Path) -> Option<PlainFolder> {
    let path = path.to_path_buf();
    disposable_worker("plain-folder", move || plain_folder(&path))
        .await
        .flatten()
}

impl Repos {
    /// Whether git said `path` is in no repository, and that still holds.
    pub(crate) async fn is_plain_folder(&self, path: &Path) -> bool {
        self.inner.presence.known_plain(path).await.is_some()
    }

    /// A read-only command whose answer depends only on the repository at
    /// `path`. Without one git doesn't start again, and callers asking the
    /// same at the same time share an answer: one that waited takes the
    /// first run that began after it asked, never an older one.
    pub(super) async fn git_read(&self, args: &[&str], path: &Path) -> Result<String, GitFailure> {
        let presence = &self.inner.presence;
        if let Some(message) = presence.known_plain(path).await {
            return Err(GitFailure::NotARepository(message));
        }
        let place = presence.enter(args, path);
        let asked = place.lane.started.load(Ordering::SeqCst);
        let mut last = place.lane.last.lock().await;
        if let Some((run, answer)) = &*last
            && *run > asked
        {
            return answer.clone();
        }
        // The run this one waited for may have found no repository.
        if asked > 0
            && let Some(message) = presence.known_plain(path).await
        {
            return Err(GitFailure::NotARepository(message));
        }
        let run = place.lane.started.fetch_add(1, Ordering::SeqCst) + 1;
        let answer = self.git_read_settled(args, path).await;
        if let Err(GitFailure::NotARepository(message)) = &answer {
            presence.remember(path, message).await;
        }
        *last = Some((run, answer.clone()));
        answer
    }

    /// As [`Self::git`], tried again while a worktree is half written.
    async fn git_read_settled(&self, args: &[&str], path: &Path) -> Result<String, GitFailure> {
        let mut tries = 0;
        loop {
            match self.git_read_once(args, path).await {
                Err(GitFailure::Other(message))
                    if tries < super::HALF_WRITTEN_TRIES
                        && worktree_half_written(&EngineError::Other(message.clone())) =>
                {
                    tries += 1;
                    tokio::time::sleep(super::HALF_WRITTEN_PAUSE).await;
                }
                answer => return answer,
            }
        }
    }

    async fn git_read_once(&self, args: &[&str], path: &Path) -> Result<String, GitFailure> {
        let mut cmd = Self::git_command(args, Some(path));
        // Its messages are told apart above; nothing here shows a translated
        // one, and these commands print no other text.
        cmd.env("LC_ALL", "C");
        let output = cmd.output().await.map_err(|e| {
            GitFailure::Other(format!("git {args:?} in {path:?} failed to start: {e}"))
        })?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(GitFailure::from_exit(
            output.status.code(),
            &stderr,
            Self::failure_message(args, output.status, &stderr),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(code: i32, stderr: &str) -> GitFailure {
        GitFailure::from_exit(Some(code), stderr, stderr.to_owned())
    }

    #[test]
    fn only_a_search_that_found_nothing_says_there_is_no_repository() {
        for stderr in [
            "fatal: not a git repository (or any of the parent directories): .git",
            "fatal: not a git repository (or any parent up to mount point /data)\n\
             Stopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).",
        ] {
            assert!(
                matches!(failure(128, stderr), GitFailure::NotARepository(_)),
                "{stderr}"
            );
        }
        for stderr in [
            "fatal: detected dubious ownership in repository at '/data/repo'",
            "fatal: not a git repository: /data/repo/.git/worktrees/gone",
            "fatal: not a git repository: '/elsewhere'",
            "fatal: invalid gitfile format: /data/repo/.git",
            "fatal: this operation must be run in a work tree",
            "fatal: cannot use bare repository '/data/repo.git' (safe.bareRepository is 'explicit')",
            "fatal: cannot change to '/data/repo': Permission denied",
            "",
        ] {
            assert!(
                matches!(failure(128, stderr), GitFailure::Other(_)),
                "{stderr}"
            );
        }
        // Cut short by a signal.
        let stderr = "fatal: not a git repository (or any of the parent directories): .git";
        assert!(matches!(
            GitFailure::from_exit(None, stderr, String::new()),
            GitFailure::Other(_)
        ));
    }

    struct Folder {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        repos: Repos,
    }

    fn folder() -> Folder {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let data = root.join("data");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        Folder {
            repos: Repos::with_worktrees_root(&data, "device", data.join("worktrees")),
            root,
            _tmp: tmp,
        }
    }

    fn git(cwd: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=test", "-c", "user.email=test@test"])
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git spawns");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The git on this machine, as a git before 2.36 answers `-z`.
    #[tokio::test]
    async fn an_option_git_does_not_know_is_told_apart() {
        let folder = folder();
        git(&folder.root, &["init"]);
        for unknown in ["-Z", "--no-such-option"] {
            let answer = folder
                .repos
                .git_read(&["worktree", "list", "--porcelain", unknown], &folder.root)
                .await;
            assert!(
                matches!(answer, Err(GitFailure::UnknownOption(_))),
                "{answer:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_plain_folder_is_remembered_until_a_repository_appears() {
        let folder = folder();
        let plain = folder.root.join("a/b");
        assert!(!folder.repos.is_repo(&plain).await);
        assert!(folder.repos.is_plain_folder(&plain).await);

        // Above it, with a `.git` file as a linked worktree has.
        git(&folder.root, &["init", "main"]);
        git(
            &folder.root.join("main"),
            &["commit", "--allow-empty", "-m", "initial"],
        );
        std::fs::remove_dir_all(folder.root.join("a")).unwrap();
        let worktree = folder.root.join("a");
        git(
            &folder.root.join("main"),
            &["worktree", "add", "--detach", &worktree.to_string_lossy()],
        );
        std::fs::create_dir_all(&plain).unwrap();
        assert!(worktree.join(".git").is_file());
        assert!(!folder.repos.is_plain_folder(&plain).await);
        assert_eq!(
            folder.repos.checkout_identity(&plain).await.unwrap().root,
            worktree
        );
        assert_eq!(folder.repos.current_branch(&plain).await.unwrap(), "HEAD");
    }

    #[tokio::test]
    async fn another_folder_at_the_path_is_asked_about_again() {
        let folder = folder();
        let plain = folder.root.join("a/b");
        assert!(!folder.repos.is_repo(&plain).await);
        // Kept, so the new one can't get its inode.
        std::fs::rename(&plain, folder.root.join("old")).unwrap();
        std::fs::create_dir(&plain).unwrap();
        #[cfg(unix)]
        assert!(!folder.repos.is_plain_folder(&plain).await);
        assert!(!folder.repos.is_repo(&plain).await);
        std::fs::remove_dir(&plain).unwrap();
        assert!(
            !folder.repos.is_plain_folder(&plain).await,
            "gone is not known"
        );
        #[cfg(unix)]
        {
            git(&folder.root, &["init", "real"]);
            std::os::unix::fs::symlink(folder.root.join("real"), &plain).unwrap();
            assert!(folder.repos.is_repo(&plain).await);
        }
    }

    #[tokio::test]
    async fn repositories_git_refuses_are_never_remembered() {
        let folder = folder();
        let bare = folder.root.join("bare.git");
        git(&folder.root, &["init", "--bare", "bare.git"]);
        assert!(folder.repos.checkout_identity(&bare).await.is_err());
        assert!(!folder.repos.is_repo(&bare).await);
        assert!(!folder.repos.is_plain_folder(&bare).await);

        // A worktree whose repository is away, on a drive that isn't there.
        let orphan = folder.root.join("a");
        std::fs::write(orphan.join(".git"), "gitdir: /nowhere/.git/worktrees/a\n").unwrap();
        for path in [&orphan, &orphan.join("b")] {
            assert!(!folder.repos.is_repo(path).await);
            assert!(
                !folder.repos.is_plain_folder(path).await,
                "{}",
                path.display()
            );
        }

        assert!(!folder.repos.is_repo(&folder.root.join("missing")).await);
        assert!(
            !folder
                .repos
                .is_plain_folder(&folder.root.join("missing"))
                .await
        );
    }

    /// Everyone who asks while a check runs gets one that began after they
    /// asked, so a worktree added in between is never missed.
    #[tokio::test]
    async fn a_shared_answer_is_never_older_than_the_question() {
        let folder = folder();
        let main = folder.root.join("main");
        git(&folder.root, &["init", "main"]);
        git(&main, &["commit", "--allow-empty", "-m", "initial"]);
        let asking: Vec<_> = (0..8)
            .map(|_| {
                let (repos, main) = (folder.repos.clone(), main.clone());
                tokio::spawn(async move { repos.workspace_checkout(&main, &main).await })
            })
            .collect();
        tokio::task::yield_now().await;
        let linked = folder.root.join("linked");
        git(
            &main,
            &["worktree", "add", "--detach", &linked.to_string_lossy()],
        );
        assert_eq!(
            folder.repos.workspace_checkout(&main, &linked).await,
            Some(linked)
        );
        for asked in asking {
            assert_eq!(asked.await.unwrap(), Some(main.clone()));
        }
        assert!(
            lock(&folder.repos.inner.presence.lanes).is_empty(),
            "nothing is left behind"
        );
    }
}
