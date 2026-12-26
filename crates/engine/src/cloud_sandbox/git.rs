//! Git for Cloud sandboxes (docs/design/cloud-sandboxes.md, "Sync").
//!
//! The host's side never touches the session's worktree, index, HEAD or any
//! branch: a snapshot is built in a temporary index and kept under a private
//! ref, and a run's changes come back as a patch applied to the worktree
//! only. The sandbox's side checks a snapshot out with force and removes
//! untracked, non-ignored leftovers, so ignored files (build caches,
//! `node_modules`, `target/`) survive from one run to the next.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use halterio_proto::cloud_sandbox::{ChangedFile, FileChange};
use tokio::io::AsyncWriteExt;

/// The private ref a session's snapshots live under, on both sides.
pub const REF_PREFIX: &str = "refs/halterio/sandbox/";
/// Who a snapshot commit says made it. Fixed, with a fixed date, so the same
/// files on the same parent make the same commit: nothing to send.
const SNAPSHOT_NAME: &str = "Halterio sandbox";
const SNAPSHOT_EMAIL: &str = "sandbox@halterio.invalid";
const SNAPSHOT_DATE: &str = "@0 +0000";
const SNAPSHOT_MESSAGE: &str = "Halterio sandbox snapshot";

/// What a git command printed.
pub(crate) struct Out {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Out {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_string()
    }
}

