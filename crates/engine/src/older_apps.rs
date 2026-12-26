//! "Allow older Halterio apps" (Settings → Remote access) and the relay's
//! plaintext `rpc` frames (docs/design/one-connection-model.md §8, P6).
//!
//! Whoever holds one of the account's tokens, the edge included, can send
//! plaintext frames to a computer's device room and read what it answers. So
//! a computer
//!
//! - **serves** them only while the switch is on ([`refuse_plaintext`]).
//!   Every client since 0.10 reaches it with Direct Link instead, sealed end
//!   to end, with its own key and scopes;
//! - **sends** them only while the switch is on, or to a Cloud session's
//!   machine ([`relay_dialer`]). That machine isn't signed in and mirrors no
//!   account directory, so it has no key to check a caller by. The edge made
//!   it and its `cloud-` id, so it can't pass off a computer as one.

use std::sync::Arc;

use futures::StreamExt as _;
use halterio_proto::CLOUD_DEVICE_PREFIX;
use halterio_proto::capabilities::RELAY_NOISE_V1;
use halterio_remote::relay::{DlPins, HostKeys, RelayDialer, Unsealed};
use halterio_rpc::{DlDialer, DlFrames, DlSession, RpcError, RpcReply, RpcService};

use crate::account_devices::DirectoryKeys;
use crate::remote_host::RemoteAccess;
use crate::workspace_host::WorkspaceHost;

/// What a plaintext relay call gets while the switch is off. An older app
/// shows it as it is.
pub const PLAINTEXT_REFUSED: &str = "This computer takes only encrypted connections. Update \
     Halterio on this device, or turn on “Allow older Halterio apps” in Settings → Remote access \
     on that computer.";

/// Serve `service` to the relay's plaintext callers while the switch is on.
/// Turning it off also ends the streams they still watch, at their next item.
pub(crate) fn refuse_plaintext(
    service: Arc<dyn RpcService>,
    remote: Arc<RemoteAccess>,
) -> Arc<dyn RpcService> {
    struct WhileAllowed {
        service: Arc<dyn RpcService>,
        remote: Arc<RemoteAccess>,
    }

    #[async_trait::async_trait]
    impl RpcService for WhileAllowed {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            if !self.remote.allow_older_apps() {
                tracing::info!(%method, "relay: refused a plaintext call from an older app");
                return Err(RpcError::Failed(PLAINTEXT_REFUSED.into()));
            }
            Ok(match self.service.handle(method, params).await? {
                RpcReply::Stream(items) => {
                    let remote = self.remote.clone();
                    RpcReply::Stream(
                        items
                            .take_while(move |_| futures::future::ready(remote.allow_older_apps()))
                            .boxed(),
                    )
                }
                value => value,
            })
        }
    }

    Arc::new(WhileAllowed { service, remote })
}

/// How this engine reaches other computers through the relay: Direct Link
/// with its own key, to a computer that advertises `relay-noise-v1` and whose
/// key the account directory lists. One it has reached that way stays on it,
/// whatever its registry row says now (RC-6).
pub(crate) fn relay_dialer(
    remote: &Arc<RemoteAccess>,
    keys: DirectoryKeys,
    workspace: WorkspaceHost,
) -> Arc<dyn DlDialer> {
    let may_send = {
        // `remote` serves the engine's RPC, which holds the links this dialer
        // is part of: a strong handle would keep a signed-out engine alive.
        let remote = Arc::downgrade(remote);
        move |device_id: &str| {
            device_id.starts_with(CLOUD_DEVICE_PREFIX)
                || remote
                    .upgrade()
                    .is_some_and(|remote| remote.allow_older_apps())
        }
    };
    let identity = match halterio_remote::Identity::load_or_create(remote.data_dir()) {
        Ok(identity) => identity,
        Err(err) => {
            tracing::warn!(error = %err, "remote: no identity; computers can't be reached through the relay");
            return Arc::new(NoIdentity(Box::new(may_send)));
        }
    };
    let pins = Arc::new(DlPins::load(&remote.data_dir().join("remote")));
    let pinned = pins.clone();
    let rows = workspace.clone();
    let lookup: HostKeys = Arc::new(move |device_id: &str| {
        if !pinned.contains(device_id) && !rows.device_supports(device_id, RELAY_NOISE_V1) {
            return None;
        }
        keys.get(device_id)
    });
    let unsealed = Arc::new(move |device_id: &str| {
        if may_send(device_id) {
            Unsealed::Allowed
        } else if workspace.device_lacks(device_id, RELAY_NOISE_V1) {
            Unsealed::TooOld
        } else {
            Unsealed::Refused
        }
    });
    Arc::new(
        RelayDialer::new(identity, lookup)
            .with_pins(pins)
            .with_unsealed(unsealed),
    )
}

/// The dialer of an engine whose identity couldn't be read: it has no key to
/// seal with, which is no reason to send a computer anything unsealed.
struct NoIdentity(Box<dyn Fn(&str) -> bool + Send + Sync>);

#[async_trait::async_trait]
impl DlDialer for NoIdentity {
    fn speaks_dl(&self, _device_id: &str) -> bool {
        false
    }

    fn requires_dl(&self, device_id: &str) -> bool {
        !(self.0)(device_id)
    }

    async fn open(&self, _device_id: &str, _frames: DlFrames) -> Result<DlSession, RpcError> {
        Err(RpcError::Transport("this computer has no identity".into()))
    }
}
