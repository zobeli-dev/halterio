//! What git says about the checkout a session continues from (§5.1, 15 to
//! 23). A command that fails refuses: it never reads as "clean" or as
//! "nothing to push". Nothing here changes the checkout, and no tracking ref
//! moves.

use std::path::{Path, PathBuf};
use std::time::Duration;

use halterio_proto::chat_continuation::{ContinuationRefusal, PushBy, reason};

use crate::git_command::{GIT_TIMEOUT, Output, git, run};

/// Longest origin may take to list its branches.
const ORIGIN_TIMEOUT: Duration = Duration::from_secs(45);
/// Longest a fetch of the branches that decide may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(90);
const NO_FETCH_HEAD: &str = "--no-write-fetch-head";

type Checked<T> = Result<T, ContinuationRefusal>;

/// Who else is there, for the sentences.
pub struct Around<'a> {
    pub source_name: &'a str,
    /// Another session at work in this checkout, by its title.
    pub at_work: Option<String>,
    pub push: PushBy,
}

/// A checkout another computer can go on from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    /// The top folder, spelled as the session's folder is.
    pub root: String,
    /// The session's folder below `root`, with forward slashes.
    pub subfolder: Option<String>,
    pub branch: Option<String>,
    pub commit: String,
    /// `origin` as git reads it, credentials included: never leaves here.
    pub origin: String,
    pub submodules: bool,
    pub hidden_edits: u32,
}

/// A read: no lock taken, no watcher started.
async fn read(root: &Path, args: &[&str]) -> Checked<Output> {
    let args: Vec<&str> = ["--no-optional-locks", "-c", "core.fsmonitor=false"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    git(root, &args)
        .await
        .map_err(|error| ContinuationRefusal::checkout_unreadable(&error.to_string()))
}

/// What a read that has to work printed, without its line end.
async fn answer(root: &Path, args: &[&str]) -> Checked<String> {
    let output = read(root, args).await?;
    if !output.success {
        return Err(ContinuationRefusal::checkout_unreadable(&output.stderr));
    }
    Ok(line(&output))
}

fn line(output: &Output) -> String {
    output.stdout.trim_end_matches(['\n', '\r']).to_owned()
}

/// The nearest folder with a `.git` at or above `path`: its checkout's top,
/// a linked worktree's too.
pub fn top_of(path: &Path) -> Option<PathBuf> {
    let path = std::fs::canonicalize(path).ok()?;
    path.ancestors()
        .find(|folder| folder.join(".git").exists())
        .map(Path::to_path_buf)
}

/// `HEAD`'s commit, `None` before the first one.
pub async fn head(cwd: &Path) -> Checked<Option<String>> {
    let output = read(cwd, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).await?;
    let commit = line(&output);
    Ok((output.success && !commit.is_empty()).then_some(commit))
}

/// The checks on the folder `cwd`, in their order. `expected` is the commit
/// an earlier look found.
pub async fn check(cwd: &Path, expected: Option<&str>, around: &Around<'_>) -> Checked<Checkout> {
    if !cwd.is_dir() {
        return Err(ContinuationRefusal::folder_gone());
    }
    let top = read(cwd, &["rev-parse", "--show-toplevel"]).await?;
    if !top.success {
        return Err(if top_of(cwd).is_some() {
            ContinuationRefusal::checkout_unreadable(&top.stderr)
        } else {
            ContinuationRefusal::not_git()
        });
    }
    let top = PathBuf::from(line(&top));
    let commit = head(cwd)
        .await?
        .ok_or_else(ContinuationRefusal::no_commits)?;
    if expected.is_some_and(|expected| expected != commit) {
        return Err(ContinuationRefusal::checkout_changed());
    }
    if let Some(operation) = in_progress(cwd).await? {
        return Err(ContinuationRefusal::git_in_progress(operation));
    }
    clean(&top, around).await?;

    let prefix = answer(cwd, &["rev-parse", "--show-prefix"]).await?;
    let subfolder = Some(prefix.trim_end_matches('/').to_owned()).filter(|sub| !sub.is_empty());
    if let Some(subfolder) = &subfolder {
        let kind = read(&top, &["cat-file", "-t", &format!("HEAD:{subfolder}")]).await?;
        if line(&kind) != "tree" {
            return Err(ContinuationRefusal::folder_not_committed());
        }
    }

    let origin = read(&top, &["remote", "get-url", "origin"]).await?;
    let origin_url = line(&origin);
    if !origin.success || origin_url.is_empty() {
        return Err(ContinuationRefusal::no_origin());
    }
    // Exits 1 without a word when HEAD is detached.
    let branch = line(&read(&top, &["symbolic-ref", "--quiet", "HEAD"]).await?)
        .strip_prefix("refs/heads/")
        .map(str::to_owned);
    let unpushed = unpushed(&top, &commit, branch.as_deref(), around.source_name).await?;
    if unpushed > 0 {
        return Err(ContinuationRefusal::not_pushed(
            branch.as_deref(),
            unpushed,
            around.push,
        ));
    }
    Ok(Checkout {
        root: spelled_like(cwd, &top, subfolder.as_deref()),
        subfolder,
        branch,
        commit,
        origin: origin_url,
        submodules: read(&top, &["cat-file", "-e", "HEAD:.gitmodules"])
            .await?
            .success,
        hidden_edits: hidden_edits(&top).await?,
    })
}

/// `cwd` is still as [`check`] found it: the same commit, and clean. That
/// commit is on origin then, too.
pub async fn unchanged(cwd: &Path, found: &Checkout, around: &Around<'_>) -> Checked<()> {
    if head(cwd).await?.as_deref() != Some(found.commit.as_str()) {
        return Err(ContinuationRefusal::checkout_changed());
    }
    if let Some(operation) = in_progress(cwd).await? {
        return Err(ContinuationRefusal::git_in_progress(operation));
    }
    clean(Path::new(&found.root), around).await
}

/// `top` in `cwd`'s own words: git answers with links resolved, and the
/// conversation's paths don't have them resolved.
fn spelled_like(cwd: &Path, top: &Path, subfolder: Option<&str>) -> String {
    let depth = subfolder.map_or(0, |sub| sub.split('/').count());
    let spelled = cwd.ancestors().nth(depth).filter(|folder| {
        matches!(
            (std::fs::canonicalize(folder), std::fs::canonicalize(top)),
            (Ok(a), Ok(b)) if a == b
        )
    });
    spelled.unwrap_or(top).to_string_lossy().into_owned()
}

/// What git is in the middle of. A bisect or a merge that has no conflicts
/// left can have a clean status, so these are asked for by their files.
async fn in_progress(cwd: &Path) -> Checked<Option<&'static str>> {
    let dir = PathBuf::from(answer(cwd, &["rev-parse", "--absolute-git-dir"]).await?);
    let has = |name: &str| dir.join(name).exists();
    Ok(if has("rebase-merge") {
        Some("rebase")
    } else if has("rebase-apply") {
        Some(if has("rebase-apply/applying") {
            "git am"
        } else {
            "rebase"
        })
    } else if has("MERGE_HEAD") {
        Some("merge")
    } else if has("CHERRY_PICK_HEAD") {
        Some("cherry-pick")
    } else if has("REVERT_HEAD") {
        Some("revert")
    } else if has("BISECT_LOG") {
        Some("bisect")
    } else if has("sequencer/todo") {
        // Between two commits of a longer one.
        let todo = std::fs::read_to_string(dir.join("sequencer/todo")).unwrap_or_default();
        Some(if todo.trim_start().starts_with("revert") {
            "revert"
        } else {
            "cherry-pick"
        })
    } else {
        None
    })
}