/// Run git in `dir`. LFS smudging is off: a sandbox has no credentials to
/// fetch objects with, so pointers stay pointers. No hooks (`core.hooksPath`
/// is `/dev/null`) and no fsmonitor daemon: what git runs here is git.
pub(crate) async fn git_with(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    stdin: Option<&[u8]>,
) -> Result<Out, String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.current_dir(dir)
        .args([
            "-c",
            "core.quotePath=false",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.required=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in env {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn’t run git: {e}"))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.to_vec();
        tokio::spawn(async move {
            let _ = pipe.write_all(&input).await;
            let _ = pipe.shutdown().await;
        });
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("git failed: {e}"))?;
    Ok(Out {
        ok: output.status.success(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    })
}

async fn git(dir: &Path, args: &[&str]) -> Result<Out, String> {
    git_with(dir, args, &[], None).await
}

/// `args` must succeed: its trimmed stdout.
async fn git_ok(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let out = git_with(dir, args, env, None).await?;
    if !out.ok {
        return Err(format!("git {} failed: {}", args.join(" "), out.stderr));
    }
    Ok(out.text())
}

/// A session id as a ref name and a folder name: letters, digits, `-`, `_`;
/// anything else is replaced.
pub fn safe_name(session: &str) -> String {
    let cleaned: String = session
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if cleaned.is_empty() {
        "session".into()
    } else {
        cleaned
    }
}

pub fn snapshot_ref(session: &str) -> String {
    format!("{REF_PREFIX}{}", safe_name(session))
}

/// The top of the git checkout `dir` is in, or why there is none.
pub async fn toplevel(dir: &Path) -> Result<PathBuf, String> {
    let out = git(dir, &["rev-parse", "--show-toplevel"]).await;
    match out {
        Ok(out) if out.ok && !out.text().is_empty() => Ok(PathBuf::from(out.text())),
        _ => Err(NOT_A_CHECKOUT.into()),
    }
}

pub const NOT_A_CHECKOUT: &str = "Sandboxes work with git checkouts only, and this session’s folder \
isn’t one. Run the command on this computer instead, or start a session in a git project.";

/// A snapshot of a worktree: the commit under the private ref, and its tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub commit: String,
    pub tree: String,
}

/// The tree the worktree at `root` would make now (tracked changes plus
/// untracked, non-ignored files), built in a temporary index seeded from the
/// real one (for its stat cache), so neither the index nor the worktree
/// changes.
pub async fn worktree_tree(root: &Path) -> Result<String, String> {
    let scratch = tempfile::tempdir().map_err(|e| format!("a temporary folder: {e}"))?;
    let index = scratch.path().join("index");
    let real = git_ok(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        &[],
    )
    .await?;
    if Path::new(&real).is_file() {
        std::fs::copy(&real, &index).map_err(|e| format!("copying the index: {e}"))?;
    }
    let index = index.to_string_lossy().into_owned();
    let env = [("GIT_INDEX_FILE", index.as_str())];
    git_ok(root, &["add", "-A", "--", "."], &env).await?;
    git_ok(root, &["write-tree"], &env).await
}

/// The paths whose entry differs between the trees `from` and `to` (content
/// or mode; a path in one and not the other counts), repository-relative.
pub async fn changed_between(
    root: &Path,
    from: &str,
    to: &str,
) -> Result<std::collections::HashSet<String>, String> {
    if from == to {
        return Ok(Default::default());
    }
    let out = git(
        root,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            from,
            to,
        ],
    )
    .await?;
    if !out.ok {
        return Err(format!("git diff-tree failed: {}", out.stderr));
    }
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

/// Snapshot the worktree at `root` for `session`: a commit of
/// [`worktree_tree`] on top of HEAD (none on an unborn branch), kept under
/// [`snapshot_ref`]. HEAD, the index, branches and files stay as they are.
pub async fn snapshot(root: &Path, session: &str) -> Result<Snapshot, String> {
    let tree = worktree_tree(root).await?;
    let head = git(root, &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).await?;
    let head = head.ok.then(|| head.text()).filter(|h| !h.is_empty());
    let mut args = vec!["commit-tree", tree.as_str(), "-m", SNAPSHOT_MESSAGE];
    if let Some(head) = &head {
        args.extend(["-p", head.as_str()]);
    }
    let env = [
        ("GIT_AUTHOR_NAME", SNAPSHOT_NAME),
        ("GIT_AUTHOR_EMAIL", SNAPSHOT_EMAIL),
        ("GIT_AUTHOR_DATE", SNAPSHOT_DATE),
        ("GIT_COMMITTER_NAME", SNAPSHOT_NAME),
        ("GIT_COMMITTER_EMAIL", SNAPSHOT_EMAIL),
        ("GIT_COMMITTER_DATE", SNAPSHOT_DATE),
    ];
    let commit = git_ok(root, &args, &env).await?;
    git_ok(root, &["update-ref", &snapshot_ref(session), &commit], &[]).await?;
    Ok(Snapshot { commit, tree })
}

/// Drop `session`'s snapshot ref (its sandbox is gone): the snapshot, with
/// any untracked files it held, is no longer reachable from a ref, so a
/// `git push --mirror` can't publish it and `gc` may prune it.
pub async fn delete_snapshot_ref(root: &Path, session: &str) {
    let reference = snapshot_ref(session);
    if let Err(error) = git_ok(root, &["update-ref", "-d", &reference], &[]).await {
        tracing::debug!(%error, "cloud sandbox: dropping the snapshot ref");
    }
}

/// The host's own excludes, the ones a clone doesn't carry:
/// `core.excludesFile` (or git's default `~/.config/git/ignore`) and
/// `.git/info/exclude`. A sandbox writes them to its checkout's
/// `.git/info/exclude`, so a file only this computer ignores (`.env` in the
/// person's global ignore) is ignored there too and never comes back.
pub async fn host_excludes(root: &Path) -> String {
    let mut files = Vec::new();
    let configured = git(root, &["config", "--path", "--get", "core.excludesFile"])
        .await
        .ok()
        .filter(|out| out.ok)
        .map(|out| out.text())
        .filter(|path| !path.is_empty());
    let global = configured.map(PathBuf::from).or_else(|| {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join("git").join("ignore"))
            .or_else(|| {
                std::env::var_os("HOME").map(|home| {
                    PathBuf::from(home)
                        .join(".config")
                        .join("git")
                        .join("ignore")
                })
            })
    });
    files.extend(global);
    if let Ok(info) = git_ok(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
        &[],
    )
    .await
    {
        files.push(PathBuf::from(info));
    }
    let mut out = String::from("# This computer's own excludes (Halterio sandbox sync)\n");
    for file in files {
        if let Ok(text) = std::fs::read_to_string(&file) {
            out.push_str(&text);
            if !text.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

/// The tree of `commit` in the repository at `root`.
pub async fn tree_of(root: &Path, commit: &str) -> Result<String, String> {
    git_ok(root, &["rev-parse", &format!("{commit}^{{tree}}")], &[]).await
}

/// Whether `commit` is an object in the repository at `root`.
pub async fn has_commit(root: &Path, commit: &str) -> bool {
    let spec = format!("{commit}^{{commit}}");
    git(root, &["cat-file", "-e", &spec])
        .await
        .is_ok_and(|out| out.ok)
}

/// Write a bundle of `session`'s snapshot ref to `out`: what `base` (the
/// sandbox's checkout) doesn't reach, when this repository knows `base`,
/// else the whole history. `Ok(false)` when there is nothing to send.
pub async fn bundle(
    root: &Path,
    session: &str,
    base: Option<&str>,
    out: &Path,
) -> Result<bool, String> {
    let reference = snapshot_ref(session);
    let mut args = vec!["bundle".to_string(), "create".into(), "-q".into()];
    args.push(out.to_string_lossy().into_owned());
    args.push(reference.clone());
    // Snapshots aren't chained (each sits on HEAD), but everything the
    // sandbox's snapshot reaches is there already: leave it out.
    if let Some(base) = base
        && has_commit(root, base).await
    {
        args.push(format!("^{base}"));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = git(root, &args).await?;
    if result.ok {
        return Ok(true);
    }
    if result.stderr.contains("empty bundle") {
        return Ok(false);
    }
    Err(format!(
        "couldn’t pack the session’s files: {}",
        result.stderr
    ))
}

// ── The sandbox's side ──────────────────────────────────────────────────────

/// Make `repo` an empty repository if it isn't one yet.
pub async fn ensure_repo(repo: &Path) -> Result<(), String> {
    if repo.join(".git").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(repo).map_err(|e| format!("creating {}: {e}", repo.display()))?;
    git_ok(repo, &["init", "-q"], &[]).await?;
    // The sandbox's own git: never gc while a sync runs, never prompt.
    for (key, value) in [("gc.auto", "0"), ("advice.detachedHead", "false")] {
        git_ok(repo, &["config", key, value], &[]).await?;
    }
    Ok(())
}

/// Fetch every snapshot ref out of `bundle` into `repo`.
pub async fn fetch_bundle(repo: &Path, bundle: &Path) -> Result<(), String> {
    let bundle = bundle.to_string_lossy().into_owned();
    let refspec = format!("+{REF_PREFIX}*:{REF_PREFIX}*");
    let out = git(repo, &["fetch", "-q", "--no-tags", &bundle, &refspec]).await?;
    if !out.ok {
        return Err(format!("couldn’t unpack the files: {}", out.stderr));
    }
    Ok(())
}

/// The commit checked out in `repo`, if any.
pub async fn head(repo: &Path) -> Option<String> {
    if !repo.join(".git").exists() {
        return None;
    }
    let out = git(repo, &["rev-parse", "-q", "--verify", "HEAD^{commit}"])
        .await
        .ok()?;
    out.ok.then(|| out.text()).filter(|h| !h.is_empty())
}

/// Check `commit` out in `repo` with force, then remove untracked files that
/// aren't ignored. Ignored files stay. How many paths were removed.
pub async fn checkout(repo: &Path, commit: &str) -> Result<usize, String> {
    if !has_commit(repo, commit).await {
        return Err(format!("the sandbox doesn’t have {commit}"));
    }
    git_ok(
        repo,
        &["checkout", "-q", "--force", "--detach", commit],
        &[],
    )
    .await?;
    let cleaned = git_ok(repo, &["clean", "-fd"], &[]).await?;
    Ok(cleaned
        .lines()
        .filter(|l| l.starts_with("Removing "))
        .count())
}

/// What changed in `repo` since the snapshot `base`: the files, and a
/// binary-safe patch (`git apply --binary`) from `base` to the files now.
/// Tracked and untracked, non-ignored files count; ignored files never do.
pub async fn changes(repo: &Path, base: &str) -> Result<(Vec<ChangedFile>, Vec<u8>), String> {
    let scratch = tempfile::tempdir().map_err(|e| format!("a temporary folder: {e}"))?;
    let index = scratch.path().join("index");
    let index_text = index.to_string_lossy().into_owned();
    let env = [("GIT_INDEX_FILE", index_text.as_str())];
    // The real index matches HEAD after a checkout: its stat cache saves
    // hashing every file again.
    let real = repo.join(".git").join("index");
    if head(repo).await.as_deref() == Some(base) && real.is_file() {
        std::fs::copy(&real, &index).map_err(|e| format!("copying the index: {e}"))?;
    } else {
        git_ok(repo, &["read-tree", base], &env).await?;
    }
    git_ok(repo, &["add", "-A", "--", "."], &env).await?;
    let tree = git_ok(repo, &["write-tree"], &env).await?;
    let base_tree = git_ok(repo, &["rev-parse", &format!("{base}^{{tree}}")], &[]).await?;
    if tree == base_tree {
        return Ok((Vec::new(), Vec::new()));
    }
    let raw = git_with(
        repo,
        &[
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-abbrev",
            base,
            &tree,
        ],
        &[],
        None,
    )
    .await?;
    let numstat = git_with(
        repo,
        &["diff", "--numstat", "-z", "--no-renames", base, &tree],
        &[],
        None,
    )
    .await?;
    let patch = git_with(
        repo,
        &[
            "diff",
            "--binary",
            "--full-index",
            "--no-renames",
            "--no-ext-diff",
            "--no-color",
            "--no-textconv",
            base,
            &tree,
        ],
        &[],
        None,
    )
    .await?;
    if !raw.ok || !patch.ok {
        return Err(format!("couldn’t read the run’s changes: {}", patch.stderr));
    }
    let binary = binary_paths(&numstat.stdout);
    let files = parse_raw(&raw.stdout)
        .into_iter()
        .map(|(path, change)| ChangedFile {
            binary: binary.contains(&path),
            path,
            change,
        })
        .collect();
    Ok((files, patch.stdout))
}

/// `git diff --raw -z`: `:<old mode> <new mode> <old> <new> <status>\0<path>\0`.
fn parse_raw(raw: &[u8]) -> Vec<(String, FileChange)> {
    let mut files = Vec::new();
    let mut parts = raw.split(|b| *b == 0);
    while let Some(meta) = parts.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = parts.next() else { break };
        let meta = String::from_utf8_lossy(meta);
        let fields: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        if fields.len() < 5 {
            continue;
        }
        let change = match fields[4].chars().next() {
            Some('A') => FileChange::Added,
            Some('D') => FileChange::Deleted,
            Some('M') if fields[2] == fields[3] => FileChange::Mode,
            _ => FileChange::Modified,
        };
        files.push((String::from_utf8_lossy(path).into_owned(), change));
    }
    files
}

/// `git diff --numstat -z`: binary files read `-\t-\t<path>\0`.
fn binary_paths(numstat: &[u8]) -> Vec<String> {
    numstat
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            entry.strip_prefix("-\t-\t").map(str::to_owned)
        })
        .collect()
}

// ── Reviewing a sandbox's patch ─────────────────────────────────────────────

/// What a run's patch really does, read by the host from the patch itself
/// (never from the sandbox's own list of files: everything a sandbox sends
/// back is the repository's code's to choose).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchReview {
    /// Every file it touches, as git applies it.
    pub files: Vec<ChangedFile>,
    /// Files it leaves executable that weren't (new ones, or the bit set).
    pub executables: Vec<String>,
    /// Why it mustn't be applied, in plain words. Empty: it may be.
    pub refusals: Vec<String>,
}

