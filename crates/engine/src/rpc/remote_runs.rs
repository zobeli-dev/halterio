//! `QueueCommand` from another device (security audit 2026-12-05, RC-1,
//! [`crate::run_trust`]): checked before this engine stores, seals or
//! forwards it.

use super::*;

/// Why a sealed command naming an MCP server was refused.
const MCP_REFUSAL: &str = "Couldn’t send this: it names an MCP server, and only the computer \
     running the agent picks those";

impl EngineRpc {
    /// RC-1: what a `QueueCommand` may carry.
    ///
    /// - Any caller: an MCP server named in a Run is dropped before the row
    ///   is stored, sealed or forwarded (an older host would still start
    ///   it). A row someone else sealed can't be changed, so it is refused.
    /// - Any other device, when this engine runs the session: the run's
    ///   folders ([`crate::run_trust::check_run_folders`]). A session on
    ///   another computer is checked there, when the row arrives.
    pub(super) fn screen_queue_command(
        &self,
        method: &str,
        params: &mut serde_json::Value,
    ) -> Result<(), RpcError> {
        if method != methods::QUEUE_COMMAND {
            return Ok(());
        }
        let sealed = params.get("seal").is_some_and(|seal| !seal.is_null());
        if let Some(request) = params
            .pointer_mut("/command/request")
            .and_then(serde_json::Value::as_object_mut)
            && request.contains_key("mcp")
        {
            if sealed {
                return Err(RpcError::Failed(MCP_REFUSAL.into()));
            }
            request.remove("mcp");
        }
        let caller = halterio_rpc::caller();
        if !caller.is_remote() {
            return Ok(());
        }
        let Some(command) = params.get("command") else {
            return Ok(());
        };
        let Ok(SessionCommandPayload::Run { request, .. }) =
            serde_json::from_value::<SessionCommandPayload>(command.clone())
        else {
            return Ok(());
        };
        let own = self.doc_host.device_id();
        let elsewhere = params
            .get("targetDeviceId")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|target| target != own);
        let chat_id = params
            .get("chatId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let hosted_elsewhere = self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .is_some_and(|chat| chat.device_id != own);
        if elsewhere || hosted_elsewhere {
            return Ok(());
        }
        crate::run_trust::check_run_folders(&self.workspace, &self.repos, chat_id, &request)
            .map_err(|refusal| RpcError::Failed(refusal.into()))
    }
}
