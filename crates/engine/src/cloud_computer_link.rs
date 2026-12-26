//! A Cloud computer on the one connection model
//! (docs/design/one-connection-model.md §8, docs/design/cloud-computer.md §1).
//!
//! A Cloud computer isn't signed in to Halterio: its one edge identity is
//! the vault device the edge enrolled it with (`computer_vault.rs`). With
//! that identity's `link` token ([`computer_vault::link_tokens`]) it
//!
//! - **mirrors the account device directory**, read only
//!   ([`AccountDevices::mirror_only`]): every phone, browser and computer of
//!   the account becomes a paired device here with its own key and its
//!   kind's default scopes (§4), so none of them needs a pairing of its own
//!   (D-05). It publishes nothing: its own entry is the edge's, pinned at its
//!   first pairing (D-06). A device the directory revokes loses its session
//!   and, unlike on an ordinary host, its code pairing too
//!   ([`RemoteAccess::set_pairings_follow_directory`]);
//! - **hosts its device room** and serves Direct Link through it (`dl`
//!   frames, Noise end to end), with no plaintext service at all: no client
//!   ever spoke plaintext to a Cloud computer through the relay, so there is
//!   nothing to stay compatible with, and a token holder or the edge gets no
//!   RPC surface here. Clients treat a directory entry of kind `cloud` as
//!   speaking `dl` (its registry row doesn't exist: a Cloud computer isn't in
//!   the registry).
//!
//! The directory is read at start, whenever the edge nudges the device room
//! with [`DIRECTORY_NUDGE`] (it does on every directory change), and every
//! [`REFRESH_EVERY`] as a backstop.
//!
//! The public Direct Link listener behind Boat's URL stays: the desktop that
//! made the computer keeps its pairing there, and phones dial it first.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use halterio_rpc::{RpcError, RpcReply, RpcService, TokenSource};
use tokio::sync::watch;

use crate::account_devices::{AccountDevices, DirectoryKeys, Me};
use crate::computer_vault;
use crate::remote_host::RemoteAccess;
use crate::remote_peers::RemotePeers;
use crate::runner::RunnerIdentity;

/// The chat id of the device-room nudge the edge sends when the account
/// directory changes (edge/src/registry-room.ts `fanOutDevices`).
pub const DIRECTORY_NUDGE: &str = "account-devices";
/// How often the directory is read without a nudge.
pub const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);

/// What a plaintext relay frame gets here.
const PLAINTEXT_REFUSED: &str =
    "this Cloud computer takes Direct Link only through the relay; update Halterio";

/// Where the directory and the relay are, and how to sign in to them.
pub struct LinkConfig {
    /// The edge's `GET /account/devices`.
    pub directory_url: String,
    /// The edge's device rooms.
    pub relay_url: String,
    pub token: Arc<dyn TokenSource>,
    pub refresh_every: Duration,
}

impl LinkConfig {
    /// A Cloud computer's, from its vault identity.
    pub fn for_identity(identity: Arc<RunnerIdentity>) -> LinkConfig {
        let edge = identity.edge_url().trim_end_matches('/').to_string();
        LinkConfig {
            directory_url: edge.clone(),
            relay_url: edge,
            token: computer_vault::link_tokens(identity),
            refresh_every: REFRESH_EVERY,
        }
    }
}

/// The pieces of the engine the link works with. Clones share the running
/// link.
#[derive(Clone)]
pub struct CloudLink {
    device_id: String,
    data_dir: std::path::PathBuf,
    remote: Arc<RemoteAccess>,
    peers: Arc<RemotePeers>,
    keys: DirectoryKeys,
    running: Arc<Mutex<Option<Running>>>,
}

struct Running {
    /// The vault device it runs as, when it came from one.
    identity: Option<String>,
    directory: Arc<AccountDevices>,
    refresh: watch::Sender<u64>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    _relay: halterio_rpc::HostRelay,
}

