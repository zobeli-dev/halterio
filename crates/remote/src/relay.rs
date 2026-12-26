//! Direct Link through the account relay
//! (docs/design/one-connection-model.md §5.1).
//!
//! The relay carries one conn's Direct Link messages as `dl` frames
//! ([`halterio_rpc::DlFrames`]): the prelude, the Noise handshake, then
//! sealed transport messages, exactly what a WebSocket on the listener
//! carries ([`FrameWire`]). The edge routes them by conn and can't read or
//! change them: a flipped byte fails the session.
//!
//! - **Host:** [`crate::RemoteHost::serve_frames`] serves a conn's frames
//!   like a socket the listener took, with the same handshake, the
//!   device's scopes and its own slots.
//! - **Dialer:** [`resume`] over a conn's frames, or [`RelayDialer`], which
//!   `halterio_rpc::LinkCache` and the phones use to pick the devices that
//!   speak it ([`halterio_rpc::device_room::RELAY_NOISE_V1`]) and run the
//!   handshake with each one's key from the account directory.

use std::sync::Arc;

use async_trait::async_trait;
use halterio_rpc::{DlDialer, DlFrames, DlSession, RpcError};

use crate::client::{self, DIAL_TIMEOUT, DirectLink};
use crate::identity::{Identity, KEY_LEN};
pub use crate::link::FrameWire;
use crate::{RemoteError, Result};

/// Resume with the host whose key is `host_key` over one relayed conn.
pub async fn resume(
    frames: DlFrames,
    identity: &Identity,
    host_key: &[u8; KEY_LEN],
) -> Result<DirectLink> {
    tokio::time::timeout(
        DIAL_TIMEOUT,
        client::resume_over(FrameWire::client(frames), identity, host_key),
    )
    .await
    .map_err(|_| RemoteError::Timeout)?
}

/// The key to reach a device with through the relay, when it speaks Direct
/// Link there.
pub type HostKeys = Arc<dyn Fn(&str) -> Option<[u8; KEY_LEN]> + Send + Sync>;

/// What a dialer does with a device it has no Direct Link to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsealed {
    /// It may be sent plaintext RPC frames.
    Allowed,
    /// It isn't dialed at all.
    Refused,
    /// As [`Unsealed::Refused`], because its Halterio is too old for Direct
    /// Link through the relay.
    TooOld,
}

/// Decides [`Unsealed`] by device id.
pub type UnsealedRule = Arc<dyn Fn(&str) -> Unsealed + Send + Sync>;

/// [`DlDialer`] with this device's identity and a way to look up hosts'
/// keys (the account directory, for devices that advertise
/// `relay-noise-v1`).
pub struct RelayDialer {
    identity: Identity,
    keys: HostKeys,
    pins: Option<Arc<DlPins>>,
    unsealed: Option<UnsealedRule>,
}

impl RelayDialer {
    pub fn new(identity: Identity, keys: HostKeys) -> RelayDialer {
        RelayDialer {
            identity,
            keys,
            pins: None,
            unsealed: None,
        }
    }

    /// Pin every device this dialer speaks Direct Link to (RC-6): from then
    /// on it is reached that way or not at all.
    pub fn with_pins(mut self, pins: Arc<DlPins>) -> RelayDialer {
        self.pins = Some(pins);
        self
    }

    /// Which devices may be sent plaintext frames for want of Direct Link
    /// (a pinned one never is). Without a rule, every other one.
    pub fn with_unsealed(mut self, rule: UnsealedRule) -> RelayDialer {
        self.unsealed = Some(rule);
        self
    }

    fn unsealed(&self, device_id: &str) -> Unsealed {
        if self.pins.as_ref().is_some_and(|pins| pins.contains(device_id)) {
            return Unsealed::Refused;
        }
        self.unsealed
            .as_ref()
            .map_or(Unsealed::Allowed, |rule| rule(device_id))
    }
}

/// The devices this one has reached with Direct Link through the relay
/// (security audit 2026-12-05, RC-6). Kept in `{dir}/relay-pins.json`, so
/// an edge that later strips a device's `relay-noise-v1` or its key, or
/// garbles its `dl` frames, can't turn the link back into plaintext.
pub struct DlPins {
    path: Option<std::path::PathBuf>,
    pinned: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

/// The pins' file in their folder.
pub const PINS_FILE: &str = "relay-pins.json";

impl DlPins {
    /// The pins in `dir`, or none when there's no file (or it can't be
    /// read: pins only ever add safety).
    pub fn load(dir: &std::path::Path) -> DlPins {
        let path = dir.join(PINS_FILE);
        let pinned = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        DlPins {
            path: Some(path),
            pinned: std::sync::Mutex::new(pinned),
        }
    }

