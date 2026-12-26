//! `Mutate adoptIntoCrew | releaseFromCrew`: a session that already exists
//! joins a bug's crew, or leaves it (docs/design/hive.md §7, H4;
//! `halterio_doc::RegistryDoc::adopt_into_crew`).
//!
//! The crew is the sessions whose `parentChatId` names the bug, so both ops
//! write that one field of the session's synced row. Nothing else changes
//! here: the session's host reads the row when its next turn starts, so the
//! agent's Halterio server gets `HALTERIO_PARENT_CHAT_ID` (and with it
//! `report_result`) from that turn on, and the lead's messages carry the
//! routing header as soon as the row says it leads. A turn that is running
//! now ends as it began: it was the person's, so it doesn't wake the lead.
//!
//! The rows are this account's, so the ops run on whichever of its devices
//! receives them; a session on a paired computer outside the account isn't in
//! its registry and is refused (`EngineRpc::mutate_on_peer`).

use super::*;
use halterio_doc::CrewError;

/// A refusal is the person's sentence, as it is; anything else is a failure.
fn crew_error(error: CrewError) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// What a `Mutate` op on a paired computer's session gets instead of being
/// sent on.
pub(super) const PAIRED_REFUSAL: &str = "A session on a paired computer can’t join a crew: only sessions on the computers signed in to your account can.";

impl EngineRpc {
    pub(super) fn adopt_into_crew_op(
        &self,
        chat_id: String,
        bug_chat_id: String,
    ) -> Result<(), RpcError> {
        let max_depth = crate::delegation::settings(self.ui_settings.as_deref())
            .clamped()
            .max_depth as usize;
        self.workspace
            .adopt_into_crew(&chat_id, &bug_chat_id, max_depth)
            .map(drop)
            .map_err(crew_error)
    }

    pub(super) fn release_from_crew_op(
        &self,
        chat_id: String,
        bug_chat_id: Option<String>,
    ) -> Result<(), RpcError> {
        self.workspace
            .release_from_crew(&chat_id, bug_chat_id.as_deref())
            .map(drop)
            .map_err(crew_error)
    }
}
