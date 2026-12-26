//! `GetStorageUsage` / `CleanUpStorage`: Settings → Storage (IM25,
//! `crate::storage_usage`), answered by the computer measured (both are
//! device-addressable).

use super::*;

impl EngineRpc {
    pub(super) async fn storage(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let storage = crate::storage_usage::Storage {
            workspace: &self.workspace,
            doc_host: &self.doc_host,
            repos: &self.repos,
            sessions: &self.sessions,
            uploads: &self.uploads,
        };
        if method == methods::GET_STORAGE_USAGE {
            return RpcReply::value(&storage.measure().await);
        }
        let request: halterio_proto::storage::CleanupRequest = parse_params(params)?;
        RpcReply::value(&storage.clean_up(request).await)
    }
}
