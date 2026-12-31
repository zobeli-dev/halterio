//! Copy a project to another computer (Phase 10 T14,
//! `halterio_proto::project_copy`). The pieces each computer runs:
//!
//! - on the project's computer, [`plan`]: its origin, branch, whether a
//!   clone would leave commits behind, and the ignored files its
//!   `.worktreeinclude` names, with sizes (never contents);
//! - on the target computer, [`clone`]: a clone into a NEW folder, on the
//!   project's branch;
//! - per ignored file, [`read_file`] there and [`write_file`] here.
//!
//! `rpc/project_copy.rs` runs the copy from the person's own app and keeps
//! the files' contents off the account relay.
//!
//! The file rules follow `worktree_env::include`: Git picks the candidates,
//! a symlink is never followed, nothing is overwritten, every folder on the
//! way must be a real folder inside the checkout, and `.git` is never
//! written into (a hook there would run code).

use std::io::Read;
use std::path::{Component, Path};

use halterio_proto::Repo;
use halterio_proto::project_copy::{
    MAX_COPY_FILE_BYTES, MAX_COPY_FILES, MAX_COPY_TOTAL_BYTES, ProjectCopyFile, ProjectCopyPlan,
};
use halterio_proto::worktree_env::{IncludeSkipReason, WORKTREE_INCLUDE_FILE};

use crate::EngineError;
use crate::repos::Repos;

/// `.worktreeinclude` itself is small; a bigger one isn't read.
const MAX_INCLUDE_LIST_BYTES: u64 = 64 * 1024;

/// What copying the checkout at `root` would take.
pub async fn plan(repos: &Repos, root: &Path) -> ProjectCopyPlan {
    let git = |args: &'static [&'static str]| repos.git(args, Some(root));
    let origin_url = git(&["remote", "get-url", "origin"])
        .await
        .ok()
        .filter(|url| !url.is_empty())
        // The plan may cross the account relay: no token embedded in it.
        .map(|url| without_credentials(&url));
    let branch = git(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .ok()
        .filter(|branch| !branch.is_empty());
    let branch_on_origin = match &branch {
        Some(branch) => repos
            .git(
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/remotes/origin/{branch}"),
                ],
                Some(root),
            )
            .await
            .is_ok(),
        None => false,
    };
    // As of the last fetch: with the branch on origin, the commits
    // `origin/<branch>` lacks (that is what the target checks out); else
    // (a detached HEAD, a local branch) the commits no `origin/*` ref holds.
    let unpushed = match (&origin_url, &branch) {
        (None, _) => 0,
        (Some(_), Some(branch)) if branch_on_origin => repos
            .git(
                &[
                    "rev-list",
                    "--count",
                    &format!("refs/remotes/origin/{branch}..HEAD"),
                ],
                Some(root),
            )
            .await
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(0),
        (Some(_), _) => git(&["rev-list", "--count", "HEAD", "--not", "--remotes=origin"])
            .await
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(0),
    };
    let uncommitted = git(&["status", "--porcelain", "--untracked-files=no"])
        .await
        .is_ok_and(|status| !status.is_empty());
    let has_include = crate::worktree_env::include::exists(root);
    let files = if has_include {
        list_files(root).await
    } else {
        Vec::new()
    };
    ProjectCopyPlan {
        origin_url,
        branch,
        branch_on_origin,
        unpushed,
        uncommitted,
        has_include,
        files,
    }
}

/// The untracked files `.worktreeinclude` names, each with why it won't be
/// copied, if it won't.
async fn list_files(root: &Path) -> Vec<ProjectCopyFile> {
    let list = root.join(WORKTREE_INCLUDE_FILE);
    if !std::fs::symlink_metadata(&list)
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_INCLUDE_LIST_BYTES)
    {
        return Vec::new();
    }
    let candidates = match crate::worktree_env::include::list_candidates(root, &list).await {
        Ok(candidates) => candidates,
        Err(error) => {
            tracing::warn!(root = %root.display(), %error, "project copy: listing ignored files failed");
            return Vec::new();
        }
    };
    let root = root.to_path_buf();
    // Stat calls on the blocking pool; a `.worktreeinclude` naming a huge
    // ignored folder (node_modules) lists at most MAX_LISTED_FILES.
    tokio::task::spawn_blocking(move || inspect_all(&root, candidates))
        .await
        .unwrap_or_default()
}

