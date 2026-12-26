//! Connectors RPCs (IM9, `crate::connectors`). The list, save and remove
//! are device-addressable (a paired device holding Admin reaches them over
//! Direct Link); `SaveConnector` never crosses the account relay
//! (`crate::secret_requests::refused_over_relay`).
//!
//! `GetSessionConnectors` answers a session's own Halterio MCP server, over
//! local IPC only: it carries tokens, so it is never forwarded, the remote
//! policy keeps it off Direct Link, the relay refuses it, and a caller from
//! another device is refused here too.

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionParams {
    chat_id: String,
}

impl EngineRpc {
    pub(super) async fn connectors_call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let Some(connectors) = self.connectors.clone() else {
            return Err(RpcError::Failed(
                "Connectors aren’t available on this computer".into(),
            ));
        };
        if method != methods::GET_SESSION_CONNECTORS {
            return crate::connectors::dispatch(&connectors, method, params).await;
        }
        if matches!(halterio_rpc::caller(), halterio_rpc::Caller::Peer) {
            return Err(RpcError::Failed(
                crate::secret_requests::RELAY_REFUSAL.into(),
            ));
        }
        let p: SessionParams = parse_params(params)?;
        let chat = self
            .workspace
            .chat(&p.chat_id)
            .map_err(|err| RpcError::Failed(err.to_string()))?
            .ok_or_else(|| RpcError::Failed("No such session".into()))?;
        if chat.device_id != self.doc_host.device_id() {
            return Err(RpcError::Failed(
                "That session runs on another computer".into(),
            ));
        }
        // A Read only or Can edit run gets no connectors: their tools run
        // outside its sandbox (security audit 2026-12-05, AG-1). An
        // automation's own allowed tools come with its run instead.
        if self.sessions.enforcement().level_of(&p.chat_id).is_some() {
            return RpcReply::value(&serde_json::json!({ "servers": [] }));
        }
        let servers = connectors.servers_for(chat.space_id.as_deref());
        RpcReply::value(&serde_json::json!({ "servers": servers }))
    }
}
