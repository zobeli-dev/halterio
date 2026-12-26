//! `WriteHiveFile`: a bug's `RULES.md` or `CREW.md` edited by hand in its
//! Overview, answered by the bug's host (`crate::hive_edit`).
//!
//! It reaches the host as `HiveFiles` does (`forwardable`), needs `drive`
//! over Direct Link (the rules steer agents, like `setHiveBug`), and is not
//! refused over the account relay: the rules aren't a secret, and the relay
//! already carries what the person sends the bug itself. The params name a
//! session and one of two files; the home is always this host's own for that
//! session.

use super::*;
use halterio_proto::hive::{EDIT_NOT_A_BUG, EDIT_NOT_EDITABLE, editable};

impl EngineRpc {
    pub(super) fn write_hive_file(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Params {
            chat_id: String,
            file: String,
            content: String,
            base: String,
        }
        let p: Params = parse_params(params)?;
        // Before the home is looked up, which makes it when it is missing.
        if !editable(&p.file) {
            return Err(RpcError::Failed(EDIT_NOT_EDITABLE.into()));
        }
        // Only the bug's host has its home: another computer that got the
        // call without a target would make one of its own nobody reads.
        let hosted_here = self
            .workspace
            .chat(&p.chat_id)
            .ok()
            .flatten()
            .is_some_and(|chat| chat.device_id == self.workspace.device_id());
        if !hosted_here {
            return Err(RpcError::Failed(EDIT_NOT_A_BUG.into()));
        }
        let Some(home) = self.sessions.hive_home(&p.chat_id) else {
            return Err(RpcError::Failed(EDIT_NOT_A_BUG.into()));
        };
        let entry = crate::hive_edit::write(&home, &p.file, &p.content, &p.base)
            .map_err(RpcError::Failed)?;
        RpcReply::value(&entry)
    }
}