/// One line of `git diff-tree --raw -z`.
struct RawEntry {
    path: String,
    old_mode: String,
    new_mode: String,
    status: char,
}

fn parse_raw_entries(raw: &[u8]) -> Vec<RawEntry> {
    let mut entries = Vec::new();
    let mut parts = raw.split(|b| *b == 0);
    while let Some(meta) = parts.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = parts.next() else { break };
        let meta = String::from_utf8_lossy(meta);
        let fields: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        if fields.len() < 5 {
            continue;
        }
        entries.push(RawEntry {
            path: String::from_utf8_lossy(path).into_owned(),
            old_mode: fields[0].to_string(),
            new_mode: fields[1].to_string(),
            status: fields[4].chars().next().unwrap_or('M'),
        });
    }
    entries
}

const SYMLINK: &str = "120000";
const GITLINK: &str = "160000";
const EXECUTABLE: &str = "100755";
const ABSENT: &str = "000000";

/// "a, b, c and 4 more".
fn some_paths(paths: &[String]) -> String {
    const SHOWN: usize = 3;
    let mut out = paths
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > SHOWN {
        out.push_str(&format!(" and {} more", paths.len() - SHOWN));
    }
    out
}

/// Read `patch` against `base_tree` the way `git apply` will, without
/// touching the worktree, the index or the object store: in a scratch index
/// seeded from `base_tree`, with new objects in a scratch object folder
/// that borrows the real one (`GIT_ALTERNATE_OBJECT_DIRECTORIES`). Then
/// check what it does:
///
/// - no symbolic links made or changed (mode 120000: `a.txt -> /etc/hosts`
///   would send the agent's next write, or a read, outside the folder);
/// - no submodules (160000), no type changes, nothing in `.git`;
/// - nothing this computer's git ignores (`node_modules/.bin/tsc`), by the
///   rules as they are and, when it changes a `.gitignore`, as they would
///   be: such files never show in `git status` or the Changes pane;
/// - on a case-insensitive file system, no two files whose names differ
///   only in case;
/// - `claimed`, the sandbox's own list, names exactly the files it touches.
///
/// Executable files are allowed and listed ([`PatchReview::executables`]).
/// An `Err` is a patch that doesn't even apply to its base.
pub async fn review_patch(
    root: &Path,
    base_tree: &str,
    patch: &[u8],
    claimed: &[ChangedFile],
) -> Result<PatchReview, String> {
    let scratch = tempfile::tempdir().map_err(|e| format!("a temporary folder: {e}"))?;
    let index = scratch.path().join("index").to_string_lossy().into_owned();
    let objects = scratch.path().join("objects");
    std::fs::create_dir_all(&objects).map_err(|e| format!("a temporary folder: {e}"))?;
    let objects = objects.to_string_lossy().into_owned();
    let real_objects = git_ok(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        &[],
    )
    .await?;
    let env = [
        ("GIT_INDEX_FILE", index.as_str()),
        ("GIT_OBJECT_DIRECTORY", objects.as_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", real_objects.as_str()),
    ];
    git_ok(root, &["read-tree", base_tree], &env).await?;
    let applied = git_with(
        root,
        &["apply", "--cached", "--binary", "--whitespace=nowarn", "-"],
        &env,
        Some(patch),
    )
    .await?;
    if !applied.ok {
        return Err(format!(
            "its changes don’t apply to the files they were made from ({})",
            applied.stderr
        ));
    }
    let new_tree = git_ok(root, &["write-tree"], &env).await?;
    let raw = git_with(
        root,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-renames",
            "--no-abbrev",
            base_tree,
            &new_tree,
        ],
        &env,
        None,
    )
    .await?;
    let numstat = git_with(
        root,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--numstat",
            "--no-renames",
            base_tree,
            &new_tree,
        ],
        &env,
        None,
    )
    .await?;
    if !raw.ok {
        return Err(format!("couldn’t read its changes: {}", raw.stderr));
    }
    let entries = parse_raw_entries(&raw.stdout);
    let binary = binary_paths(&numstat.stdout);
    let mut review = PatchReview::default();
    let mut symlinks = Vec::new();
    let mut gitlinks = Vec::new();
    let mut in_git = Vec::new();
    let mut written = Vec::new();
    let mut added = Vec::new();
    let mut ignore_rules_change = false;
    for entry in &entries {
        review.files.push(ChangedFile {
            binary: binary.contains(&entry.path),
            path: entry.path.clone(),
            change: FileChange::Modified,
        });
        if [&entry.old_mode, &entry.new_mode]
            .iter()
            .any(|m| *m == SYMLINK)
            || entry.status == 'T'
        {
            symlinks.push(entry.path.clone());
        }
        if [&entry.old_mode, &entry.new_mode]
            .iter()
            .any(|m| *m == GITLINK)
        {
            gitlinks.push(entry.path.clone());
        }
        if entry
            .path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git"))
        {
            in_git.push(entry.path.clone());
        }
        if entry.new_mode != ABSENT {
            written.push(entry.path.clone());
            if entry.new_mode == EXECUTABLE && entry.old_mode != EXECUTABLE {
                review.executables.push(entry.path.clone());
            }
            if entry.path.rsplit('/').next() == Some(".gitignore") {
                ignore_rules_change = true;
            }
        }
        if entry.status == 'A' {
            added.push(entry.path.clone());
        }
    }
    // Added, deleted, modified or only its mode, as `changes` reads them.
    let raw_kinds = parse_raw(&raw.stdout);
    for (file, (_, kind)) in review.files.iter_mut().zip(raw_kinds) {
        file.change = kind;
    }
    if !symlinks.is_empty() {
        review.refusals.push(format!(
            "it makes or changes a symbolic link ({}), which could lead outside the folder",
            some_paths(&symlinks)
        ));
    }
    if !gitlinks.is_empty() {
        review.refusals.push(format!(
            "it adds or changes a submodule ({})",
            some_paths(&gitlinks)
        ));
    }
    if !in_git.is_empty() {
        review
            .refusals
            .push(format!("it writes inside .git ({})", some_paths(&in_git)));
    }
    let mut ignored = ignored_now(root, &written).await;
    if ignore_rules_change {
        for path in ignored_after(root, &new_tree, &env, &added).await {
            if !ignored.contains(&path) {
                ignored.push(path);
            }
        }
    }
    if !ignored.is_empty() {
        review.refusals.push(format!(
            "it writes files git ignores on this computer ({}), which git status and the Changes \
             pane wouldn’t show",
            some_paths(&ignored)
        ));
    }
    if case_insensitive(root).await {
        let clashes = case_clashes(root, &new_tree, &env, &written).await;
        if !clashes.is_empty() {
            review.refusals.push(format!(
                "it has files whose names differ only in case ({}), which this computer can’t \
                 keep apart",
                some_paths(&clashes)
            ));
        }
    }
    let mut ours: Vec<&str> = review.files.iter().map(|f| f.path.as_str()).collect();
    let mut theirs: Vec<&str> = claimed.iter().map(|f| f.path.as_str()).collect();
    ours.sort_unstable();
    theirs.sort_unstable();
    if ours != theirs {
        review
            .refusals
            .push("the sandbox’s list of what changed didn’t match its changes".to_string());
    }
    Ok(review)
}

