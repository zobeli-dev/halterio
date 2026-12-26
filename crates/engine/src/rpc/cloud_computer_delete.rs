//! Settings → Cloud → Delete (docs/design/cloud-computer.md §2).
//!
//! The edge deletes the machine and ends its vault identity. A Cloud computer
//! is also a paired Direct Link host of this engine, and a host that no longer
//! exists would stay in the sidebar and in Settings → Devices as a computer
//! that is offline for good. So the engine that asks for the delete forgets
//! the pairing too. Other devices paired with that computer keep theirs until
//! the person removes it there (Settings → Devices).

use super::*;

impl EngineRpc {
    /// `CloudComputerDelete {id}`.
    pub(super) async fn delete_cloud_computer(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let p: crate::cloud_client::ComputerParams = parse_params(params)?;
        let computer = self
            .cloud()
            .computer_action(&p.id, crate::cloud_client::ComputerAction::Delete)
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if let (Some(peers), Some(device)) = (&self.peers, computer.device_id.as_deref())
            && peers.is_host(device)
        {
            match peers.remove(device) {
                Ok(_) => {
                    tracing::info!(computer = %p.id, device, "Cloud computer deleted; pairing removed")
                }
                Err(error) => {
                    tracing::warn!(computer = %p.id, device, %error, "Cloud computer deleted; its pairing stays")
                }
            }
        }
        RpcReply::value(&computer)
    }
}
