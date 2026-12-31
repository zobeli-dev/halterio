//! Hand a session off to another computer (docs/design/session-handoff.md,
//! `halterio_proto::chat_handoff`): the pieces each computer runs.
//! `rpc/chat_handoff.rs` strings them together.
//!
//! - On the session's computer, [`pack`]: a git bundle with the checkout as
//!   it stands. That is the commits the target lacks and, on top of HEAD, a
//!   snapshot of every uncommitted and untracked file git doesn't ignore
//!   (`cloud_sandbox::git::snapshot`: the worktree, index and branches stay
//!   as they are).
//! - On the target, [`Staging`] keeps the pieces as they arrive and
//!   [`unpack`] makes a new worktree from them, at the same commit, with the
//!   same changes uncommitted. A checkout someone works in is never touched.
//!
//! Ignored files (dependencies, build output, `.env`) don't travel. The
//! target's own `.worktreeinclude` copies its `.env` into the new worktree.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use halterio_doc::QueuedMessage;
use halterio_proto::chat_handoff::{HANDOFF_MAX_BYTES, HandoffFile};
use halterio_proto::goals::SessionGoal;
use halterio_proto::{Chat, Worktree};
use serde::{Deserialize, Serialize};

use crate::Repos;
use crate::cloud_sandbox::git;

/// The most commits the target names; the newest branches come first.
const MAX_KNOWN_COMMITS: usize = 200;
/// Pieces of a handoff that never finished are removed after this long.
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The checkout's state, next to its bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Packed {
    /// The commit checked out.
    pub head: String,
    /// A commit on top of it holding the files as they are.
    pub snapshot: String,
    /// The branch checked out; `None` on a detached HEAD.
    #[serde(default)]
    pub branch: Option<String>,
    /// The session's folder inside the checkout, `/`-separated ("" is its top).
    #[serde(default)]
    pub folder: String,
}

/// What travels besides the files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    /// The session's row as its computer had it.
    pub chat: Chat,
    /// Its goal, when it was at work on one.
    #[serde(default)]
    pub goal: Option<SessionGoal>,
    /// Its queue, each row checked by the computer it comes from.
    #[serde(default)]
    pub queue: Vec<QueuedMessage>,
    pub files: Packed,
    /// The name of the computer it comes from.
    pub from: String,
    /// Go on working at once.
    pub keep_working: bool,
}