    /// Pins kept in memory only (tests).
    pub fn in_memory() -> DlPins {
        DlPins {
            path: None,
            pinned: Default::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeSet<String>> {
        self.pinned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn contains(&self, device_id: &str) -> bool {
        self.lock().contains(device_id)
    }

    /// Pin `device_id`; written through at once.
    pub fn pin(&self, device_id: &str) {
        let mut pinned = self.lock();
        if !pinned.insert(device_id.to_string()) {
            return;
        }
        let Some(path) = &self.path else {
            return;
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let temp = path.with_extension("json.tmp");
            std::fs::write(&temp, serde_json::to_vec(&*pinned)?)?;
            std::fs::rename(&temp, path)
        };
        if let Err(err) = write() {
            tracing::warn!(error = %err, device = %device_id, "relay: pinning Direct Link failed");
        }
    }
}

/// Aborts the session's task when the link lets go of it.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[async_trait]
impl DlDialer for RelayDialer {
    fn speaks_dl(&self, device_id: &str) -> bool {
        let speaks = (self.keys)(device_id).is_some();
        if speaks && let Some(pins) = &self.pins {
            pins.pin(device_id);
        }
        speaks
    }

    fn requires_dl(&self, device_id: &str) -> bool {
        self.unsealed(device_id) != Unsealed::Allowed
    }

    fn too_old(&self, device_id: &str) -> bool {
        self.unsealed(device_id) == Unsealed::TooOld
    }

    async fn open(&self, device_id: &str, frames: DlFrames) -> Result<DlSession, RpcError> {
        let key = (self.keys)(device_id)
            .ok_or_else(|| RpcError::Transport(format!("no Direct Link key for {device_id}")))?;
        let mut link = resume(frames, &self.identity, &key)
            .await
            .map_err(|err| RpcError::Transport(format!("Direct Link: {err}")))?;
        let client = link.shared_client();
        let (ended_tx, ended) = tokio::sync::oneshot::channel();
        // The task holds the link: it lives until the session ends or the
        // caller drops the guard.
        let task = tokio::spawn(async move {
            let end = link.ended().await;
            let _ = ended_tx.send(end_reason(&end));
        });
        Ok(DlSession {
            client,
            ended,
            guard: Box::new(AbortOnDrop(task)),
        })
    }
}

/// A [`crate::LinkEnd`] in the words `DeviceLink` reports ends with.
fn end_reason(end: &crate::LinkEnd) -> String {
    match end {
        crate::LinkEnd::Closed => "closed".into(),
        crate::LinkEnd::Revoked => "revoked".into(),
        crate::LinkEnd::Silent => "host echo silent".into(),
        crate::LinkEnd::Kicked => "kicked".into(),
        crate::LinkEnd::Failed(err) => format!("failed: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_survive_a_restart_and_a_dialer_requires_its_pins() {
        let dir = tempfile::tempdir().unwrap();
        let pins = Arc::new(DlPins::load(dir.path()));
        let dialer = RelayDialer::new(
            Identity::generate().unwrap(),
            Arc::new(|id: &str| (id == "b").then_some([1; KEY_LEN])),
        )
        .with_pins(pins.clone());
        assert!(!dialer.requires_dl("b"));
        assert!(dialer.speaks_dl("b"));
        assert!(dialer.requires_dl("b"));
        assert!(!dialer.speaks_dl("c"));
        assert!(!dialer.requires_dl("c"));
        // A rule decides for the devices that aren't pinned.
        let dialer = dialer.with_unsealed(Arc::new(|id: &str| match id {
            "cloud-1" => Unsealed::Allowed,
            "attic" => Unsealed::TooOld,
            _ => Unsealed::Refused,
        }));
        assert!(!dialer.requires_dl("cloud-1"));
        assert!(dialer.requires_dl("c") && !dialer.too_old("c"));
        assert!(dialer.requires_dl("attic") && dialer.too_old("attic"));
        assert!(dialer.requires_dl("b") && !dialer.too_old("b"));
        let again = DlPins::load(dir.path());
        assert!(again.contains("b"));
        assert!(!again.contains("c"));
    }
}
