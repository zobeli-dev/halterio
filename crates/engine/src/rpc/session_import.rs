//! CLI session import RPCs (plan Q10, `crate::session_import`). Device
//! addressable (`forwardable`): the sessions live on the computer that ran
//! the CLI, and its engine hosts the imported chat.

use super::*;
use halterio_proto::session_import::{ImportCliSessionRequest, ListCliSessionsRequest};

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_CLI_SESSIONS | methods::IMPORT_CLI_SESSION
    )
}

impl EngineRpc {
    pub(super) async fn session_import(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let stores = crate::session_import::stores();
        match method {
            methods::LIST_CLI_SESSIONS => {
                let p: ListCliSessionsRequest = if params.is_null() {
                    ListCliSessionsRequest::default()
                } else {
                    parse_params(params)?
                };
                let owned = self.owned_sessions();
                let listed = tokio::task::spawn_blocking(move || {
                    crate::session_import::list(&stores, p.cwd.as_deref(), &owned)
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&listed)
            }
            methods::IMPORT_CLI_SESSION => {
                let p: ImportCliSessionRequest = parse_params(params)?;
                // The session is already a chat here: open that one.
                if let Some(chat_id) = self.owned_sessions().get(&p.session_id)
                    && let Ok(Some(chat)) = self.workspace.chat(chat_id)
                {
                    return RpcReply::value(&chat);
                }
                let device_id = self.doc_host.device_id().to_owned();
                let (harness, session_id) = (p.harness, p.session_id.clone());
                let loaded = tokio::task::spawn_blocking(move || {
                    crate::session_import::load(&stores, harness, &session_id, &device_id)
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .map_err(RpcError::Failed)?;
                let chat = crate::session_import::import(
                    crate::session_import::ImportTarget {
                        workspace: &self.workspace,
                        doc_host: &self.doc_host,
                    },
                    &p.chat_id,
                    p.space_id.as_deref(),
                    loaded,
                )
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chat)
            }
            _ => Err(RpcError::Failed(format!("unknown method {method}"))),
        }
    }

    /// Native session id → the chat holding it, for every chat with one.
    fn owned_sessions(&self) -> std::collections::HashMap<String, String> {
        self.workspace
            .read_chats()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|chat| {
                let session = chat.harness_session_id.filter(|s| !s.is_empty())?;
                Some((session, chat.id))
            })
            .collect()
    }
}
