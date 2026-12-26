//! A bug in the Hive never settles (docs/design/hive.md §2).
//!
//! A bug is a long-lived teammate: its memory is its home, and every message,
//! timer and crew report should find it where it was. So `setChatArchived`
//! with `archived: true` is refused for one, from any caller: the app's Settle,
//! an agent's `archive_chat`, a phone or the web. The engine's own sweeps skip
//! bugs (`crate::session_idle`, `crate::session_pull_requests`), and the idle
//! sweep reopens one that settled before this rule.

use halterio_rpc::RpcError;

use crate::workspace_host::WorkspaceHost;

/// `Err` when `chat_id` is a bug in the Hive here.
pub(super) fn refuse_settling_a_bug(
    workspace: &WorkspaceHost,
    chat_id: &str,
) -> Result<(), RpcError> {
    if halterio_proto::hive::bug(&workspace.hive_bugs(), chat_id).is_none() {
        return Ok(());
    }
    let title = workspace
        .chat(chat_id)
        .ok()
        .flatten()
        .and_then(|chat| chat.title);
    Err(RpcError::Failed(halterio_proto::hive::settle_refusal(
        title.as_deref(),
    )))
}
