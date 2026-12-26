//! Fork from any message and edit and resend RPCs (plan Q12,
//! `crate::chat_fork`). Device addressable (`forwardable`): the chat's host
//! cuts its transcript and forks its harness session.

use super::*;
use halterio_proto::chat_fork::{EditChatMessageRequest, ForkChatAtRequest};

pub(super) fn handles(method: &str) -> bool {
    matches!(method, methods::FORK_CHAT_AT | methods::EDIT_CHAT_MESSAGE)
}

impl EngineRpc {
    fn chat_forks(&self) -> crate::chat_fork::ChatForks<'_> {
        crate::chat_fork::ChatForks {
            workspace: &self.workspace,
            doc_host: &self.doc_host,
            sessions: &self.sessions,
            registry: &self.registry,
            repos: &self.repos,
        }
    }

    pub(super) async fn chat_fork(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        match method {
            methods::FORK_CHAT_AT => {
                let p: ForkChatAtRequest = parse_params(params)?;
                let chat = self.chat_forks().fork_at(&p).await.map_err(failed)?;
                RpcReply::value(&chat)
            }
            methods::EDIT_CHAT_MESSAGE => {
                let p: EditChatMessageRequest = parse_params(params)?;
                let edited = self.chat_forks().edit(&p).await.map_err(failed)?;
                RpcReply::value(&edited)
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }
}