/// No uncommitted change, new files included.
async fn clean(top: &Path, around: &Around<'_>) -> Checked<()> {
    let status = answer(
        top,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            // A repository can ask not to hear about work in a submodule.
            "--ignore-submodules=none",
        ],
    )
    .await?;
    let files = changed_files(&status);
    if files == 0 {
        return Ok(());
    }
    Err(match &around.at_work {
        Some(title) => ContinuationRefusal::uncommitted_while_shared(title),
        None => ContinuationRefusal::uncommitted(files, around.push),
    })
}

/// How many files a `status --porcelain -z` names. A rename or a copy is
/// followed by the name it had.
fn changed_files(status: &str) -> usize {
    let mut names = status.split('\0').filter(|field| !field.is_empty());
    let mut files = 0;
    while let Some(field) = names.next() {
        files += 1;
        if field.chars().take(2).any(|c| matches!(c, 'R' | 'C')) {
            names.next();
        }
    }
    files
}

/// Files on disk that `ls-files -v` marks: a small letter is
/// assume-unchanged, `S` is skip-worktree. A sparse checkout marks files
/// that aren't there.
async fn hidden_edits(top: &Path) -> Checked<u32> {
    let listed = answer(top, &["ls-files", "-v", "-z"]).await?;
    let hidden = listed
        .split('\0')
        .filter_map(|field| field.split_once(' '))
        .filter(|(tag, _)| tag.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase()))
        // A name that isn't UTF-8 can't be looked for: count it.
        .filter(|(_, name)| {
            name.contains('\u{fffd}') || std::fs::symlink_metadata(top.join(name)).is_ok()
        })
        .count();
    Ok(u32::try_from(hidden).unwrap_or(u32::MAX))
}

/// The branches origin has now.
#[derive(Debug, Default, PartialEq, Eq)]
struct Branches {
    /// Name and tip.
    tips: Vec<(String, String)>,
    default: Option<String>,
}

