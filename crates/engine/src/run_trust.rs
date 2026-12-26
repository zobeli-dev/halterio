//! What another device may start on this host with a Run (security audit
//! 2026-12-05, RC-1).
//!
//! `drive` lets a device start and steer agents, and those agents run
//! commands on this computer at the level the device picks ("Full access"
//! included): `drive` is close to a shell, and the person grants it as such
//! (SECURITY.md). Without these rules a Run also chose the agent's folder
//! and named an MCP server the agent started. Now:
//!
//! - **MCP server:** never from the sender. `RunRequest::mcp` is not read
//!   from the wire, and the host stamps its own on every run
//!   (`sessions.rs`).
//! - **Folder:** a Run from another device works where a session that device
//!   created could ([`check_chat_cwd`], the same rule as `createChat`, A-02):
//!   a project's folder, a folder inside a project's session, or the
//!   session's own new folder. A worktree is made only from a project this
//!   computer owns, and only that project's setup Action runs.
//!
//! Who counts as another device: a caller over Direct Link or the account
//! relay when the Run arrives (`QueueCommand`), and, on the host's drain, a
//! row sealed by another device or not sealed at all ("Allow older Halterio
//! apps"). Rows this host sealed itself were checked when it wrote them.

use halterio_proto::RunRequest;

use crate::Repos;
use crate::workspace_host::WorkspaceHost;

/// Why a remote caller's folder was refused.
pub(crate) const CWD_REFUSAL: &str = "A session started from another device works in a \
     project’s folder or its own new folder, not this one";

/// Why a worktree from another device was refused.
pub(crate) const WORKTREE_REFUSAL: &str =
    "A session started from another device can only make a worktree of a project on this computer";

/// A-02 and RC-1: a folder another device names for a chat. Without a
/// project it is the scratch-folder scheme (`~` or a scratch folder, which
/// the host turns into the chat's own folder) or a project folder the
/// registry already has; with one, any folder the file fence would let it
/// browse. Never `/`, the home folder or the engine's data folder.
pub(crate) fn check_chat_cwd(
    workspace: &WorkspaceHost,
    repos: &Repos,
    space_id: Option<&str>,
    cwd: &str,
) -> Result<(), &'static str> {
    if space_id.is_none() && halterio_proto::projectless::is_projectless_cwd(Some(cwd)) {
        return Ok(());
    }
    if space_id.is_none() && !registered(workspace, cwd) {
        return Err(CWD_REFUSAL);
    }
    check_fenced(repos, cwd)
}

/// A folder another device points a chat at, inside a project: one the file
/// fence lets it browse.
pub(crate) fn check_fenced(repos: &Repos, cwd: &str) -> Result<(), &'static str> {
    let folder =
        crate::repos::chat_cwd_path(cwd, &repos.scratch_root()).map_err(|_| CWD_REFUSAL)?;
    let fence = crate::workspace_files::remote_fence_for(repos);
    if !folder.is_absolute() || fence.check_root(&folder).is_err() {
        return Err(CWD_REFUSAL);
    }
    Ok(())
}

/// RC-1: the folders a Run from another device would use on this host. A
/// worktree's repo must be a project this computer owns (and the project
/// the spec names, whose setup Action it starts); otherwise the run's
/// folder follows [`check_chat_cwd`] with the chat's own project.
pub(crate) fn check_run_folders(
    workspace: &WorkspaceHost,
    repos: &Repos,
    chat_id: &str,
    request: &RunRequest,
) -> Result<(), &'static str> {
    if let Some(spec) = &request.worktree {
        let wanted = trimmed(&spec.repo_path);
        let spaces = workspace.read_spaces().map_err(|_| WORKTREE_REFUSAL)?;
        let space = spaces
            .iter()
            .find(|space| {
                space.device_id == workspace.device_id() && trimmed(&space.path) == wanted
            })
            .ok_or(WORKTREE_REFUSAL)?;
        if spec.space_id.as_deref().is_some_and(|id| id != space.id) {
            return Err(WORKTREE_REFUSAL);
        }
        return check_fenced(repos, &spec.repo_path).map_err(|_| WORKTREE_REFUSAL);
    }
    let chat = workspace.chat(chat_id).ok().flatten();
    let space_id = chat.as_ref().and_then(|chat| chat.space_id.clone());
    check_chat_cwd(workspace, repos, space_id.as_deref(), &request.cwd)
}

fn registered(workspace: &WorkspaceHost, cwd: &str) -> bool {
    let wanted = trimmed(cwd);
    workspace
        .read_spaces()
        .is_ok_and(|spaces| spaces.iter().any(|space| trimmed(&space.path) == wanted))
}

fn trimmed(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
}