/// `args` must succeed in `dir`: its trimmed stdout.
async fn run(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
    // Long paths, as `Repos::git` allows them on Windows.
    let mut all = vec!["-c", "core.longpaths=true"];
    all.extend(args);
    let out = git::git_with(dir, &all, &[], stdin).await?;
    if !out.ok {
        return Err(format!("git {} failed: {}", args[0], out.stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn is_commit(id: &str) -> bool {
    (40..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The ref name a handoff's snapshot has on both computers.
fn snapshot_name(handoff_id: &str) -> String {
    format!("handoff-{handoff_id}")
}

/// The commits `repo` has a branch at, newest first.
pub async fn known_commits(repo: &Path) -> Vec<String> {
    let count = format!("--count={MAX_KNOWN_COMMITS}");
    let refs = run(
        repo,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            &count,
            "--format=%(objectname)",
            "refs/heads",
            "refs/remotes",
        ],
        None,
    )
    .await
    .unwrap_or_default();
    let mut commits: Vec<String> = Vec::new();
    for id in refs.lines().filter(|id| is_commit(id)) {
        if !commits.iter().any(|known| known == id) {
            commits.push(id.to_owned());
        }
    }
    commits
}

/// Those of `commits` the repository at `root` has too.
async fn shared_commits(root: &Path, commits: &[String]) -> Vec<String> {
    let commits: Vec<&String> = commits
        .iter()
        .filter(|id| is_commit(id))
        .take(MAX_KNOWN_COMMITS)
        .collect();
    if commits.is_empty() {
        return Vec::new();
    }
    let asked: String = commits.iter().map(|id| format!("{id}\n")).collect();
    let Ok(answers) = run(root, &["cat-file", "--batch-check"], Some(asked.as_bytes())).await
    else {
        return Vec::new();
    };
    answers
        .lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            let id = words.next()?;
            (words.next() == Some("commit")).then(|| id.to_owned())
        })
        .collect()
}

/// The `origin` of the checkout `cwd` is in, without credentials. The error
/// says why the session can't be handed off.
pub async fn origin(cwd: &Path) -> Result<String, String> {
    let root = git::toplevel(cwd).await.map_err(|_| {
        "Only a session in a git project can be handed off, and this one’s folder isn’t one"
            .to_string()
    })?;
    if git::head(&root).await.is_none() {
        return Err("This project has no commit yet. Make one, then try again.".into());
    }
    let url = run(&root, &["remote", "get-url", "origin"], None)
        .await
        .unwrap_or_default();
    if url.is_empty() {
        return Err(
            "This project has no origin remote, so the other computer can’t tell which project \
             it is"
                .into(),
        );
    }
    Ok(crate::project_copy::without_credentials(&url))
}

/// Bundle the checkout `cwd` is in into `out`, leaving out what the
/// `known` commits reach.
pub async fn pack(
    cwd: &Path,
    handoff_id: &str,
    known: &[String],
    out: &Path,
) -> Result<Packed, String> {
    let root = git::toplevel(cwd).await?;
    let folder = run(cwd, &["rev-parse", "--show-prefix"], None).await?;
    let head = run(&root, &["rev-parse", "--verify", "HEAD^{commit}"], None).await?;
    let branch = run(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"], None)
        .await
        .ok()
        .filter(|branch| !branch.is_empty());
    let name = snapshot_name(handoff_id);
    let snapshot = git::snapshot(&root, &name).await?;
    let mut args: Vec<String> = vec![
        "bundle".into(),
        "create".into(),
        "-q".into(),
        out.to_string_lossy().into_owned(),
        git::snapshot_ref(&name),
    ];
    args.extend(
        shared_commits(&root, known)
            .await
            .into_iter()
            .map(|id| format!("^{id}")),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let bundled = run(&root, &args, None).await;
    git::delete_snapshot_ref(&root, &name).await;
    bundled.map_err(|error| format!("Couldn’t pack the session’s files: {error}"))?;
    let bytes = std::fs::metadata(out).map_or(0, |meta| meta.len());
    if bytes > HANDOFF_MAX_BYTES {
        return Err(
            "The files this session needs add up to more than 1 GB. Push its branch, or ignore \
             or remove large untracked files, then try again."
                .into(),
        );
    }
    Ok(Packed {
        head,
        snapshot: snapshot.commit,
        branch,
        folder: folder.trim_end_matches('/').to_owned(),
    })
}

/// `folder` as a path of plain names below the checkout.
fn plain_folder(folder: &str) -> Result<&Path, String> {
    let path = Path::new(folder);
    path.components()
        .all(|part| matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")))
        .then_some(path)
        .ok_or_else(|| "The session’s folder isn’t inside its project".into())
}

/// `folder` below `root`, made where it is missing. A link on the way is
/// refused: the checkout's own files could lead the session out of it.
fn folder_inside(root: &Path, folder: &Path) -> Result<PathBuf, String> {
    let mut cwd = root.to_path_buf();
    for part in folder.components() {
        cwd.push(part);
        match std::fs::symlink_metadata(&cwd) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err("The session’s folder isn’t inside its project".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cwd).map_err(|error| error.to_string())?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(cwd)
}

/// Make a worktree of `repo` holding what `packed` and its `bundle` say, and
/// the session's folder in it. Nothing is left behind when it fails.
pub async fn unpack(
    repos: &Repos,
    repo: &Path,
    handoff_id: &str,
    packed: &Packed,
    bundle: &Path,
) -> Result<(Worktree, PathBuf), String> {
    let folder = plain_folder(&packed.folder)?;
    if !is_commit(&packed.head) || !is_commit(&packed.snapshot) {
        return Err("The session’s files arrived damaged".into());
    }
    let name = snapshot_name(handoff_id);
    let made = async {
        git::fetch_bundle(repo, bundle).await?;
        let parent = run(
            repo,
            &["rev-parse", "--verify", &format!("{}^", packed.snapshot)],
            None,
        )
        .await?;
        if parent != packed.head {
            return Err("The session’s files arrived damaged".to_string());
        }
        repos
            .create_worktree(repo, &packed.head)
            .await
            .map_err(|error| error.to_string())
    }
    .await;
    let mut worktree = match made {
        Ok(worktree) => worktree,
        Err(error) => {
            git::delete_snapshot_ref(repo, &name).await;
            return Err(error);
        }
    };
    let path = PathBuf::from(&worktree.path);
    let filled = async {
        // The files as they were, then the index back at HEAD: what was
        // uncommitted there is uncommitted here, deletions included.
        run(
            &path,
            &["read-tree", "--reset", "-u", &packed.snapshot],
            None,
        )
        .await?;
        run(&path, &["reset", "-q", "--mixed", "HEAD"], None).await?;
        folder_inside(&path, folder)
    }
    .await;
    git::delete_snapshot_ref(repo, &name).await;
    let cwd = match filled {
        Ok(cwd) => cwd,
        Err(error) => {
            if let Err(cleanup) = repos.delete_worktree(repo, &path).await {
                tracing::warn!(%cleanup, "session handoff: removing the worktree failed");
            }
            return Err(error);
        }
    };
    if let Some(branch) = &packed.branch
        && take_branch_name(&path, &worktree.branch, branch).await
    {
        worktree.branch = branch.clone();
    }
    // `join("")` ends in a separator; the session's folder shouldn't.
    let cwd = if packed.folder.is_empty() { path } else { cwd };
    Ok((worktree, cwd))
}

/// Give the new worktree's branch the name it has on the other computer, so
/// commits go on where its pull request looks for them. Not when this
/// repository has a branch of that name: it may hold other work, or be
/// checked out.
async fn take_branch_name(worktree: &Path, current: &str, wanted: &str) -> bool {
    if current == wanted {
        return true;
    }
    if wanted.starts_with('-')
        || run(worktree, &["check-ref-format", "--branch", wanted], None)
            .await
            .is_err()
        || run(worktree, &["branch", "-m", "--", current, wanted], None)
            .await
            .is_err()
    {
        return false;
    }
    let upstream = format!("--set-upstream-to=origin/{wanted}");
    // Only when origin has it.
    let _ = run(worktree, &["branch", &upstream, wanted], None).await;
    true
}

/// What the agent is told about its new surroundings, ahead of the brief.
pub fn note(from: &str, old_folder: &str, folder: &str, branch: &str) -> String {
    format!(
        "This session was handed off from another computer ({from}) and goes on here. Its folder \
         is now {folder} (it was {old_folder}; paths above that start there are from the other \
         computer), on branch {branch}. Commits and uncommitted changes came along. Files git \
         ignores didn’t: dependencies and build output have to be made again, and .env files may \
         be missing. Terminals, dev servers and anything in the background stopped there."
    )
}

/// What a handoff was started for ([`Staging::begin`]); every later step has
/// to match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub session_id: String,
    /// The paired computer that started it; `None` over the account relay.
    pub by: Option<String>,
}

/// The pieces of one handoff as they arrive, in the engine's data folder.
pub struct Staging {
    dir: PathBuf,
}

impl Staging {
    fn root(data_dir: &Path) -> PathBuf {
        data_dir.join("handoffs")
    }

    /// The folder of `handoff_id`, which must be a UUID: it names a folder.
    pub fn of(data_dir: &Path, handoff_id: &str) -> Result<Self, String> {
        uuid::Uuid::parse_str(handoff_id).map_err(|_| "That isn’t a handoff".to_string())?;
        Ok(Self {
            dir: Self::root(data_dir).join(handoff_id),
        })
    }

    /// Start `handoff_id` afresh for the project at `repo`.
    pub fn begin(
        data_dir: &Path,
        handoff_id: &str,
        repo: &str,
        started: &Started,
    ) -> Result<Self, String> {
        let staging = Self::of(data_dir, handoff_id)?;
        sweep(&Self::root(data_dir));
        staging.remove();
        halterio_rpc::private_fs::create_private_dir_all(&staging.dir)
            .and_then(|()| {
                let started = serde_json::to_vec(started)?;
                std::fs::write(staging.dir.join("started.json"), started)
            })
            .and_then(|()| std::fs::write(staging.dir.join("project"), repo))
            .map_err(|error| format!("Couldn’t make room for the session: {error}"))?;
        Ok(staging)
    }

    /// Which session this handoff is for, and who started it.
    pub fn started(&self) -> Result<Started, String> {
        std::fs::read(self.dir.join("started.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or_else(|| "This handoff was never started here".into())
    }

    /// The project [`Self::begin`] was given. Kept here, not taken from the
    /// package: the other computer doesn't pick a folder on this one.
    pub fn project(&self) -> Result<PathBuf, String> {
        std::fs::read_to_string(self.dir.join("project"))
            .map(PathBuf::from)
            .map_err(|_| "This handoff was never started here".into())
    }

    pub fn file(&self, file: HandoffFile) -> PathBuf {
        self.dir.join(match file {
            HandoffFile::Session => "session.json",
            HandoffFile::Conversation => "conversation.loro",
            HandoffFile::Files => "files.bundle",
        })
    }

    /// Write one piece at `offset`. A piece sent twice lands in one place.
    pub fn put(&self, file: HandoffFile, offset: u64, bytes: &[u8]) -> Result<(), String> {
        self.project()?;
        if offset.saturating_add(bytes.len() as u64) > HANDOFF_MAX_BYTES {
            return Err("This session is too large to hand off".into());
        }
        let write = || -> std::io::Result<bool> {
            let mut out = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.file(file))?;
            if out.metadata()?.len() < offset {
                return Ok(false);
            }
            out.seek(SeekFrom::Start(offset))?;
            out.write_all(bytes)?;
            Ok(true)
        };
        match write() {
            Ok(true) => Ok(()),
            Ok(false) => Err("A piece of the session is missing".into()),
            Err(error) => Err(format!("Couldn’t save the session: {error}")),
        }
    }

    pub fn package(&self) -> Result<Package, String> {
        let bytes = std::fs::read(self.file(HandoffFile::Session))
            .map_err(|_| "The session didn’t arrive".to_string())?;
        serde_json::from_slice(&bytes)
            .map_err(|error| format!("The session arrived damaged: {error}"))
    }

    /// The conversation's snapshot.
    pub fn conversation(&self) -> Result<Vec<u8>, String> {
        std::fs::read(self.file(HandoffFile::Conversation))
            .map_err(|_| "The session’s conversation didn’t arrive".into())
    }

    /// The session as it will be here, once [`Self::set_ready`] kept it.
    pub fn ready(&self) -> Option<Chat> {
        let bytes = std::fs::read(self.dir.join("ready.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn set_ready(&self, chat: &Chat) -> Result<(), String> {
        serde_json::to_vec(chat)
            .map_err(std::io::Error::from)
            .and_then(|bytes| std::fs::write(self.dir.join("ready.json"), bytes))
            .map_err(|error| format!("Couldn’t save the session: {error}"))
    }

    pub fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sweep(root: &Path) {
    let Ok(dirs) = std::fs::read_dir(root) else {
        return;
    };
    for dir in dirs.flatten() {
        let stale = dir
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE_AFTER));
        if stale {
            let _ = std::fs::remove_dir_all(dir.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b6cf1a2-6f0e-4a53-9a53-1f2f7a1a5f10";

    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// `here` and `there`, two clones of one origin.
    fn clones(root: &Path) -> (PathBuf, PathBuf) {
        let bare = root.join("origin.git");
        std::fs::create_dir_all(&bare).unwrap();
        sh(&bare, &["init", "-q", "--bare", "-b", "main"]);
        for name in ["here", "there"] {
            sh(root, &["clone", "-q", bare.to_str().unwrap(), name]);
            sh(&root.join(name), &["config", "core.autocrlf", "false"]);
            if name == "here" {
                let here = root.join(name);
                sh(&here, &["checkout", "-q", "-B", "main"]);
                write(&here, ".gitignore", "node_modules/\n");
                write(&here, "app/keep.txt", "one\n");
                write(&here, "app/gone.txt", "bye\n");
                sh(&here, &["add", "."]);
                sh(&here, &["commit", "-q", "-m", "first"]);
                sh(&here, &["push", "-q", "-u", "origin", "main"]);
            }
        }
        (root.join("here"), root.join("there"))
    }

    #[tokio::test]
    async fn unpushed_commits_and_uncommitted_files_arrive_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce(dir.path());
        let (here, there) = clones(&root);
        sh(&here, &["checkout", "-q", "-b", "feat/x"]);
        write(&here, "app/new.txt", "committed\n");
        sh(&here, &["add", "."]);
        sh(&here, &["commit", "-q", "-m", "nobody pushed this"]);
        write(&here, "app/keep.txt", "two\n");
        write(&here, "app/untracked.txt", "u\n");
        write(&here, "node_modules/dep.js", "big\n");
        std::fs::remove_file(here.join("app/gone.txt")).unwrap();
        let before = sh(&here, &["status", "--porcelain"]);

        let bundle = root.join("files.bundle");
        let known = known_commits(&there).await;
        assert_eq!(known.len(), 1);
        let packed = pack(&here.join("app"), ID, &known, &bundle).await.unwrap();
        assert_eq!(packed.branch.as_deref(), Some("feat/x"));
        assert_eq!(packed.folder, "app");
        // The source is as it was, and keeps no ref of ours.
        assert_eq!(sh(&here, &["status", "--porcelain"]), before);
        assert_eq!(sh(&here, &["for-each-ref", "refs/halterio"]), "");

        let repos = Repos::with_worktrees_root(&root.join("data"), "b", root.join("trees"));
        let (tree, cwd) = unpack(&repos, &there, ID, &packed, &bundle).await.unwrap();
        assert_eq!(tree.branch, "feat/x");
        assert_eq!(cwd, Path::new(&tree.path).join("app"));
        assert_eq!(sh(&cwd, &["rev-parse", "HEAD"]), packed.head);
        assert_eq!(sh(&cwd, &["branch", "--show-current"]), "feat/x");
        let lines = |text: String| {
            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
            lines.sort();
            lines
        };
        assert_eq!(lines(sh(&cwd, &["status", "--porcelain"])), lines(before));
        assert_eq!(
            std::fs::read_to_string(cwd.join("keep.txt")).unwrap(),
            "two\n"
        );
        assert_eq!(
            std::fs::read_to_string(cwd.join("untracked.txt")).unwrap(),
            "u\n"
        );
        assert!(!cwd.join("gone.txt").exists());
        assert!(!Path::new(&tree.path).join("node_modules").exists());
        assert_eq!(sh(&there, &["for-each-ref", "refs/halterio"]), "");
        // The checkout already there is untouched.
        assert_eq!(sh(&there, &["status", "--porcelain"]), "");
        assert_eq!(sh(&there, &["branch", "--show-current"]), "main");
    }

    #[tokio::test]
    async fn a_branch_name_already_taken_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce(dir.path());
        let (here, there) = clones(&root);
        let bundle = root.join("files.bundle");
        let packed = pack(&here, ID, &known_commits(&there).await, &bundle)
            .await
            .unwrap();
        let repos = Repos::with_worktrees_root(&root.join("data"), "b", root.join("trees"));
        let (tree, cwd) = unpack(&repos, &there, ID, &packed, &bundle).await.unwrap();
        assert!(tree.branch.starts_with("halterio/"), "{}", tree.branch);
        assert_eq!(cwd, Path::new(&tree.path));
        assert_eq!(sh(&cwd, &["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn a_folder_outside_the_project_is_refused() {
        for folder in ["../elsewhere", "/etc", "a/../../b", ".git/hooks"] {
            assert!(plain_folder(folder).is_err(), "{folder}");
        }
        assert!(plain_folder("").is_ok() && plain_folder("apps/web").is_ok());
    }

    #[test]
    fn a_link_never_leads_the_session_out_of_its_project() {
        let dir = tempfile::tempdir().unwrap();
        let (root, outside) = (dir.path().join("tree"), dir.path().join("outside"));
        std::fs::create_dir_all(root.join("apps")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let link = root.join("apps").join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        // A junction: unlike a symlink it needs no privilege.
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(folder_inside(&root, Path::new("apps/link")).is_err());
        assert!(folder_inside(&root, Path::new("apps/link/new")).is_err());
        assert!(!outside.join("new").exists());
        let made = folder_inside(&root, Path::new("apps/web")).unwrap();
        assert!(made.is_dir());
        assert_eq!(folder_inside(&root, Path::new("")).unwrap(), root);
    }

    #[test]
    fn pieces_land_where_they_belong() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Staging::of(dir.path(), "../../x").is_err());
        let never = Staging::of(dir.path(), ID).unwrap();
        assert!(never.put(HandoffFile::Files, 0, b"x").is_err());
        let staging = Staging::begin(
            dir.path(),
            ID,
            "/repo",
            &Started {
                session_id: "night".into(),
                by: Some("laptop".into()),
            },
        )
        .unwrap();
        assert_eq!(staging.started().unwrap().session_id, "night");
        staging.put(HandoffFile::Files, 0, b"abc").unwrap();
        staging.put(HandoffFile::Files, 3, b"def").unwrap();
        // Sent again because its answer got lost.
        staging.put(HandoffFile::Files, 3, b"def").unwrap();
        assert!(staging.put(HandoffFile::Files, 9, b"!").is_err());
        assert_eq!(
            std::fs::read(staging.file(HandoffFile::Files)).unwrap(),
            b"abcdef"
        );
        assert_eq!(staging.project().unwrap(), Path::new("/repo"));
        staging.remove();
        assert!(staging.project().is_err());
    }

    /// The canonical folder without Windows' `\\?\` prefix, which git
    /// doesn't take.
    fn dunce(path: &Path) -> PathBuf {
        let path = path.canonicalize().unwrap();
        let text = path.to_string_lossy().into_owned();
        PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
    }
}