fn parse_branches(listed: &str) -> Branches {
    let mut branches = Branches::default();
    for line in listed.lines() {
        let Some((left, name)) = line.split_once('\t') else {
            continue;
        };
        if let Some(target) = left.strip_prefix("ref: ") {
            if name == "HEAD" {
                branches.default = target.strip_prefix("refs/heads/").map(str::to_owned);
            }
        } else if let Some(branch) = name.strip_prefix("refs/heads/") {
            branches.tips.push((branch.to_owned(), left.to_owned()));
        }
    }
    branches
}

/// How many commits up to `commit` no branch of origin holds, as origin is
/// now. Tracking refs aren't proof: they outlive the branch they follow.
async fn unpushed(
    top: &Path,
    commit: &str,
    branch: Option<&str>,
    source_name: &str,
) -> Checked<u64> {
    let unreachable = |raw: &str| {
        // Git quotes the address, with a token that is its user name.
        tracing::info!(reason = %reason(raw), "continue: origin didn’t answer");
        ContinuationRefusal::origin_unreachable(source_name)
    };
    let listed = run(
        "git",
        top,
        &["ls-remote", "--symref", "origin", "HEAD", "refs/heads/*"],
        None,
        ORIGIN_TIMEOUT,
    )
    .await
    .map_err(|error| unreachable(&error.to_string()))?;
    if !listed.success {
        return Err(unreachable(&listed.stderr));
    }
    let branches = parse_branches(&listed.stdout);
    let left = not_in(top, commit, &branches).await?;
    if left == 0 {
        return Ok(0);
    }
    let missing = missing_tips(top, branch, &branches).await?;
    if missing.is_empty() {
        return Ok(left);
    }
    // Objects only: no tag, no tracking ref, nothing pruned, and the person's
    // own `FETCH_HEAD` stays.
    let mut args = vec![
        "-c",
        "remote.origin.followRemoteHEAD=never",
        "fetch",
        "--quiet",
        "--no-tags",
        "--refmap=",
        "--no-prune",
        "--no-recurse-submodules",
        "--no-auto-gc",
        NO_FETCH_HEAD,
        "origin",
    ];
    let refs: Vec<String> = missing
        .iter()
        .map(|branch| format!("refs/heads/{branch}"))
        .collect();
    args.extend(refs.iter().map(String::as_str));
    let fetch = async |args: &[&str]| {
        run("git", top, args, None, FETCH_TIMEOUT)
            .await
            .map_err(|error| unreachable(&error.to_string()))
    };
    let mut fetched = fetch(&args).await?;
    if !fetched.success
        && fetched
            .stderr
            .contains(NO_FETCH_HEAD.trim_start_matches('-'))
    {
        // Before git 2.29.
        args.retain(|arg| *arg != NO_FETCH_HEAD);
        fetched = fetch(&args).await?;
    }
    if !fetched.success {
        return Err(unreachable(&fetched.stderr));
    }
    not_in(top, commit, &branches).await
}

/// How many commits up to `commit` aren't below a tip that is here. Tips
/// that aren't here are left out, so this can be too many, never too few.
async fn not_in(top: &Path, commit: &str, branches: &Branches) -> Checked<u64> {
    let mut stdin = format!("{commit}\n");
    for (_, tip) in &branches.tips {
        stdin.push_str(&format!("^{tip}\n"));
    }
    let unreadable = |raw: &str| ContinuationRefusal::checkout_unreadable(raw);
    let counted = run(
        "git",
        top,
        &[
            // A replaced commit isn't what the other computer gets.
            "--no-replace-objects",
            "rev-list",
            "--count",
            "--ignore-missing",
            "--stdin",
        ],
        Some(stdin.as_bytes()),
        GIT_TIMEOUT,
    )
    .await
    .map_err(|error| unreadable(&error.to_string()))?;
    if !counted.success {
        return Err(unreadable(&counted.stderr));
    }
    counted
        .stdout
        .trim()
        .parse()
        .map_err(|_| unreadable("git rev-list gave no count"))
}

/// Of the branches most likely to hold the commit (the one of the same name,
/// its upstream, the default one), those whose tip isn't here.
async fn missing_tips(
    top: &Path,
    branch: Option<&str>,
    branches: &Branches,
) -> Checked<Vec<String>> {
    let mut likely: Vec<String> = branch.map(str::to_owned).into_iter().collect();
    if let Some(branch) = branch {
        let remote = read(
            top,
            &["config", "--get", &format!("branch.{branch}.remote")],
        )
        .await?;
        if line(&remote) == "origin" {
            let merge = read(top, &["config", "--get", &format!("branch.{branch}.merge")]).await?;
            likely.extend(line(&merge).strip_prefix("refs/heads/").map(str::to_owned));
        }
    }
    likely.extend(branches.default.clone());
    let mut missing: Vec<String> = Vec::new();
    for (name, tip) in &branches.tips {
        if likely.contains(name)
            && !read(top, &["cat-file", "-e", &format!("{tip}^{{commit}}")])
                .await?
                .success
        {
            missing.push(name.clone());
        }
    }
    Ok(missing)
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;
