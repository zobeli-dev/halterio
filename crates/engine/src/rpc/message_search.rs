//! `SearchMessages` (IM5, `crate::message_index`): the sessions whose saved
//! messages match a query, from this engine's index. Device addressable
//! (`forwardable`): another device answers from its own index.

use super::*;
use halterio_proto::message_search::{SearchMessagesRequest, SearchMessagesResponse};

pub(super) fn handles(method: &str) -> bool {
    method == methods::SEARCH_MESSAGES
}

impl EngineRpc {
    pub(super) async fn message_search(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let p: SearchMessagesRequest = parse_params(params)?;
        let Some(index) = self.doc_host.message_index().cloned() else {
            return Err(RpcError::Failed("message search is not available".into()));
        };
        let indexing = index.indexing();
        let workspace = self.workspace.clone();
        let hits = tokio::task::spawn_blocking(move || {
            // Sessions in the trash, or gone, aren't results. Read from the
            // registry itself: the chats watch trails a delete a little.
            let seen = std::cell::RefCell::new(std::collections::HashMap::new());
            index.search(&p.query, p.limit, |chat_id| {
                *seen
                    .borrow_mut()
                    .entry(chat_id.to_owned())
                    .or_insert_with(|| workspace.chat(chat_id).ok().flatten().is_some())
            })
        })
        .await
        .map_err(|e| RpcError::Failed(e.to_string()))?
        .map_err(|e| {
            tracing::warn!(error = %e, "message search failed");
            RpcError::Failed("Couldn’t search messages".into())
        })?;
        RpcReply::value(&SearchMessagesResponse { hits, indexing })
    }
}