/// The most entries a plan lists; past it nothing would be copied anyway.
const MAX_LISTED_FILES: usize = MAX_COPY_FILES * 3;

fn inspect_all(root: &Path, candidates: Vec<String>) -> Vec<ProjectCopyFile> {
    let root_canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut total = 0u64;
    let mut count = 0usize;
    candidates
        .into_iter()
        .take(MAX_LISTED_FILES)
        .map(|path| {
            let (bytes, mut skip) = match inspect(&root_canonical, &path) {
                Ok(bytes) => (bytes, None),
                Err((bytes, reason)) => (bytes, Some(reason)),
            };
            if skip.is_none() {
                if count >= MAX_COPY_FILES || total + bytes > MAX_COPY_TOTAL_BYTES {
                    skip = Some(IncludeSkipReason::OverLimit);
                } else {
                    count += 1;
                    total += bytes;
                }
            }
            ProjectCopyFile { path, bytes, skip }
        })
        .collect()
}

/// `rel` under `root` as a file that may be copied: its size, or its size
/// (0 when unknown) and why not.
fn inspect(root: &Path, rel: &str) -> Result<u64, (u64, IncludeSkipReason)> {
    let rel_path = plain_relative(rel).map_err(|reason| (0, reason))?;
    let src = root.join(rel_path);
    let meta = std::fs::symlink_metadata(&src).map_err(|_| (0, IncludeSkipReason::Failed))?;
    if meta.file_type().is_symlink() {
        return Err((0, IncludeSkipReason::Symlink));
    }
    if !meta.is_file() {
        return Err((0, IncludeSkipReason::NotAFile));
    }
    match src.parent().map(std::fs::canonicalize) {
        Some(Ok(parent)) if parent.starts_with(root) => {}
        _ => return Err((meta.len(), IncludeSkipReason::Symlink)),
    }
    if meta.len() > MAX_COPY_FILE_BYTES {
        return Err((meta.len(), IncludeSkipReason::TooLarge));
    }
    Ok(meta.len())
}

/// `rel` as a path of plain names that stays inside the checkout and out
/// of `.git`.
pub(crate) fn plain_relative(rel: &str) -> Result<&Path, IncludeSkipReason> {
    let path = Path::new(rel);
    let plain = !rel.is_empty()
        && path.components().all(|component| match component {
            Component::Normal(name) => !name.eq_ignore_ascii_case(".git"),
            _ => false,
        });
    if plain {
        Ok(path)
    } else {
        Err(IncludeSkipReason::Outside)
    }
}

/// The contents of `rel`, one of the files [`plan`] offers at `root`. The
/// listing is made again, so only a file the plan would copy is read.
pub async fn read_file(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let offered = list_files(root)
        .await
        .into_iter()
        .any(|file| file.path == rel && file.skip.is_none());
    if !offered {
        return Err(format!("{rel} isn’t one of the files this project copies"));
    }
    let src = root.join(plain_relative(rel).map_err(|_| "not a plain path".to_string())?);
    tokio::task::spawn_blocking(move || {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        let file = options.open(&src).map_err(|err| err.to_string())?;
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err("not a regular file".to_string());
        }
        let mut bytes = Vec::new();
        file.take(MAX_COPY_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| err.to_string())?;
        if bytes.len() as u64 > MAX_COPY_FILE_BYTES {
            return Err("it grew past 1 MB".to_string());
        }
        Ok(bytes)
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Clone `url` into a new `<parent>/<name>` and check out `branch`. A folder
/// already there is refused, so a copy never switches the branch of a
/// checkout someone works in.
pub async fn clone(
    repos: &Repos,
    url: &str,
    parent: &str,
    branch: Option<&str>,
) -> Result<Repo, EngineError> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') {
        return Err(EngineError::Other("That isn’t a repository URL".into()));
    }
    if let Some(branch) = branch
        && (branch.is_empty() || branch.starts_with('-') || branch.contains(char::is_whitespace))
    {
        return Err(EngineError::Other(format!("“{branch}” isn’t a branch name")));
    }
    // One `git clone --branch`: a branch origin no longer has fails the
    // clone and leaves no folder, so a retry isn't refused as "already
    // exists" (review of T14).
    let mut repo = repos.clone_new_on_branch(url, parent, branch).await?;
    if let Some(branch) = branch {
        repo.default_branch = Some(branch.to_owned());
    }
    Ok(repo)
}