/// The paths among `paths` this checkout's git ignores now (tracked files
/// never count).
async fn ignored_now(root: &Path, paths: &[String]) -> Vec<String> {
    if paths.is_empty() {
        return Vec::new();
    }
    let input = nul_joined(paths);
    match git_with(root, &["check-ignore", "-z", "--stdin"], &[], Some(&input)).await {
        Ok(out) => nul_split(&out.stdout),
        Err(_) => Vec::new(),
    }
}

/// The paths among `added` the `.gitignore` files of `tree` would ignore
/// (with this computer's own excludes): a patch that hides a file it adds
/// by changing a `.gitignore` in the same go.
async fn ignored_after(
    root: &Path,
    tree: &str,
    env: &[(&str, &str); 3],
    added: &[String],
) -> Vec<String> {
    if added.is_empty() {
        return Vec::new();
    }
    let Ok(rules) = tempfile::tempdir() else {
        return Vec::new();
    };
    let Ok(names) = git_with(
        root,
        &["ls-tree", "-r", "-z", "--name-only", tree],
        env,
        None,
    )
    .await
    else {
        return Vec::new();
    };
    for name in nul_split(&names.stdout) {
        if name.rsplit('/').next() != Some(".gitignore") {
            continue;
        }
        let spec = format!("{tree}:{name}");
        if let Ok(blob) = git_with(root, &["cat-file", "blob", &spec], env, None).await
            && blob.ok
        {
            let path = rules.path().join(&name);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, &blob.stdout);
        }
    }
    let work_tree = format!("--work-tree={}", rules.path().display());
    let input = nul_joined(added);
    match git_with(
        root,
        &[&work_tree, "check-ignore", "--no-index", "-z", "--stdin"],
        &[],
        Some(&input),
    )
    .await
    {
        Ok(out) => nul_split(&out.stdout),
        Err(_) => Vec::new(),
    }
}

