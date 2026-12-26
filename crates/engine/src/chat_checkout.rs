//! What a chat's checkout holds, and removing a side chat's worktree
//! (Phase 7, O6; `docs/design/agent-orchestration.md` §4).
//!
//! `GetChatCheckout` answers the MCP `get_chat`'s `checkout`: where the chat
//! works, on which branch, how far it is from the project checkout's HEAD,
//! and what is uncommitted. `RemoveChatWorktree` backs `archive_chat {
//! remove_worktree }`. Both run on the chat's host, which holds the checkout
//! (the MCP routes them there with `targetDeviceId`).
//!
//! Removal refuses, unless forced, when the worktree has uncommitted changes,
//! commits that are on no other branch (and weren't cherry-picked onto the
//! base), or another unarchived chat working in it. It never touches the
//! project checkout, and deletes the branch only when Halterio made it
//! (`halterio/…`), as [`Repos::delete_worktree`] does.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::DocHost;
use crate::repos::Repos;
use crate::workspace_host::{WorkspaceHost, linked_worktree_root};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetParams {
    pub chat_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveParams {
    pub chat_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The project's own checkout (shared with the person and other chats).
    Project,
    /// A linked git worktree of the project.
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Base {
    /// What the worktree is compared with: the project checkout's branch
    /// (its commit when detached).
    pub r#ref: String,
    /// The merge base of that and the worktree's HEAD.
    pub sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkout {
    pub kind: Kind,
    pub path: String,
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    /// Worktrees only: the project checkout's HEAD the branch is measured
    /// against.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
    /// Worktrees only: commits on the branch since `base`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    /// Worktrees only: commits that would be lost with the worktree: on no
    /// other branch or remote branch, and not cherry-picked onto `base`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unmerged: Option<u32>,
    /// Uncommitted changes, untracked files included.
    pub dirty: bool,
    /// Worktrees: the branch's changes since `base` plus uncommitted ones.
    /// The project checkout: its uncommitted changes.
    pub diff_stat: DiffStat,
}

/// The chat's checkout, or why there is none to describe.
pub async fn get(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    repos: &Repos,
    params: GetParams,
) -> Result<Checkout, String> {
    let (_, cwd) = local_chat(workspace, doc_host, repos, &params.chat_id)?;
    inspect(repos, &cwd).await
}

/// Remove the chat's worktree (and its `halterio/…` branch) after the
/// guards; `{path, branch, branchDeleted, checkout}` with the state it had.
pub async fn remove(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    repos: &Repos,
    params: RemoveParams,
) -> Result<serde_json::Value, String> {
    let (chat, cwd) = local_chat(workspace, doc_host, repos, &params.chat_id)?;
    let checkout = inspect(repos, &cwd).await?;
    let sharing = sharing_chats(workspace, &chat.id, &cwd)?;
    if let Some(refusal) = refusal(&checkout, &sharing, params.force) {
        return Err(refusal);
    }
    let removed = remove_checked(repos, &cwd, checkout).await?;
    tracing::info!(chat = %chat.id, path = %cwd.display(), force = params.force, "removed a chat's worktree");
    Ok(removed)
}

/// Settings → Storage (IM25): remove a worktree no session knows any more
/// (its session was removed for good), with [`remove`]'s guards and never
/// `force`: uncommitted changes or commits on no other branch keep it.
pub async fn remove_orphan(repos: &Repos, cwd: &Path) -> Result<serde_json::Value, String> {
    let checkout = inspect(repos, cwd).await?;
    if let Some(refusal) = refusal(&checkout, &[], false) {
        return Err(refusal);
    }
    let removed = remove_checked(repos, cwd, checkout).await?;
    tracing::info!(path = %cwd.display(), "removed a worktree whose session is gone");
    Ok(removed)
}

/// The removal itself, once the guards have passed.
async fn remove_checked(
    repos: &Repos,
    cwd: &Path,
    checkout: Checkout,
) -> Result<serde_json::Value, String> {
    let repo = linked_worktree_root(cwd)
        .ok_or_else(|| format!("{} is not a linked worktree", cwd.display()))?;
    // The project's teardown Action runs first (IM17); its failure is
    // reported, not a reason to keep the worktree.
    let teardown = repos
        .delete_worktree_reporting(Path::new(&repo), cwd)
        .await
        .map_err(|e| e.to_string())?;
    let branch_deleted = checkout
        .branch
        .as_deref()
        .is_some_and(|b| b.starts_with("halterio/"));
    Ok(serde_json::json!({
        "path": checkout.path,
        "branch": checkout.branch,
        "branchDeleted": branch_deleted,
        "checkout": checkout,
        "teardown": teardown,
    }))
}

/// Why removal must not go ahead, or `None`. The project checkout is never
/// removed, `force` or not.
pub fn refusal(checkout: &Checkout, sharing: &[String], force: bool) -> Option<String> {
    if checkout.kind == Kind::Project {
        return Some(
            "this chat works in the project checkout, not a worktree of its own; there is nothing to remove".into(),
        );
    }
    if force {
        return None;
    }
    let mut reasons = Vec::new();
    if checkout.dirty {
        let files = checkout.diff_stat.files;
        reasons.push(format!(
            "it has uncommitted changes ({files} file{})",
            if files == 1 { "" } else { "s" }
        ));
    }
    if let Some(n) = checkout.unmerged.filter(|n| *n > 0) {
        reasons.push(format!(
            "{n} commit{} on {} {} on no other branch",
            if n == 1 { "" } else { "s" },
            checkout.branch.as_deref().unwrap_or("its detached HEAD"),
            if n == 1 { "is" } else { "are" },
        ));
    }
    if !sharing.is_empty() {
        reasons.push(format!(
            "other chats still work in it: {}",
            sharing.join(", ")
        ));
    }
    (!reasons.is_empty()).then(|| {
        format!(
            "kept the worktree {}: {}. Merge or cherry-pick what you need first, or pass force: true to discard it",
            checkout.path,
            reasons.join("; ")
        )
    })
}

/// The chat and its cwd on this device, when this device hosts it and it has
/// one. A projectless chat's cwd names its scratch folder
/// (`~/.halterio/scratch/<name>`), which lives under this engine's data dir.
fn local_chat(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    repos: &Repos,
    chat_id: &str,
) -> Result<(halterio_proto::Chat, PathBuf), String> {
    let chat = workspace
        .chat(chat_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("chat {chat_id} not found"))?;
    if chat.device_id != doc_host.device_id() {
        return Err("a chat's checkout is read on the chat's own device".into());
    }
    let cwd = chat
        .cwd
        .clone()
        .filter(|c| !c.is_empty())
        .ok_or("this chat has no working directory yet")?;
    let cwd = crate::repos::chat_cwd_path(&cwd, &repos.scratch_root())?;
    Ok((chat, cwd))
}

/// Titles (or ids) of the other unarchived chats working in `cwd`.
fn sharing_chats(
    workspace: &WorkspaceHost,
    chat_id: &str,
    cwd: &Path,
) -> Result<Vec<String>, String> {
    Ok(workspace
        .read_chats()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|c| c.id != chat_id && !c.archived)
        .filter(|c| {
            c.cwd
                .as_deref()
                .is_some_and(|other| same_dir(Path::new(other), cwd))
        })
        .map(|c| c.title.unwrap_or(c.id))
        .collect())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || same_file::is_same_file(a, b).unwrap_or(false)
}

/// Git state of the checkout at `cwd`.
pub async fn inspect(repos: &Repos, cwd: &Path) -> Result<Checkout, String> {
    if !cwd.exists() {
        return Err(format!("{} no longer exists", cwd.display()));
    }
    let git = |args: &'static [&'static str]| repos.git(args, Some(cwd));
    let root = repos
        .git(&["rev-parse", "--show-toplevel"], Some(cwd))
        .await
        .map_err(|_| format!("{} is not a git checkout", cwd.display()))?;
    let branch = git(&["branch", "--show-current"])
        .await
        .map_err(|e| e.to_string())?;
    let branch = (!branch.is_empty()).then_some(branch);
    let dirty = !git(&["status", "--porcelain", "--untracked-files=normal"])
        .await
        .map_err(|e| e.to_string())?
        .is_empty();
    let root = PathBuf::from(root);
    let Some(project) = linked_worktree_root(&root) else {
        let diff = crate::diff_sync::capture_diff(repos, &root)
            .await
            .map_err(|e| e.to_string())?;
        return Ok(Checkout {
            kind: Kind::Project,
            path: root.display().to_string(),
            branch,
            base: None,
            ahead: None,
            unmerged: None,
            dirty,
            diff_stat: stat(&diff),
        });
    };
    let project = Path::new(&project);
    let base_ref = match repos
        .git(&["branch", "--show-current"], Some(project))
        .await
    {
        Ok(name) if !name.is_empty() => name,
        _ => repos
            .git(&["rev-parse", "HEAD"], Some(project))
            .await
            .map_err(|e| e.to_string())?,
    };
    let base_sha = crate::diff_sync::merge_base(&root, &base_ref)
        .await
        .map_err(|e| e.to_string())?;
    let ahead = repos
        .git(
            &["rev-list", "--count", &format!("{base_sha}..HEAD")],
            Some(&root),
        )
        .await
        .map_err(|e| e.to_string())?
        .parse()
        .unwrap_or(0);
    let unmerged = unmerged(repos, &root, branch.as_deref(), &base_ref).await?;
    let diff = crate::diff_sync::capture_diff_against(repos, &root, Some(&base_sha))
        .await
        .map_err(|e| e.to_string())?;
    Ok(Checkout {
        kind: Kind::Worktree,
        path: root.display().to_string(),
        branch,
        base: Some(Base {
            r#ref: base_ref,
            sha: base_sha,
        }),
        ahead: Some(ahead),
        unmerged: Some(unmerged),
        dirty,
        diff_stat: stat(&diff),
    })
}

/// Commits reachable from HEAD and from no other local or remote branch,
/// less those `git cherry` finds already applied to `base_ref`.
async fn unmerged(
    repos: &Repos,
    root: &Path,
    branch: Option<&str>,
    base_ref: &str,
) -> Result<u32, String> {
    let exclude = branch.map(|b| format!("--exclude={b}"));
    let mut args = vec!["rev-list", "HEAD", "--not"];
    if let Some(exclude) = &exclude {
        args.push(exclude);
    }
    args.extend(["--branches", "--remotes"]);
    let lonely: Vec<String> = repos
        .git(&args, Some(root))
        .await
        .map_err(|e| e.to_string())?
        .lines()
        .map(str::to_owned)
        .collect();
    if lonely.is_empty() {
        return Ok(0);
    }
    // `- <sha>`: an equivalent change is already on the base.
    let picked: Vec<String> = repos
        .git(&["cherry", base_ref, "HEAD"], Some(root))
        .await
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.strip_prefix("- ").map(str::to_owned))
        .collect();
    Ok(lonely.iter().filter(|sha| !picked.contains(sha)).count() as u32)
}

fn stat(diff: &crate::diff_sync::DiffSnapshot) -> DiffStat {
    DiffStat {
        files: diff.files.len() as u32,
        insertions: diff.additions,
        deletions: diff.deletions,
    }
}

#[cfg(test)]
#[path = "chat_checkout_tests.rs"]
mod tests;
