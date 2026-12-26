//! `Mutate setHiveThread`: one of a bug's other conversations (H13,
//! `crate::hive_threads`, `halterio_doc::RegistryDoc::set_hive_thread`).
//!
//! The row is this account's, like the bug's: it is written here and, for
//! a bug on a paired host with a registry of its own, sent there first
//! (`hive_follow_up::told_first`), since the host decides whether a run
//! leads. Its sentences of refusal go to the person as they are.

use super::*;

impl EngineRpc {
    pub(super) fn set_hive_thread_op(
        &self,
        chat_id: String,
        bug_chat_id: String,
    ) -> Result<(), RpcError> {
        self.workspace
            .set_hive_thread(&chat_id, &bug_chat_id)
            .map(drop)
            .map_err(|error| RpcError::Failed(error.to_string()))
    }
}