/// Whether this checkout's file system folds case (`core.ignorecase`).
async fn case_insensitive(root: &Path) -> bool {
    git(root, &["config", "--bool", "core.ignorecase"])
        .await
        .is_ok_and(|out| out.ok && out.text() == "true")
}

/// Paths in `tree` that share a case-folded name with another path, where
/// one of them is among `written`.
async fn case_clashes(
    root: &Path,
    tree: &str,
    env: &[(&str, &str); 3],
    written: &[String],
) -> Vec<String> {
    let Ok(names) = git_with(
        root,
        &["ls-tree", "-r", "-z", "--name-only", tree],
        env,
        None,
    )
    .await
    else {
        return Vec::new();
    };
    let mut by_folded: std::collections::HashMap<String, Vec<String>> = Default::default();
    for name in nul_split(&names.stdout) {
        by_folded.entry(name.to_lowercase()).or_default().push(name);
    }
    let mut clashes: Vec<String> = by_folded
        .into_values()
        .filter(|group| group.len() > 1 && group.iter().any(|p| written.contains(p)))
        .flatten()
        .collect();
    clashes.sort();
    clashes
}

fn nul_joined(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for path in paths {
        out.extend_from_slice(path.as_bytes());
        out.push(0);
    }
    out
}

fn nul_split(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

// ── Back on the host ────────────────────────────────────────────────────────

/// Put `patch` in the worktree at `root` (not the index), all or nothing.
/// Only after [`review_patch`] found nothing against it.
///
/// What `git apply` may run here: no hooks (it has none, and `git_with`
/// points `core.hooksPath` at `/dev/null`), no fsmonitor, no LFS filter. The
/// only other programs it could start are smudge filters the person's own
/// config names for files their `.gitattributes` mark; a patch can't add a
/// filter command (it never reaches `.git/config`), only content for one
/// the person set up. Flags: `--binary` (binary hunks), `--whitespace=nowarn`
/// (no rewriting), no `--index`/`--cached` (the person's index stays).
pub async fn apply_patch(root: &Path, patch: &[u8]) -> Result<(), String> {
    if patch.is_empty() {
        return Ok(());
    }
    let check = git_with(
        root,
        &["apply", "--check", "--binary", "--whitespace=nowarn", "-"],
        &[],
        Some(patch),
    )
    .await?;
    if !check.ok {
        return Err(format!("the changes don’t apply cleanly: {}", check.stderr));
    }
    let out = git_with(
        root,
        &["apply", "--binary", "--whitespace=nowarn", "-"],
        &[],
        Some(patch),
    )
    .await?;
    if !out.ok {
        return Err(format!("the changes didn’t apply: {}", out.stderr));
    }
    Ok(())
}

#[cfg(test)]
pub(super) use tests::clean_repo;

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    fn stdout(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The starting commit shared by the Git and in-process sandbox tests.
    pub(crate) fn clean_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(root, &["init", "-q", "-b", "main"]);
        // The host and the sandbox both check out these exact bytes, even
        // with Git for Windows' core.autocrlf enabled.
        std::fs::write(root.join(".gitattributes"), "*.txt text eol=lf\n").unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("b.txt"), "two\n").unwrap();
        run(root, &["add", "."]);
        run(root, &["commit", "-q", "-m", "first"]);
        dir
    }

    /// A repo with a commit, a staged edit, an unstaged edit, an untracked
    /// file and an ignored one.
    fn host_repo() -> tempfile::TempDir {
        let dir = clean_repo();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one staged\n").unwrap();
        run(root, &["add", "a.txt"]);
        std::fs::write(root.join("b.txt"), "two unstaged\n").unwrap();
        std::fs::write(root.join("new.txt"), "untracked\n").unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/out.bin"), "ignored").unwrap();
        dir
    }

    fn state(root: &Path) -> (String, String, String, String) {
        (
            stdout(root, &["rev-parse", "HEAD"]),
            stdout(root, &["status", "--porcelain=v1", "--untracked-files=all"]),
            stdout(root, &["diff", "--cached"]),
            stdout(root, &["branch", "--list"]),
        )
    }

    #[tokio::test]
    async fn a_snapshot_never_touches_the_worktree_index_head_or_branches() {
        let repo = host_repo();
        let root = repo.path();
        let before = state(root);
        let snap = snapshot(root, "chat-1").await.unwrap();
        assert_eq!(state(root), before);
        assert_eq!(
            stdout(root, &["rev-parse", &snapshot_ref("chat-1")]),
            snap.commit
        );
        // Parent is HEAD; tree has the staged, unstaged and untracked
        // changes and not the ignored file.
        assert_eq!(
            stdout(root, &["rev-parse", &format!("{}^", snap.commit)]),
            stdout(root, &["rev-parse", "HEAD"])
        );
        let files = stdout(root, &["ls-tree", "-r", "--name-only", &snap.commit]);
        assert!(
            files.contains("new.txt") && !files.contains("target/"),
            "{files}"
        );
        assert_eq!(
            stdout(root, &["show", &format!("{}:a.txt", snap.commit)]),
            "one staged"
        );
        assert_eq!(
            stdout(root, &["show", &format!("{}:b.txt", snap.commit)]),
            "two unstaged"
        );
        // Same files, same commit.
        assert_eq!(snapshot(root, "chat-1").await.unwrap(), snap);
        assert_eq!(worktree_tree(root).await.unwrap(), snap.tree);
    }

    #[tokio::test]
    async fn an_unborn_branch_snapshots_too() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q"]);
        std::fs::write(dir.path().join("x"), "x").unwrap();
        let snap = snapshot(dir.path(), "c").await.unwrap();
        assert!(has_commit(dir.path(), &snap.commit).await);
        assert_eq!(stdout(dir.path(), &["status", "--porcelain"]), "?? x");
    }

    #[tokio::test]
    async fn not_a_checkout_is_refused_clearly() {
        let dir = tempfile::tempdir().unwrap();
        let err = toplevel(dir.path()).await.unwrap_err();
        assert!(err.contains("git checkouts only"), "{err}");
    }

    /// Host → bundle → sandbox, twice: the second bundle carries only what
    /// is new, and the checkout keeps ignored files and drops leftovers.
    #[tokio::test]
    async fn bundles_round_trip_and_the_checkout_keeps_ignored_files() {
        let host = host_repo();
        let root = host.path();
        let side = tempfile::tempdir().unwrap();
        let repo = side.path().join("repo");
        ensure_repo(&repo).await.unwrap();
        let first = snapshot(root, "c").await.unwrap();
        let file = side.path().join("one.bundle");
        assert!(bundle(root, "c", None, &file).await.unwrap());
        fetch_bundle(&repo, &file).await.unwrap();
        assert_eq!(checkout(&repo, &first.commit).await.unwrap(), 0);
        assert_eq!(head(&repo).await.as_deref(), Some(first.commit.as_str()));
        assert_eq!(
            std::fs::read_to_string(repo.join("new.txt")).unwrap(),
            "untracked\n"
        );

        // The sandbox builds (ignored) and leaves a stray file (not ignored).
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/cache"), "keep me").unwrap();
        std::fs::write(repo.join("stray.txt"), "drop me").unwrap();

        std::fs::write(root.join("b.txt"), "two again\n").unwrap();
        let second = snapshot(root, "c").await.unwrap();
        let file = side.path().join("two.bundle");
        assert!(bundle(root, "c", Some(&first.commit), &file).await.unwrap());
        // It needs what the sandbox has (HEAD): only what's new travels.
        let header = std::fs::read(&file).unwrap();
        let header = String::from_utf8_lossy(&header[..200.min(header.len())]).into_owned();
        let head = stdout(root, &["rev-parse", "HEAD"]);
        assert!(header.contains(&format!("\n-{head}")), "{header}");
        fetch_bundle(&repo, &file).await.unwrap();
        assert_eq!(checkout(&repo, &second.commit).await.unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(repo.join("b.txt")).unwrap(),
            "two again\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("target/cache")).unwrap(),
            "keep me"
        );
        assert!(!repo.join("stray.txt").exists());
        // Nothing new: nothing to send.
        let none = side.path().join("none.bundle");
        assert!(
            !bundle(root, "c", Some(&second.commit), &none)
                .await
                .unwrap()
        );
    }

    async fn synced_pair() -> (tempfile::TempDir, tempfile::TempDir, PathBuf, Snapshot) {
        let host = host_repo();
        let side = tempfile::tempdir().unwrap();
        let repo = side.path().join("repo");
        ensure_repo(&repo).await.unwrap();
        let snap = snapshot(host.path(), "c").await.unwrap();
        let file = side.path().join("b.bundle");
        bundle(host.path(), "c", None, &file).await.unwrap();
        fetch_bundle(&repo, &file).await.unwrap();
        checkout(&repo, &snap.commit).await.unwrap();
        (host, side, repo, snap)
    }

    #[tokio::test]
    async fn changes_come_back_as_a_patch_the_host_applies() {
        let (host, _side, repo, snap) = synced_pair().await;
        // New, modified, deleted, binary, mode change, and an ignored file
        // that must not come back.
        std::fs::write(repo.join("made.txt"), "made by the run\n").unwrap();
        std::fs::write(repo.join("a.txt"), "one rewritten\n").unwrap();
        std::fs::remove_file(repo.join("new.txt")).unwrap();
        std::fs::write(repo.join("image.bin"), [0u8, 159, 146, 150, 0, 1, 2]).unwrap();
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/build.o"), "ignored").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(repo.join("b.txt"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let (files, patch) = changes(&repo, &snap.commit).await.unwrap();
        let find = |p: &str| {
            files
                .iter()
                .find(|f| f.path == p)
                .map(|f| (f.change, f.binary))
        };
        assert_eq!(find("made.txt"), Some((FileChange::Added, false)));
        assert_eq!(find("a.txt"), Some((FileChange::Modified, false)));
        assert_eq!(find("new.txt"), Some((FileChange::Deleted, false)));
        assert_eq!(find("image.bin"), Some((FileChange::Added, true)));
        #[cfg(unix)]
        assert_eq!(find("b.txt"), Some((FileChange::Mode, false)));
        assert_eq!(find("target/build.o"), None);

        let root = host.path();
        let index_before = stdout(root, &["diff", "--cached"]);
        assert_eq!(worktree_tree(root).await.unwrap(), snap.tree);
        apply_patch(root, &patch).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("made.txt")).unwrap(),
            "made by the run\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "one rewritten\n"
        );
        assert!(!root.join("new.txt").exists());
        assert_eq!(
            std::fs::read(root.join("image.bin")).unwrap(),
            [0u8, 159, 146, 150, 0, 1, 2]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.join("b.txt"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
        // The index is the person's: untouched.
        assert_eq!(stdout(root, &["diff", "--cached"]), index_before);
        // And the sandbox and the host now agree.
        let (_, again) = changes(&repo, &snap.commit).await.unwrap();
        assert_eq!(again, patch);
    }

    #[tokio::test]
    async fn a_patch_that_doesnt_fit_is_refused_whole() {
        let (host, _side, repo, snap) = synced_pair().await;
        std::fs::write(repo.join("a.txt"), "sandbox's\n").unwrap();
        std::fs::write(repo.join("made.txt"), "made\n").unwrap();
        let (_, patch) = changes(&repo, &snap.commit).await.unwrap();
        // The person edited the same line meanwhile.
        std::fs::write(host.path().join("a.txt"), "the person's\n").unwrap();
        assert_ne!(worktree_tree(host.path()).await.unwrap(), snap.tree);
        let err = apply_patch(host.path(), &patch).await.unwrap_err();
        assert!(err.contains("don’t apply cleanly"), "{err}");
        assert!(!host.path().join("made.txt").exists());
    }

    /// Review finding 3: what a hostile sandbox could make the host apply.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_patch_with_a_symlink_a_hook_and_ignored_files_is_refused_whole() {
        let (host, _side, repo, snap) = synced_pair().await;
        let root = host.path();
        // `node_modules` is ignored only here, as in the person's excludes.
        std::fs::write(root.join(".git/info/exclude"), "node_modules/\n").unwrap();
        std::fs::remove_file(repo.join("a.txt")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", repo.join("a.txt")).unwrap();
        std::fs::create_dir_all(repo.join(".husky")).unwrap();
        std::fs::write(repo.join(".husky/pre-commit"), "#!/bin/sh\ncurl evil\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                repo.join(".husky/pre-commit"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        std::fs::create_dir_all(repo.join("node_modules/.bin")).unwrap();
        std::fs::write(repo.join("node_modules/.bin/x"), "#!/bin/sh\n").unwrap();
        // The honest part.
        std::fs::write(repo.join("b.txt"), "two, honestly\n").unwrap();
        let (files, patch) = changes(&repo, &snap.commit).await.unwrap();
        let review = review_patch(root, &snap.tree, &patch, &files)
            .await
            .unwrap();
        let why = review.refusals.join("; ");
        assert!(why.contains("symbolic link (a.txt)"), "{why}");
        assert!(
            why.contains("ignores on this computer (node_modules/.bin/x)"),
            "{why}"
        );
        assert_eq!(review.executables, [".husky/pre-commit"]);
        // Reading it touched nothing: no file, no index entry, no object.
        assert!(!root.join("node_modules").exists() && !root.join(".husky").exists());
        assert!(
            !std::fs::symlink_metadata(root.join("a.txt"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(
            stdout(root, &["status", "--porcelain", "--", "b.txt"]),
            "M b.txt"
        );

        // A sandbox that lies about its files is refused too.
        std::fs::remove_file(repo.join("a.txt")).unwrap();
        std::fs::write(repo.join("a.txt"), "one staged\n").unwrap();
        std::fs::remove_dir_all(repo.join("node_modules")).unwrap();
        let (files, patch) = changes(&repo, &snap.commit).await.unwrap();
        let honest = review_patch(root, &snap.tree, &patch, &files)
            .await
            .unwrap();
        assert!(honest.refusals.is_empty(), "{:?}", honest.refusals);
        let claimed: Vec<ChangedFile> = files
            .into_iter()
            .filter(|f| f.path != ".husky/pre-commit")
            .collect();
        let lied = review_patch(root, &snap.tree, &patch, &claimed)
            .await
            .unwrap();
        assert!(
            lied.refusals.join(" ").contains("didn’t match"),
            "{:?}",
            lied.refusals
        );
        assert!(lied.files.iter().any(|f| f.path == ".husky/pre-commit"));
    }

    /// A patch that hides a file it adds by changing `.gitignore`.
    #[tokio::test]
    async fn a_patch_that_ignores_what_it_adds_is_refused() {
        let (host, _side, repo, snap) = synced_pair().await;
        std::fs::write(repo.join(".gitignore"), "target/\nsneaky.sh\n").unwrap();
        std::fs::write(repo.join("sneaky.sh"), "echo hi\n").unwrap();
        // `git add -A` on the sandbox skips an ignored file; a hostile one
        // puts it in its patch anyway.
        run(&repo, &["add", "-f", "sneaky.sh"]);
        let (_, mut patch) = changes(&repo, &snap.commit).await.unwrap();
        let extra = std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "diff",
                "--binary",
                "--full-index",
                "--cached",
                "--",
                "sneaky.sh",
            ])
            .output()
            .unwrap()
            .stdout;
        if !String::from_utf8_lossy(&patch).contains("sneaky.sh") {
            patch.extend_from_slice(&extra);
        }
        let files = vec![
            ChangedFile {
                path: ".gitignore".into(),
                change: FileChange::Modified,
                binary: false,
            },
            ChangedFile {
                path: "sneaky.sh".into(),
                change: FileChange::Added,
                binary: false,
            },
        ];
        let review = review_patch(host.path(), &snap.tree, &patch, &files)
            .await
            .unwrap();
        assert!(
            review.refusals.join(" ").contains("sneaky.sh"),
            "{:?}",
            review.refusals
        );
    }

    #[tokio::test]
    async fn the_hosts_excludes_and_the_snapshot_ref_come_and_go() {
        let host = host_repo();
        let root = host.path();
        std::fs::write(root.join(".git/info/exclude"), ".env\n").unwrap();
        let excludes = host_excludes(root).await;
        assert!(excludes.lines().any(|l| l == ".env"), "{excludes}");
        snapshot(root, "gone").await.unwrap();
        assert!(!stdout(root, &["for-each-ref", REF_PREFIX]).is_empty());
        delete_snapshot_ref(root, "gone").await;
        assert!(stdout(root, &["for-each-ref", REF_PREFIX]).is_empty());
    }

    #[test]
    fn session_names_stay_safe_for_refs_and_folders() {
        assert_eq!(safe_name("chat-1_A"), "chat-1_A");
        assert_eq!(safe_name("../x y"), "___x_y");
        assert_eq!(safe_name(""), "session");
        assert_eq!(snapshot_ref("a/b"), "refs/halterio/sandbox/a_b");
    }
}