/// `url` without credentials: an `https://user:token@host/…` origin is sent
/// as `https://host/…`, and any other `scheme://user:secret@` keeps only the
/// user (`ssh://git@host`). The plan crosses the account relay, and the
/// target clones with its own credentials. scp-style `git@host:path` has no
/// secret and is kept.
pub fn without_credentials(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_owned();
    };
    let rest_start = scheme_end + 3;
    let rest = &url[rest_start..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let Some(at) = authority.rfind('@') else {
        return url.to_owned();
    };
    let scheme = url[..scheme_end].to_ascii_lowercase();
    let userinfo = &authority[..at];
    let kept_user = if scheme == "http" || scheme == "https" {
        ""
    } else {
        userinfo.split(':').next().unwrap_or("")
    };
    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..rest_start]);
    if !kept_user.is_empty() {
        out.push_str(kept_user);
        out.push('@');
    }
    out.push_str(&rest[at + 1..]);
    out
}

/// Write `bytes` as `rel` into the fresh clone at `root`: a repository this
/// engine knows (`CloneProjectCopy` registered it), a new file only, every
/// folder on the way a real one, never into `.git`.
pub async fn write_file(repos: &Repos, root: &Path, rel: &str, bytes: Vec<u8>) -> Result<(), String> {
    if bytes.len() as u64 > MAX_COPY_FILE_BYTES {
        return Err("it’s over 1 MB".into());
    }
    let rel_path = plain_relative(rel)
        .map_err(|_| format!("{rel} isn’t a plain path inside the project"))?
        .to_path_buf();
    let known = repos
        .list()
        .await
        .iter()
        .any(|repo| same_path(Path::new(&repo.path), root));
    if !known || !root.join(".git").is_dir() {
        return Err("That folder isn’t a checkout Halterio cloned".into());
    }
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if let Some(parent) = rel_path.parent() {
            crate::worktree_env::include::make_dirs_inside(&root, parent)
                .map_err(|reason| format!("{reason:?}"))?;
        }
        let dst = root.join(&rel_path);
        let mut options = std::fs::OpenOptions::new();
        // `create_new` never replaces what's there, and refuses a symlink.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&dst).map_err(|err| match err.kind() {
            std::io::ErrorKind::AlreadyExists => "it’s already there".to_string(),
            _ => err.to_string(),
        })?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|err| {
            let _ = std::fs::remove_file(&dst);
            err.to_string()
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_paths_outside_dot_git_are_accepted() {
        assert!(plain_relative(".env").is_ok());
        assert!(plain_relative("config/.env.local").is_ok());
        for bad in [
            "",
            "../.env",
            "/etc/passwd",
            "a/../../b",
            ".git/hooks/post-checkout",
            "sub/.GIT/config",
            "./.env",
        ] {
            assert_eq!(plain_relative(bad), Err(IncludeSkipReason::Outside), "{bad}");
        }
    }

    #[test]
    fn an_origins_credentials_never_leave_with_the_plan() {
        for (url, sent) in [
            (
                "https://user:ghp_token@github.com/acme/app.git",
                "https://github.com/acme/app.git",
            ),
            ("HTTPS://ghp_token@github.com/acme/app", "HTTPS://github.com/acme/app"),
            ("http://a:b@host:8080/x?y=@z", "http://host:8080/x?y=@z"),
            ("ssh://git:secret@host/acme/app.git", "ssh://git@host/acme/app.git"),
            ("ssh://git@host/acme/app.git", "ssh://git@host/acme/app.git"),
            ("git@github.com:acme/app.git", "git@github.com:acme/app.git"),
            ("https://github.com/acme/app.git", "https://github.com/acme/app.git"),
            ("/srv/git/origin.git", "/srv/git/origin.git"),
        ] {
            assert_eq!(without_credentials(url), sent, "{url}");
        }
    }

    #[test]
    fn file_contents_and_the_copy_never_cross_the_account_relay() {
        use halterio_rpc::methods;
        for method in [
            methods::READ_PROJECT_COPY_FILE,
            methods::WRITE_PROJECT_COPY_FILE,
            methods::COPY_PROJECT,
        ] {
            assert!(crate::secret_requests::refused_over_relay(method), "{method}");
        }
        // Names and sizes, and the clone itself, may.
        assert!(!crate::secret_requests::refused_over_relay(methods::GET_PROJECT_COPY_PLAN));
        assert!(!crate::secret_requests::refused_over_relay(methods::CLONE_PROJECT_COPY));
    }
}
