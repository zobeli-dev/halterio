//! What other devices may change here through `Mutate` (security review
//! 2026-11-26): a remote caller ([`halterio_rpc::Caller::is_remote`]) names
//! a chat folder only inside a project, and never manages this computer's
//! Direct Link-paired hosts.

use super::*;

/// A-07: Settings → Remote access manages the paired hosts, on this computer.
pub(super) const PAIRED_HOST_REFUSAL: &str =
    "Paired computers are managed in Settings → Remote access on this computer";

impl EngineRpc {
    /// A-02: a remote caller's `createChat` folder. Without a project it is
    /// the scratch-folder scheme (`~` or a scratch folder, which the host
    /// turns into the chat's own folder) or a project folder the registry
    /// already has; with one, any folder the file fence would let it browse.
    /// Never `/`, the home folder or the engine's data folder.
    pub(super) fn check_remote_chat_cwd(
        &self,
        space_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<(), RpcError> {
        if !halterio_rpc::caller().is_remote() {
            return Ok(());
        }
        let Some(cwd) = cwd else {
            return Ok(());
        };
        crate::run_trust::check_chat_cwd(&self.workspace, &self.repos, space_id, cwd)
            .map_err(|refusal| RpcError::Failed(refusal.into()))
    }

    /// A-02: a folder a remote caller points a chat at (`setChatCwd`, or
    /// `createChat` in a project): one the file fence lets it browse.
    pub(super) fn check_remote_cwd(&self, cwd: &str) -> Result<(), RpcError> {
        if !halterio_rpc::caller().is_remote() {
            return Ok(());
        }
        crate::run_trust::check_fenced(&self.repos, cwd)
            .map_err(|refusal| RpcError::Failed(refusal.into()))
    }
}