impl Drop for Running {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl CloudLink {
    pub fn new(
        device_id: &str,
        remote: Arc<RemoteAccess>,
        peers: Arc<RemotePeers>,
        keys: DirectoryKeys,
    ) -> CloudLink {
        CloudLink {
            device_id: device_id.to_string(),
            data_dir: remote.data_dir().to_path_buf(),
            remote,
            peers,
            keys,
            running: Arc::new(Mutex::new(None)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start with the vault identity in `data_dir`, if the edge gave this
    /// engine one (a Cloud computer). Returns whether it runs. The same
    /// identity already running is left alone (the edge's enrollment is
    /// idempotent and may run again); a new one replaces it.
    pub async fn start_from_disk(&self, data_dir: &Path) -> bool {
        match computer_vault::load(data_dir) {
            Some(identity) => {
                let same = self
                    .lock()
                    .as_ref()
                    .is_some_and(|r| r.identity.as_deref() == Some(identity.device_id()));
                if !same {
                    self.start_with_identity(identity).await;
                }
                true
            }
            None => false,
        }
    }

    pub async fn start_with_identity(&self, identity: Arc<RunnerIdentity>) {
        let device = identity.device_id().to_string();
        self.start(LinkConfig::for_identity(identity)).await;
        if let Some(running) = self.lock().as_mut() {
            running.identity = Some(device);
        }
    }

    /// Mirror the directory and host the relay with `config`, replacing a
    /// link already running.
    pub async fn start(&self, config: LinkConfig) {
        self.remote.set_pairings_follow_directory(true).await;
        let me = Me {
            device_id: self.device_id.clone(),
            name: crate::local_device_name(&self.device_id),
            platform: crate::runner::device_platform(),
        };
        let directory = match AccountDevices::mirror_only(
            &config.directory_url,
            config.token.clone(),
            me,
            &self.data_dir,
            self.remote.clone(),
            self.peers.clone(),
            self.keys.clone(),
        ) {
            Ok(directory) => directory,
            Err(err) => {
                tracing::warn!(error = %err, "cloud computer: no identity for the account directory");
                return;
            }
        };
        let (refresh, changes) = watch::channel(0u64);
        let mut tasks = vec![directory.spawn(changes)];
        let periodic = refresh.clone();
        let every = config.refresh_every;
        tasks.push(tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.tick().await;
            loop {
                tick.tick().await;
                periodic.send_modify(|v| *v = v.wrapping_add(1));
            }
        }));
        let mut relay_config = halterio_rpc::HostRelayConfig::new(
            config.relay_url.clone(),
            self.device_id.clone(),
            config.token.clone(),
        );
        relay_config.dl = Some(dl_handler(self.remote.clone()));
        let relay = halterio_rpc::HostRelay::spawn(
            relay_config,
            Arc::new(DirectLinkOnly),
            nudge_handler(refresh.clone()),
        );
        tracing::info!(
            "cloud computer: mirroring the account directory, Direct Link through the relay"
        );
        *self.lock() = Some(Running {
            identity: None,
            directory,
            refresh,
            tasks,
            _relay: relay,
        });
    }

    /// Read the directory again now.
    pub fn refresh(&self) {
        if let Some(running) = self.lock().as_ref() {
            running.refresh.send_modify(|v| *v = v.wrapping_add(1));
        }
    }

    /// The directory as last read, while running.
    pub fn directory(&self) -> Option<Arc<AccountDevices>> {
        self.lock().as_ref().map(|r| r.directory.clone())
    }

    pub fn is_running(&self) -> bool {
        self.lock().is_some()
    }

    pub fn stop(&self) {
        self.lock().take();
    }
}

/// The relay's `dl` conns go to this computer's Direct Link host.
fn dl_handler(remote: Arc<RemoteAccess>) -> halterio_rpc::DlHandler {
    Arc::new(move |_conn: String, frames: halterio_rpc::DlFrames| {
        let remote = remote.clone();
        tokio::spawn(async move { remote.serve_relayed(frames).await });
    })
}

/// The device room's nudges: the edge's directory nudge reads the directory
/// again. A Cloud computer hosts no synced chats for anyone to nudge, so
/// anything else is acknowledged and dropped (an unacknowledged one would
/// stay queued at the edge).
pub fn nudge_handler(refresh: watch::Sender<u64>) -> halterio_rpc::NudgeHandler {
    Arc::new(move |chat_id: String| {
        if chat_id == DIRECTORY_NUDGE {
            refresh.send_modify(|v| *v = v.wrapping_add(1));
        } else {
            tracing::debug!(chat = %chat_id, "cloud computer: ignoring a nudge");
        }
        true
    })
}

/// A Cloud computer's plaintext relay service: none.
struct DirectLinkOnly;

#[async_trait]
impl RpcService for DirectLinkOnly {
    async fn handle(&self, _method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
        Err(RpcError::Failed(PLAINTEXT_REFUSED.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_directory_nudge_reads_it_again_and_every_nudge_is_acknowledged() {
        let (tx, mut rx) = watch::channel(0u64);
        let nudge = nudge_handler(tx);
        assert!(nudge("chat-1".into()));
        assert!(!rx.has_changed().unwrap());
        assert!(nudge(DIRECTORY_NUDGE.into()));
        assert!(rx.has_changed().unwrap());
        rx.mark_unchanged();
    }

    #[tokio::test]
    async fn the_relay_serves_no_plaintext() {
        let Err(err) = DirectLinkOnly
            .handle(halterio_rpc::methods::LIST_HARNESSES, serde_json::json!({}))
            .await
        else {
            panic!("served plaintext");
        };
        assert!(err.to_string().contains("Direct Link only"), "{err}");
    }
}
