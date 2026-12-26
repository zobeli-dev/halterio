//! How the host reaches a sandbox's engine (docs/design/cloud-sandboxes.md,
//! "Connecting").
//!
//! As an app pairs with a Cloud computer: the edge opens a one-time offer on
//! the sandbox (`POST …/sandboxes/{id}/pair {deviceId}`), this engine pairs
//! with it over its `wss://` address, and from then on resumes with the key
//! it pinned. Sandboxes are kept apart from the paired hosts
//! (`remote_peers.rs`): they never join the device list or the sidebar, and
//! their pairings live in `links.json` beside the manager's state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use halterio_proto::cloud_sandbox::SandboxView;
use halterio_remote::{
    Identity, KEY_LEN, Offer, PairRequest, PairingClient, Scope, Scopes, client,
};
use halterio_rpc::RpcClient;
use serde::{Deserialize, Serialize};

use super::edge::SandboxEdge;

/// A connection to one sandbox's engine.
#[async_trait]
pub trait SandboxLink: Send + Sync {
    /// A client for `sandbox`'s engine, pairing through `edge` if needed.
    async fn client(
        &self,
        sandbox: &SandboxView,
        edge: &dyn SandboxEdge,
    ) -> Result<Arc<RpcClient>, String>;
    /// Drop the connection and the pairing (the sandbox is gone, or its disk
    /// is new).
    fn forget(&self, sandbox_id: &str);
    /// Drop the connection only (it stopped, or the link broke): the next
    /// call dials again.
    fn forget_connection(&self, sandbox_id: &str) {
        let _ = sandbox_id;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pinned {
    device_id: String,
    /// The host key, base64.
    host_key: String,
    addrs: Vec<String>,
}

impl Pinned {
    fn key(&self) -> Option<[u8; KEY_LEN]> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(&self.host_key)
            .ok()?
            .try_into()
            .ok()
    }
}

/// Whether a Direct Link address names this machine (loopback, or no
/// address at all): never where a sandbox is.
fn is_this_machine(addr: &str) -> bool {
    let rest = addr
        .strip_prefix("wss://")
        .or_else(|| addr.strip_prefix("ws://"))
        .unwrap_or(addr);
    let authority = rest.split('/').next().unwrap_or(rest);
    if let Ok(socket) = authority.parse::<std::net::SocketAddr>() {
        return socket.ip().is_loopback() || socket.ip().is_unspecified();
    }
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host)
        .trim_matches(|c| c == '[' || c == ']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

fn encode_key(key: &[u8; KEY_LEN]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(key)
}

/// One sandbox's connection. Its own lock is held through a dial and a
/// pairing, so one slow sandbox never holds up another (review finding 14).
#[derive(Default)]
struct Slot {
    link: Option<client::DirectLink>,
    /// The [`DirectLinks::dropped`] count this link was made after.
    generation: u64,
}

/// Over Direct Link, from this engine's own identity.
pub struct DirectLinks {
    data_dir: PathBuf,
    file: PathBuf,
    device_id: String,
    pinned: Mutex<HashMap<String, Pinned>>,
    open: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Slot>>>>,
    /// How many times each sandbox's connection was dropped. A drop never
    /// waits for a dial in progress; the next `client` sees the count moved
    /// and dials again, so a drop asked during a connect isn't lost.
    dropped: Mutex<HashMap<String, u64>>,
}

impl DirectLinks {
    /// `data_dir` holds this engine's identity; `file` the pairings.
    pub fn new(data_dir: PathBuf, file: PathBuf, device_id: String) -> Self {
        let pinned = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            data_dir,
            file,
            device_id,
            pinned: Mutex::new(pinned),
            open: Default::default(),
            dropped: Default::default(),
        }
    }

    fn slot(&self, sandbox_id: &str) -> Arc<tokio::sync::Mutex<Slot>> {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(sandbox_id.to_string())
            .or_default()
            .clone()
    }

    fn generation(&self, sandbox_id: &str) -> u64 {
        self.dropped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(sandbox_id)
            .copied()
            .unwrap_or(0)
    }

    fn pinned(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pinned>> {
        self.pinned.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self) {
        let bytes = serde_json::to_vec_pretty(&*self.pinned()).unwrap_or_default();
        if let Err(error) = halterio_rpc::private_fs::write_private_atomic(&self.file, &bytes) {
            tracing::warn!(%error, "cloud sandbox: saving the pairings failed");
        }
    }

    async fn pair(
        &self,
        sandbox: &SandboxView,
        edge: &dyn SandboxEdge,
        identity: &Identity,
    ) -> Result<Pinned, String> {
        let pairing = edge
            .pair(&sandbox.id, &self.device_id)
            .await
            .map_err(|e| e.message)?;
        let offer = Offer::parse(pairing.link.trim()).map_err(|e| e.to_string())?;
        // The offer also lists where the sandbox's engine listens on its
        // own machine (127.0.0.1): from here that is this computer, and on a
        // Cloud computer this engine's own listener, which answers with a
        // misleading error and counts a failed handshake against itself.
        let mut addrs = vec![pairing.address.clone()];
        addrs.extend(offer.addrs.iter().filter(|a| !is_this_machine(a)).cloned());
        let request = PairRequest {
            name: crate::local_device_name(&self.device_id),
            platform: crate::runner::device_platform(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            requested_scopes: Some(
                // What the edge's offer grants (SANDBOX_SCOPES in
                // edge/src/cloud/computer-script.ts): the sandbox engine's
                // RPCs need `terminal`; nothing here drives or administers it.
                [Scope::Observe, Scope::Terminal]
                    .into_iter()
                    .collect::<Scopes>(),
            ),
        };
        let mut last = String::from("the offer lists no address");
        for addr in &addrs {
            match client::pair(
                addr,
                identity,
                PairingClient::Offer(offer.clone()),
                &request,
            )
            .await
            {
                Ok(host) => {
                    let pinned = Pinned {
                        device_id: host.device_id,
                        host_key: encode_key(&host.host_key),
                        addrs: addrs.clone(),
                    };
                    self.pinned().insert(sandbox.id.clone(), pinned.clone());
                    self.save();
                    return Ok(pinned);
                }
                Err(error) => last = format!("{addr}: {error}"),
            }
        }
        Err(format!("Couldn’t connect to the sandbox ({last})"))
    }
}

#[async_trait]
impl SandboxLink for DirectLinks {
    async fn client(
        &self,
        sandbox: &SandboxView,
        edge: &dyn SandboxEdge,
    ) -> Result<Arc<RpcClient>, String> {
        let slot = self.slot(&sandbox.id);
        let mut slot = slot.lock().await;
        let generation = self.generation(&sandbox.id);
        if slot.generation != generation {
            slot.link = None;
            slot.generation = generation;
        }
        if let Some(link) = &slot.link
            && link.client().close_reason().is_none()
        {
            return Ok(link.shared_client());
        }
        slot.link = None;
        let identity = Identity::load_or_create(&self.data_dir).map_err(|e| e.to_string())?;
        let known = self.pinned().get(&sandbox.id).cloned();
        let mut addrs: Vec<String> = sandbox.address.iter().cloned().collect();
        if let Some(pinned) = &known {
            for addr in &pinned.addrs {
                if !addrs.contains(addr) && !is_this_machine(addr) {
                    addrs.push(addr.clone());
                }
            }
            // A sandbox engine with another id is a new disk: pair again.
            let same = sandbox
                .device_id
                .as_deref()
                .is_none_or(|id| id == pinned.device_id);
            if same
                && let Some(key) = pinned.key()
                && let Ok((link, _)) = client::resume_any(&addrs, &identity, &key).await
            {
                let shared = link.shared_client();
                slot.link = Some(link);
                return Ok(shared);
            }
        }
        let pinned = self.pair(sandbox, edge, &identity).await?;
        let key = pinned.key().ok_or("the sandbox’s key didn’t keep")?;
        let (link, _) = client::resume_any(&pinned.addrs, &identity, &key)
            .await
            .map_err(|e| format!("Couldn’t connect to the sandbox: {e}"))?;
        let shared = link.shared_client();
        slot.link = Some(link);
        Ok(shared)
    }

    fn forget(&self, sandbox_id: &str) {
        if self.pinned().remove(sandbox_id).is_some() {
            self.save();
        }
        self.forget_connection(sandbox_id);
    }

    fn forget_connection(&self, sandbox_id: &str) {
        *self
            .dropped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(sandbox_id.to_string())
            .or_default() += 1;
    }
}

/// In-process: the sandbox's engine side answers in this process
/// (`memory_client`). For tests, and a development engine without an edge.
pub struct InProcess {
    side: Arc<super::side::SandboxSide>,
    client: Mutex<HashMap<String, Arc<RpcClient>>>,
    /// The sandboxes whose connection the manager dropped, in order.
    pub dropped: Mutex<Vec<String>>,
    /// Refuse to connect to a sandbox the edge doesn't show `ready`, as a
    /// stopped machine's engine doesn't answer.
    pub check_awake: std::sync::atomic::AtomicBool,
}

impl InProcess {
    pub fn new(side: super::side::SandboxSide) -> Self {
        Self {
            side: Arc::new(side),
            client: Mutex::default(),
            dropped: Mutex::default(),
            check_awake: Default::default(),
        }
    }
}

#[async_trait]
impl SandboxLink for InProcess {
    async fn client(
        &self,
        sandbox: &SandboxView,
        edge: &dyn SandboxEdge,
    ) -> Result<Arc<RpcClient>, String> {
        if self.check_awake.load(std::sync::atomic::Ordering::Relaxed)
            && !edge
                .get(&sandbox.id)
                .await
                .ok()
                .flatten()
                .is_some_and(|v| v.is_ready())
        {
            return Err("Couldn’t reach the sandbox: it isn’t running.".into());
        }
        let mut clients = self.client.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(clients
            .entry(sandbox.id.clone())
            .or_insert_with(|| {
                let side: Arc<dyn halterio_rpc::RpcService> = self.side.clone();
                Arc::new(halterio_rpc::memory_client(side))
            })
            .clone())
    }

    fn forget(&self, sandbox_id: &str) {
        self.client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sandbox_id);
    }

    fn forget_connection(&self, sandbox_id: &str) {
        self.dropped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sandbox_id.to_string());
        self.forget(sandbox_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandboxs_own_loopback_is_never_dialled() {
        for here in [
            "127.0.0.1:28655",
            "[::1]:28655",
            "0.0.0.0:28655",
            "localhost:28655",
            "ws://127.0.0.1:28655/link",
        ] {
            assert!(is_this_machine(here), "{here}");
        }
        for there in [
            "wss://box-node-ef33413d1a5fa906-28655.on.boat.dev",
            "10.0.0.7:28655",
            "[2001:41d0:8:cc54:100::2e]:28655",
            "sandbox.example:28655",
        ] {
            assert!(!is_this_machine(there), "{there}");
        }
    }

    /// Review finding 14: one sandbox's dial doesn't hold up another's, and
    /// a drop asked during a dial isn't lost (it used `try_lock` and did
    /// nothing while any connect was in progress).
    #[tokio::test]
    async fn sandboxes_connect_apart_and_a_drop_during_a_dial_counts() {
        let dir = tempfile::tempdir().unwrap();
        let links = DirectLinks::new(
            dir.path().to_path_buf(),
            dir.path().join("links.json"),
            "host".into(),
        );
        let slow = links.slot("sb-slow");
        let _dialling = slow.lock().await;
        assert!(
            links.slot("sb-other").try_lock().is_ok(),
            "another sandbox isn't held up by this one's dial"
        );
        assert_eq!(links.generation("sb-slow"), 0);
        links.forget_connection("sb-slow");
        assert_eq!(
            links.generation("sb-slow"),
            1,
            "the drop counts while the dial holds the slot; the next client dials again"
        );
    }
}
