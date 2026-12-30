//! [`RemoteHost`]: one engine's Direct Link host. It owns the identity, the
//! paired devices, the pairing offer, the audit log and the live connections,
//! and serves each connection the [`crate::Listener`] accepts (design §4–5).
//!
//! A connection goes: WebSocket on `/link` → text prelude → Noise handshake,
//! all within [`HandshakeLimits::handshake`]. Then either
//!
//! - **pair**: the client's `PairRequest` claims the offer, the connection
//!   waits for the person at the host (or the 2-minute timeout), sends the
//!   `PairResult` and closes; or
//! - **resume**: the client's key must belong to a paired, unrevoked device,
//!   and its first transport message must arrive within the same timeout (a
//!   replayed IK message 1 can't produce one). Its calls go through a
//!   [`ScopedService`] until either end closes, the link falls silent, or the
//!   device is revoked.
//!
//! A handshake that fails counts against the peer's address
//! ([`crate::listener::RateLimiter`]) and, when pairing, against the offer.
//!
//! Each connection holds a [`crate::slots`] slot: a handshake slot until the
//! handshake ends, then a session slot. One paired device keeps at most
//! [`MAX_SESSIONS_PER_DEVICE`] sessions; a new one closes its oldest.
//!
//! The same handshake and session also run over the account relay
//! ([`RemoteHost::serve_frames`], docs/design/one-connection-model.md §5.1):
//! a conn of `dl` frames instead of a socket, served whether or not the
//! listener is on. Only a resume from a key already in the paired-device
//! store gets in (an account device or a QR-paired one); pairing isn't
//! offered there. Relayed connections have their own slots
//! ([`crate::slots::RelaySlots`]), counted per device rather than per address,
//! and their own epoch ([`RemoteHost::disconnect_relayed`]).
//!
//! Besides the calls ([`ScopedService`]), the audit records pairings,
//! connections, revokes, access changes and blocked addresses.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_rpc::RpcService;
use serde::Serialize;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::account::{AccountEntry, AccountSync, LockGuard};
use crate::audit::{Audit, AuditEntry, Event};
use crate::frame::{Mode, Prelude, Via};
use crate::identity::{Identity, KEY_LEN};
use crate::link::{self, FrameWire, Kick, Side, Wire, WireMessage};
use crate::listener::{HANDSHAKE_TIMEOUT, RateLimiter, SharedLimiter};
use crate::noise::{Handshake, Session};
use crate::pairing::{
    OfferTicket, PairRequest, PairResult, PairingError, PairingHost, PendingPairing,
};
use crate::policy::{Relay, Scope, Scopes};
use crate::scoped::{Grant, ScopedService};
use crate::slots::{HandshakeSlot, MAX_SESSIONS_PER_DEVICE, RelayHandshakeSlot, RelaySlots, Slots};
use crate::store::{PairedDevice, PairedDevices};
use crate::{RemoteError, Result};

/// Unix seconds.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Connection timing. Tests shorten these.
#[derive(Clone, Copy, Debug)]
pub struct HandshakeLimits {
    /// From accept to a finished handshake (and, when pairing, the request).
    pub handshake: Duration,
    /// A session silent this long is dropped.
    pub lease: Duration,
}

impl Default for HandshakeLimits {
    fn default() -> Self {
        Self {
            handshake: HANDSHAKE_TIMEOUT,
            lease: link::SILENCE_LEASE,
        }
    }
}

/// A paired device as `ListPairedDevices` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRow {
    #[serde(flatten)]
    pub device: PairedDevice,
    pub fingerprint: String,
    /// Live connections right now.
    pub connections: usize,
}

/// One unrevoked paired device for the titlebar pill (`WatchRemotePresence`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Presence {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub connections: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<u64>,
}

/// The pairing request waiting for an answer, for `WatchPairingRequests`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingView {
    pub pending: Option<PendingPairing>,
    /// This host's key fingerprint, to compare when `confirmFingerprint`.
    pub host_fingerprint: String,
}

/// A live session.
struct Live {
    device_id: String,
    grant: Grant,
    kick: Option<oneshot::Sender<Kick>>,
    /// Came through the account relay, not the listener.
    relayed: bool,
}

/// Where a connection came from.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Route {
    /// The listener: the client's address (after a local relay's
    /// `X-Forwarded-For`).
    Address(SocketAddr),
    /// The account relay's `dl` frames. The relay's address says nothing
    /// about the client.
    Relay,
}

impl Route {
    fn is_relay(self) -> bool {
        matches!(self, Route::Relay)
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Route::Address(addr) => addr.fmt(f),
            Route::Relay => f.write_str("relay"),
        }
    }
}

/// Record where a connection came from on an audit entry.
fn with_route(entry: AuditEntry, route: Route) -> AuditEntry {
    match route {
        Route::Address(addr) => entry.with_address(addr.ip()),
        Route::Relay => entry.with_detail("relay"),
    }
}

/// The connection waiting on the person at the host.
struct Waiting {
    request_id: String,
    answer: oneshot::Sender<PairResult>,
}

struct State {
    store: PairedDevices,
    pairing: PairingHost,
    waiting: Option<Waiting>,
    live: HashMap<u64, Live>,
    /// Bumped by [`RemoteHost::disconnect_all`]. A handshake that started
    /// before a bump doesn't become a session.
    epoch: u64,
    /// The same for relayed connections, bumped by
    /// [`RemoteHost::disconnect_relayed`].
    relay_epoch: u64,
}

/// One engine's Direct Link host. Share it as `Arc<RemoteHost>`.
pub struct RemoteHost {
    identity: Identity,
    host_device_id: String,
    host_name: String,
    service: Arc<dyn RpcService>,
    limits: HandshakeLimits,
    state: Mutex<State>,
    limiter: SharedLimiter,
    slots: Slots,
    relay_slots: RelaySlots,
    audit: Arc<Audit>,
    pairing_tx: watch::Sender<PairingView>,
    presence_tx: watch::Sender<Vec<Presence>>,
    next_conn: AtomicU64,
    /// The devices this host passes paired devices' calls on to ([`Relay`]).
    relay: Mutex<Option<Relay>>,
    /// What devices holding `cloud` are served instead of `service`
    /// ([`ScopedService::with_cloud`]).
    cloud_service: Mutex<Option<Arc<dyn RpcService>>>,
    /// How many relays on this machine stand in front of the listener
    /// ([`forwarded_for`]).
    proxy_hops: std::sync::atomic::AtomicUsize,
    /// [`Self::set_pairings_follow_directory`].
    pairings_follow_directory: std::sync::atomic::AtomicBool,
    /// [`Self::set_lock_guard`].
    lock_guard: Mutex<Option<LockGuard>>,
}

/// `HALTERIO_REMOTE_PROXY_HOPS`: how many relays on this machine append to
/// `X-Forwarded-For` before a connection reaches the listener. Unset is one,
/// a Cloud computer's (Boat's HTTPS proxy); `0` believes no forwarded address.
pub const PROXY_HOPS_ENV: &str = "HALTERIO_REMOTE_PROXY_HOPS";
/// The most relays [`PROXY_HOPS_ENV`] may name.
const MAX_PROXY_HOPS: usize = 4;

fn proxy_hops_from_env() -> usize {
    std::env::var(PROXY_HOPS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(1, |n| n.min(MAX_PROXY_HOPS))
}

impl RemoteHost {
    /// A host for the engine at `data_dir`, serving `service` (the engine's
    /// full RPC surface; every connection filters it) to paired devices.
    pub fn open(
        data_dir: &Path,
        host_device_id: impl Into<String>,
        host_name: impl Into<String>,
        service: Arc<dyn RpcService>,
    ) -> Result<Arc<RemoteHost>> {
        let identity = Identity::load_or_create(data_dir)?;
        let store = PairedDevices::load(data_dir)?;
        let audit = Arc::new(Audit::load(data_dir));
        Ok(Self::new(
            identity,
            store,
            audit,
            host_device_id.into(),
            host_name.into(),
            service,
            HandshakeLimits::default(),
        ))
    }

    pub fn new(
        identity: Identity,
        store: PairedDevices,
        audit: Arc<Audit>,
        host_device_id: String,
        host_name: String,
        service: Arc<dyn RpcService>,
        limits: HandshakeLimits,
    ) -> Arc<RemoteHost> {
        let host_fingerprint = identity.fingerprint();
        let host = RemoteHost {
            identity,
            host_device_id,
            host_name,
            service,
            limits,
            state: Mutex::new(State {
                store,
                pairing: PairingHost::new(),
                waiting: None,
                live: HashMap::new(),
                epoch: 0,
                relay_epoch: 0,
            }),
            limiter: Mutex::new(RateLimiter::new()),
            slots: Slots::new(),
            relay_slots: RelaySlots::new(),
            audit,
            pairing_tx: watch::Sender::new(PairingView {
                pending: None,
                host_fingerprint,
            }),
            presence_tx: watch::Sender::new(Vec::new()),
            next_conn: AtomicU64::new(1),
            relay: Mutex::new(None),
            cloud_service: Mutex::new(None),
            proxy_hops: std::sync::atomic::AtomicUsize::new(proxy_hops_from_env()),
            pairings_follow_directory: std::sync::atomic::AtomicBool::new(false),
            lock_guard: Mutex::new(None),
        };
        host.publish_presence(&host.state.lock().unwrap());
        Arc::new(host)
    }

    pub fn public_key(&self) -> &[u8; KEY_LEN] {
        self.identity.public_key()
    }

    pub fn fingerprint(&self) -> String {
        self.identity.fingerprint()
    }

    pub fn host_device_id(&self) -> &str {
        &self.host_device_id
    }

    /// How many relays on this machine append to `X-Forwarded-For` in front
    /// of the listener (default [`PROXY_HOPS_ENV`], else one). Zero believes
    /// no forwarded address.
    pub fn set_proxy_hops(&self, hops: usize) {
        self.proxy_hops
            .store(hops.min(MAX_PROXY_HOPS), Ordering::Relaxed);
    }

    /// A Cloud computer's: a device paired with a code whose key the account
    /// directory revokes is revoked here too
    /// ([`PairedDevices::sync_account_with`]).
    pub fn set_pairings_follow_directory(&self, follow: bool) {
        self.pairings_follow_directory
            .store(follow, Ordering::Relaxed);
    }

    /// The account lock this host's engine pinned, while it's on (EC-1): a
    /// code pairing of a key the lock holds back is refused, and on a Cloud
    /// computer ([`Self::set_pairings_follow_directory`]) so is any key the
    /// lock doesn't approve, and code pairings made before of any key the
    /// lock doesn't approve are revoked (their sessions close), the same
    /// rule as [`LockGuard::refuses`] (F3-2). `None` while the lock is off.
    /// Returns the ids it revoked.
    pub fn set_lock_guard(&self, guard: Option<LockGuard>) -> Result<Vec<String>> {
        let trusted = guard.as_ref().map(|g| g.trusted.clone());
        *self.lock_guard.lock().unwrap() = guard;
        let follow = self.pairings_follow_directory.load(Ordering::Relaxed);
        let Some(trusted) = trusted.filter(|_| follow) else {
            return Ok(Vec::new());
        };
        let mut state = self.state.lock().unwrap();
        let revoked = state
            .store
            .revoke_pairings_where(|key| !trusted.contains(key));
        let closed: Vec<String> = match &revoked {
            Ok(ids) => ids.clone(),
            Err(_) => state
                .live
                .values()
                .filter(|l| state.store.get(&l.device_id).is_none_or(|d| d.revoked))
                .map(|l| l.device_id.clone())
                .collect(),
        };
        for id in &closed {
            for live in state.live.values_mut().filter(|l| &l.device_id == id) {
                live.grant.revoke();
                if let Some(kick) = live.kick.take() {
                    let _ = kick.send(Kick::Revoked);
                }
            }
            tracing::info!(device = %id, "remote: pairing revoked, account lock holds its key back");
            self.record(
                AuditEntry::event(unix_now(), id.clone(), Event::Revoked)
                    .with_detail("account lock"),
            );
        }
        self.publish_presence(&state);
        revoked
    }

    /// Let paired devices' calls also name the devices `relay` accepts (a
    /// Windows host's WSL distros). Applies to connections made after.
    pub fn set_relay(&self, relay: Option<Relay>) {
        *self.relay.lock().unwrap() = relay;
    }

    /// Serve `service` to devices while they hold `cloud`: the build that
    /// also reaches this host's Cloud computers (design §5.3a). Applies to
    /// connections made after.
    pub fn set_cloud_service(&self, service: Option<Arc<dyn RpcService>>) {
        *self.cloud_service.lock().unwrap() = service;
    }

    pub fn audit(&self) -> &Audit {
        &self.audit
    }

    /// The listener's connection slots.
    pub fn slots(&self) -> &Slots {
        &self.slots
    }

    /// The account relay's connection slots.
    pub fn relay_slots(&self) -> &RelaySlots {
        &self.relay_slots
    }

    fn record(&self, entry: AuditEntry) {
        self.audit.record(entry);
    }

    // ---- pairing (local RPCs) ----

    /// Open a pairing offer advertising `addrs` (`host:port`), replacing any
    /// other. A request waiting on the old one is rejected.
    pub fn begin_pairing(&self, addrs: Vec<String>) -> Result<OfferTicket> {
        let mut state = self.state.lock().unwrap();
        let ticket = state.pairing.begin(
            &self.identity,
            &self.host_device_id,
            &self.host_name,
            addrs,
            unix_now(),
        )?;
        state.waiting = None;
        self.publish_pairing(&mut state);
        Ok(ticket)
    }

    /// Close the offer; a waiting request is rejected.
    pub fn cancel_pairing(&self) {
        let mut state = self.state.lock().unwrap();
        state.pairing.cancel();
        state.waiting = None;
        self.publish_pairing(&mut state);
    }

    pub fn watch_pairing(&self) -> watch::Receiver<PairingView> {
        self.pairing_tx.subscribe()
    }

    /// Approve the waiting request with `scopes`. A request made with the
    /// typed code needs `fingerprint_confirmed` (security review R-12).
    pub fn approve(
        &self,
        request_id: &str,
        scopes: Scopes,
        fingerprint_confirmed: bool,
    ) -> Result<PairedDevice> {
        let mut state = self.state.lock().unwrap();
        let state = &mut *state;
        // EC-1: the account lock decides who pairs on its keys.
        let now = unix_now();
        let follow = self.pairings_follow_directory.load(Ordering::Relaxed);
        let refused = self
            .lock_guard
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|guard| {
                state
                    .pairing
                    .pending(now)
                    .filter(|p| p.request_id == request_id)
                    .is_some_and(|p| guard.refuses(&p.client_key, follow))
            });
        if refused {
            let name = pending_name(state, request_id);
            let result = state.pairing.refuse_by_lock(request_id, now)?;
            tracing::warn!("remote: pairing refused, account lock doesn't approve that key");
            self.record(
                AuditEntry::event(now, "", Event::PairingRejected)
                    .with_detail(&format!("{} (account lock)", name.unwrap_or_default())),
            );
            answer(state, request_id, result);
            self.publish_pairing(state);
            return Err(PairingError::LockRefused.into());
        }
        let (device, result) = state.pairing.approve(
            request_id,
            scopes,
            fingerprint_confirmed,
            &mut state.store,
            unix_now(),
        )?;
        tracing::info!(device = %device.id, name = %device.name, ?scopes, "remote: device paired");
        self.record(
            AuditEntry::event(unix_now(), device.id.clone(), Event::Paired)
                .with_detail(&scope_names(scopes)),
        );
        answer(state, request_id, result);
        self.publish_pairing(state);
        self.publish_presence(state);
        Ok(device)
    }

    pub fn reject(&self, request_id: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let name = pending_name(&mut state, request_id);
        let result = state.pairing.reject(request_id, unix_now())?;
        self.record(
            AuditEntry::event(unix_now(), "", Event::PairingRejected)
                .with_detail(&name.unwrap_or_default()),
        );
        answer(&mut state, request_id, result);
        self.publish_pairing(&mut state);
        Ok(())
    }

    // ---- paired devices (local RPCs) ----

    pub fn devices(&self) -> Vec<DeviceRow> {
        let state = self.state.lock().unwrap();
        state
            .store
            .list()
            .iter()
            .map(|device| DeviceRow {
                fingerprint: device.fingerprint(),
                connections: connections(&state, &device.id),
                device: device.clone(),
            })
            .collect()
    }

    /// Rename and/or rescope a device. New scopes apply to its next call on
    /// every live connection. `None` for an unknown or revoked device.
    pub fn update_device(
        &self,
        id: &str,
        name: Option<&str>,
        scopes: Option<Scopes>,
    ) -> Result<Option<PairedDevice>> {
        let mut state = self.state.lock().unwrap();
        if state.store.get(id).is_none_or(|d| d.revoked) {
            return Ok(None);
        }
        if let Some(name) = name {
            let before = state.store.get(id).map(|d| d.name.clone());
            if !state.store.rename(id, name)? {
                return Err(PairingError::InvalidRequest("name").into());
            }
            let after = state.store.get(id).map(|d| d.name.clone());
            if after != before {
                self.record(
                    AuditEntry::event(unix_now(), id, Event::Renamed)
                        .with_detail(&after.unwrap_or_default()),
                );
            }
        }
        if let Some(scopes) = scopes {
            let before = state.store.get(id).map(|d| d.scopes);
            state.store.set_scopes(id, scopes)?;
            // A stream keeps the view it was opened on: one opened with
            // `cloud` carries the Cloud computers' rows, one opened without
            // never gains them. Granting or taking `cloud` closes the
            // device's connections, and it resumes into the view it now has.
            let cloud_changed =
                before.is_some_and(|b| b.contains(Scope::Cloud)) != scopes.contains(Scope::Cloud);
            for live in state.live.values_mut().filter(|l| l.device_id == id) {
                live.grant.set(scopes);
                if cloud_changed && let Some(kick) = live.kick.take() {
                    let _ = kick.send(Kick::Stop);
                }
            }
            if before != Some(scopes) {
                self.record(
                    AuditEntry::event(unix_now(), id, Event::AccessChanged)
                        .with_detail(&scope_names(scopes)),
                );
            }
        }
        self.publish_presence(&state);
        Ok(state.store.get(id).cloned())
    }

    /// Revoke a device: deny its calls at once, tell its connections and
    /// close them. False for an unknown or already revoked device.
    ///
    /// Fails closed: when saving the store fails, the device is still revoked
    /// in memory and its connections still close; the error says the revoke
    /// won't outlive a restart.
    pub fn revoke_device(&self, id: &str) -> Result<bool> {
        let mut state = self.state.lock().unwrap();
        let saved = state.store.revoke(id);
        if matches!(saved, Ok(false)) {
            return Ok(false);
        }
        for live in state.live.values_mut().filter(|l| l.device_id == id) {
            live.grant.revoke();
            if let Some(kick) = live.kick.take() {
                let _ = kick.send(Kick::Revoked);
            }
        }
        tracing::info!(device = %id, "remote: device revoked");
        self.record(AuditEntry::event(unix_now(), id, Event::Revoked));
        self.publish_presence(&state);
        saved
    }

    /// Mirror the account device directory into this host's devices
    /// (docs/design/one-connection-model.md §3): `entries` is the directory
    /// without this host's own entry. A device that the directory revoked, or
    /// that left it, loses its live sessions at once, as with
    /// [`Self::revoke_device`].
    ///
    /// Fails closed: when the store can't be saved, those devices are still
    /// refused and their sessions still close.
    pub fn sync_account_devices(&self, entries: &[AccountEntry]) -> Result<AccountSync> {
        let follow = self.pairings_follow_directory.load(Ordering::Relaxed);
        let mut state = self.state.lock().unwrap();
        let synced = state.store.sync_account_with(entries, unix_now(), follow);
        let closed: Vec<String> = match &synced {
            Ok(sync) => sync.closed().cloned().collect(),
            // Everything the store now refuses.
            Err(_) => state
                .live
                .values()
                .filter(|l| state.store.get(&l.device_id).is_none_or(|d| d.revoked))
                .map(|l| l.device_id.clone())
                .collect(),
        };
        for id in &closed {
            for live in state.live.values_mut().filter(|l| &l.device_id == id) {
                live.grant.revoke();
                if let Some(kick) = live.kick.take() {
                    let _ = kick.send(Kick::Revoked);
                }
            }
        }
        if let Ok(sync) = &synced {
            for id in &sync.added {
                tracing::info!(device = %id, "remote: account device added");
                self.record(
                    AuditEntry::event(unix_now(), id.clone(), Event::Paired).with_detail("account"),
                );
            }
            for id in sync.closed() {
                tracing::info!(device = %id, "remote: account device revoked");
                self.record(
                    AuditEntry::event(unix_now(), id.clone(), Event::Revoked)
                        .with_detail("account"),
                );
            }
        }
        self.publish_presence(&state);
        synced
    }

    /// Whether `id` is a device the account introduced to this host.
    /// The paired device `id`, revoked or not.
    pub fn device(&self, id: &str) -> Option<crate::PairedDevice> {
        self.state.lock().unwrap().store.get(id).cloned()
    }

    pub fn is_account_device(&self, id: &str) -> bool {
        self.state.lock().unwrap().store.is_account_device(id)
    }

    pub fn watch_presence(&self) -> watch::Receiver<Vec<Presence>> {
        self.presence_tx.subscribe()
    }

    /// Close every connection the listener took (it stopped). Devices stay
    /// paired and may reconnect. Relayed sessions don't depend on the
    /// listener and stay ([`Self::disconnect_relayed`]).
    pub fn disconnect_all(&self) {
        let mut state = self.state.lock().unwrap();
        state.epoch += 1;
        for live in state.live.values_mut().filter(|l| !l.relayed) {
            live.grant.revoke();
            if let Some(kick) = live.kick.take() {
                let _ = kick.send(Kick::Stop);
            }
        }
        state.pairing.cancel();
        state.waiting = None;
        self.publish_pairing(&mut state);
    }

    /// Close every connection that came through the account relay (this
    /// computer signed out, say). A relayed handshake in flight gets no
    /// session either. Devices stay paired.
    pub fn disconnect_relayed(&self) {
        let mut state = self.state.lock().unwrap();
        state.relay_epoch += 1;
        for live in state.live.values_mut().filter(|l| l.relayed) {
            live.grant.revoke();
            if let Some(kick) = live.kick.take() {
                let _ = kick.send(Kick::Stop);
            }
        }
    }

    // ---- connections ----

    pub(crate) fn is_blocked(&self, ip: IpAddr) -> bool {
        self.limiter
            .lock()
            .unwrap()
            .is_blocked(ip, tokio::time::Instant::now())
    }

    fn handshake_failed(&self, peer: SocketAddr, pairing: bool, err: &RemoteError) {
        tracing::info!(%peer, error = %err, "remote: handshake failed");
        if pairing {
            let mut state = self.state.lock().unwrap();
            state.pairing.handshake_failed();
            self.publish_pairing(&mut state);
        }
        let blocked = self
            .limiter
            .lock()
            .unwrap()
            .record_failure(peer.ip(), tokio::time::Instant::now());
        if blocked {
            tracing::warn!(peer = %peer.ip(), "remote: too many failed handshakes; blocking the address");
            // Only the block, not each failure: one entry per address per
            // block, and the audit caps entries without a device.
            self.record(
                AuditEntry::event(unix_now(), "", Event::Blocked)
                    .with_address(peer.ip())
                    .with_detail(err.to_string().as_str()),
            );
        }
    }

    /// Serve one accepted socket to the end. `slot` is its handshake slot
    /// ([`Slots::try_handshake`]); a resumed session moves to a session
    /// slot, and closes at once when there is none.
    pub async fn serve(
        self: Arc<Self>,
        stream: TcpStream,
        peer: SocketAddr,
        mut slot: HandshakeSlot,
    ) {
        let epoch = self.state.lock().unwrap().epoch;
        let mut pairing = false;
        let mut client = peer;
        let opened = tokio::time::timeout(
            self.limits.handshake,
            self.open_connection(stream, &mut pairing, &mut client, &mut slot),
        )
        .await
        .unwrap_or(Err(RemoteError::Timeout));
        // From here on the peer is the client a relay on this machine
        // forwarded for, when there is one (see `open_connection`).
        let peer = client;
        let route = Route::Address(peer);
        match opened {
            Ok(Opened::Pair {
                wire,
                session,
                offer,
                via,
                request,
            }) => {
                self.finish_pairing(wire, session, offer, via, request, peer)
                    .await;
                drop(slot);
            }
            Ok(Opened::Resume {
                mut wire,
                session,
                device,
                first,
            }) => match slot.into_session() {
                Ok(slot) => {
                    self.run_session(wire, session, device, first, route, epoch)
                        .await;
                    drop(slot);
                }
                Err(full) => {
                    tracing::warn!(%peer, device = %device.id, %full, "remote: refusing a session");
                    Wire::close(&mut wire).await;
                }
            },
            // Already blocked, or this client's slots are full: nothing more
            // to count.
            Err(RemoteError::Blocked | RemoteError::Busy) => {}
            // The connection died before it said anything this host could
            // judge (a reset, a close, a broken frame): no guess at a key or
            // a code was made, so nothing counts against the address. A
            // machine that was stopped and woken gets a burst of these at
            // once from its own paired devices' redials, and used to block
            // them for the whole lockout (a Cloud sandbox blocked its host,
            // 2026-12-09). A stalled client still times out and counts.
            Err(err @ (RemoteError::Io(_) | RemoteError::WebSocket(_) | RemoteError::Closed))
                if !pairing =>
            {
                tracing::info!(%peer, error = %err, "remote: a connection ended before its handshake");
            }
            Err(err) => self.handshake_failed(peer, pairing, &err),
        }
    }

    /// Serve one conn of the account relay's `dl` frames to the end
    /// (docs/design/one-connection-model.md §5.1): the same resume
    /// handshake and session as [`Self::serve`], under the device's scopes,
    /// whether or not the listener runs. Only a key in the paired-device
    /// store gets in; pairing isn't offered through the relay.
    ///
    /// Relayed conns hold [`RelaySlots`]: a handshake slot (at most two per
    /// device once its key is read), then a session slot. Failed handshakes
    /// aren't counted against an address: the relay has none to give.
    pub async fn serve_frames(self: Arc<Self>, frames: halterio_rpc::DlFrames) {
        let mut wire = FrameWire::host(frames);
        let mut slot = match self.relay_slots.try_handshake() {
            Ok(slot) => slot,
            Err(full) => {
                tracing::warn!(%full, "remote: refusing a relayed connection");
                wire.close().await;
                return;
            }
        };
        let epoch = self.state.lock().unwrap().relay_epoch;
        let opened = tokio::time::timeout(
            self.limits.handshake,
            self.open_link(wire, &mut false, SlotRef::Relay(&mut slot)),
        )
        .await
        .unwrap_or(Err(RemoteError::Timeout));
        match opened {
            Ok(Opened::Resume {
                mut wire,
                session,
                device,
                first,
            }) => match slot.into_session() {
                Ok(slot) => {
                    self.run_session(wire, session, device, first, Route::Relay, epoch)
                        .await;
                    drop(slot);
                }
                Err(full) => {
                    tracing::warn!(device = %device.id, %full, "remote: refusing a relayed session");
                    wire.close().await;
                }
            },
            Ok(Opened::Pair { mut wire, .. }) => wire.close().await,
            Err(err) => tracing::info!(error = %err, "remote: relayed handshake failed"),
        }
    }

    /// `client` comes in as the socket's peer. A connection from loopback
    /// that names the client it forwards for (`X-Forwarded-For`, as an HTTPS
    /// relay on this machine does, such as a Cloud computer's public URL)
    /// becomes that client, so failed handshakes, blocks and slots count
    /// against each client rather than against the relay that carries them
    /// all (D-04). Only loopback is believed, since anyone else could name
    /// any address, and only the hop the relay itself appended
    /// ([`forwarded_for`]): what the client sent ahead of it is the client's
    /// own word.
    async fn open_connection(
        &self,
        stream: TcpStream,
        pairing: &mut bool,
        client: &mut SocketAddr,
        slot: &mut HandshakeSlot,
    ) -> Result<Opened<Ws>> {
        let mut forwarded = None;
        let hops = self.proxy_hops.load(Ordering::Relaxed);
        #[allow(clippy::result_large_err)] // tungstenite's callback signature
        let only_link = |req: &Request, resp: Response| {
            forwarded = forwarded_for(req, hops);
            if req.uri().path() == link::LINK_PATH {
                Ok(resp)
            } else {
                let mut err = ErrorResponse::new(None);
                *err.status_mut() = StatusCode::NOT_FOUND;
                Err(err)
            }
        };
        let accepted = tokio_tungstenite::accept_hdr_async_with_config(
            stream,
            only_link,
            Some(link::ws_config()),
        )
        .await;
        // The listener let loopback through unchecked; check whoever it is
        // now that the request is read.
        if client.ip().is_loopback() {
            if let Some(ip) = forwarded {
                *client = SocketAddr::new(ip, client.port());
            }
            if self.is_blocked(client.ip()) {
                return Err(RemoteError::Blocked);
            }
            // The listener took this one's slot under no address.
            if let Err(full) = slot.rekey(client.ip()) {
                tracing::warn!(peer = %client.ip(), %full, "remote: refusing a forwarded connection");
                return Err(RemoteError::Busy);
            }
        }
        let ws = accepted.map_err(|err| RemoteError::WebSocket(err.to_string()))?;
        self.open_link(ws, pairing, SlotRef::Listener(slot)).await
    }

    /// The prelude and the handshake, over either wire. `slot` is the
    /// connection's handshake slot: through the relay, pairing is refused;
    /// either way the device claims its share of the slots as soon as its
    /// key is read.
    async fn open_link<W: Wire>(
        &self,
        mut wire: W,
        pairing: &mut bool,
        mut slot: SlotRef<'_>,
    ) -> Result<Opened<W>> {
        let text = match wire.next().await? {
            WireMessage::Text(text) => text,
            WireMessage::Binary(_) => {
                return Err(RemoteError::Prelude("expected a text prelude".into()));
            }
        };
        let prelude = Prelude::decode(&text)?;
        let prologue = text.as_bytes();
        match (prelude.mode, prelude.via) {
            (Mode::Pair, Some(_)) if matches!(slot, SlotRef::Relay(_)) => Err(
                RemoteError::Prelude("pairing isn't offered through the relay".into()),
            ),
            (Mode::Pair, Some(via)) => {
                *pairing = true;
                let key = self.state.lock().unwrap().pairing.psk(via, unix_now())?;
                let handshake = Handshake::pair_host(&self.identity, prologue, &key.psk)?;
                let mut session = link::handshake(&mut wire, handshake, |_| Ok(())).await?;
                // Past the handshake the client proved the secret; what
                // follows isn't a failed guess.
                *pairing = false;
                let envelope = link::next_envelope(&mut wire, &mut session).await?;
                let request: PairRequest = serde_json::from_slice(&envelope)?;
                Ok(Opened::Pair {
                    wire,
                    session,
                    offer: key.offer,
                    via,
                    request,
                })
            }
            (Mode::Resume, None) => {
                let handshake = Handshake::resume_host(&self.identity, prologue)?;
                let mut device = None;
                let mut session = link::handshake(&mut wire, handshake, |handshake| {
                    if device.is_none()
                        && let Some(key) = handshake.remote_static()
                    {
                        let known = {
                            let state = self.state.lock().unwrap();
                            state
                                .store
                                .authorize(&key)
                                .cloned()
                                .ok_or(RemoteError::UnknownDevice)?
                        };
                        slot.claim(&known.id).map_err(|_| {
                            RemoteError::Frame("too many handshakes from this device")
                        })?;
                        device = Some(known);
                    }
                    Ok(())
                })
                .await?;
                let device = device.ok_or(RemoteError::UnknownDevice)?;
                // IK's first message can be replayed, and a replay finishes
                // the handshake on this end. Only the real client can encrypt
                // anything after it, so the session starts with its first
                // transport message (the dialer's first keepalive goes out
                // at once).
                let first = link::next_envelope(&mut wire, &mut session).await?;
                Ok(Opened::Resume {
                    wire,
                    session,
                    device,
                    first,
                })
            }
            _ => Err(RemoteError::Prelude("mode and via disagree".into())),
        }
    }

    async fn finish_pairing(
        &self,
        mut ws: Ws,
        mut session: Session,
        offer: u64,
        via: Via,
        request: PairRequest,
        peer: SocketAddr,
    ) {
        let client_key = *session.remote_static();
        let submitted = {
            let mut state = self.state.lock().unwrap();
            let submitted = state
                .pairing
                .submit(offer, via, client_key, request, unix_now());
            let waiting = submitted.as_ref().ok().map(|pending| {
                let (answer, answered) = oneshot::channel();
                state.waiting = Some(Waiting {
                    request_id: pending.request_id.clone(),
                    answer,
                });
                (pending.clone(), answered)
            });
            self.publish_pairing(&mut state);
            submitted.map(|_| waiting.expect("set above"))
        };
        let result = match submitted {
            Err(err) => {
                tracing::info!(%peer, error = %err, "remote: pairing request refused");
                match err {
                    PairingError::NoOffer | PairingError::Expired => PairResult::Expired,
                    _ => PairResult::Rejected { reason: None },
                }
            }
            Ok((pending, answered)) => {
                tracing::info!(%peer, name = %pending.name, "remote: pairing request waiting for approval");
                let wait = Duration::from_secs(pending.expires_at.saturating_sub(unix_now()));
                tokio::select! {
                    answer = answered => answer.unwrap_or(PairResult::Rejected { reason: None }),
                    _ = tokio::time::sleep(wait) => {
                        self.drop_request(&pending.request_id);
                        PairResult::Expired
                    }
                    // The client gave up: burn the offer rather than pair a
                    // device that never learns it was approved.
                    _ = Wire::next(&mut ws) => {
                        self.drop_request(&pending.request_id);
                        return;
                    }
                }
            }
        };
        let envelope = serde_json::to_vec(&result).expect("results serialize");
        if let Err(err) = link::send_envelope(&mut ws, &mut session, &envelope).await {
            tracing::info!(%peer, error = %err, "remote: sending the pairing result failed");
        }
        Wire::close(&mut ws).await;
    }

    /// The request timed out or its client left: burn the offer.
    fn drop_request(&self, request_id: &str) {
        let mut state = self.state.lock().unwrap();
        let name = pending_name(&mut state, request_id);
        if state.pairing.reject(request_id, unix_now()).is_ok() {
            self.record(
                AuditEntry::event(unix_now(), "", Event::PairingAbandoned)
                    .with_detail(&name.unwrap_or_default()),
            );
        }
        if state
            .waiting
            .as_ref()
            .is_some_and(|w| w.request_id == request_id)
        {
            state.waiting = None;
        }
        self.publish_pairing(&mut state);
    }

    /// Register a session for `device` once its handshake finished. The
    /// device was authorized when the handshake read its key, but the lock was
    /// released since: refuse it if it was revoked or the listener stopped
    /// (`epoch` moved) in between, and start from its current scopes.
    ///
    /// A device already at [`MAX_SESSIONS_PER_DEVICE`] loses its oldest
    /// session (security review R-11): a phone that changed networks
    /// reconnects before its old sessions time out, and a device can't hold
    /// more than its share.
    fn admit(
        &self,
        device: &PairedDevice,
        route: Route,
        epoch: u64,
    ) -> Option<(u64, Grant, oneshot::Receiver<Kick>)> {
        let mut state = self.state.lock().unwrap();
        let current = if route.is_relay() {
            state.relay_epoch
        } else {
            state.epoch
        };
        if current != epoch {
            return None;
        }
        let scopes = state
            .store
            .authorize(&device.public_key)
            .filter(|current| current.id == device.id)?
            .scopes;
        let mut open: Vec<u64> = state
            .live
            .iter()
            .filter(|(_, l)| l.device_id == device.id && l.kick.is_some())
            .map(|(conn, _)| *conn)
            .collect();
        open.sort_unstable();
        let excess = (open.len() + 1).saturating_sub(MAX_SESSIONS_PER_DEVICE);
        for conn in &open[..excess] {
            let live = state.live.get_mut(conn).expect("listed above");
            live.grant.revoke();
            if let Some(kick) = live.kick.take() {
                let _ = kick.send(Kick::Stop);
            }
            tracing::info!(device = %device.id, conn, "remote: closing the device's oldest session");
        }
        let conn = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let grant = Grant::new(scopes);
        let (kick, kicked) = oneshot::channel();
        if let Err(err) = state.store.touch(&device.id, unix_now()) {
            tracing::warn!(error = %err, "remote: recording last seen failed");
        }
        state.live.insert(
            conn,
            Live {
                device_id: device.id.clone(),
                grant: grant.clone(),
                kick: Some(kick),
                relayed: route.is_relay(),
            },
        );
        self.record(with_route(
            AuditEntry::event(unix_now(), device.id.clone(), Event::Connected),
            route,
        ));
        self.publish_presence(&state);
        Some((conn, grant, kicked))
    }

    async fn run_session(
        &self,
        mut ws: impl Wire,
        session: Session,
        device: PairedDevice,
        first: Vec<u8>,
        peer: Route,
        epoch: u64,
    ) {
        let Some((conn, grant, kicked)) = self.admit(&device, peer, epoch) else {
            tracing::info!(%peer, device = %device.id, "remote: device revoked or listener stopped during the handshake");
            ws.close().await;
            return;
        };
        tracing::info!(%peer, device = %device.id, name = %device.name, "remote: device connected");

        let service = ScopedService::new(
            self.service.clone(),
            self.host_device_id.clone(),
            device.id.clone(),
            grant,
        )
        .with_relay(self.relay.lock().unwrap().clone())
        .with_cloud(self.cloud_service.lock().unwrap().clone())
        .with_audit(self.audit.clone())
        .over_account_relay(peer.is_relay());
        let (out_tx, out_rx) = mpsc::channel::<String>(256);
        let (in_tx, in_rx) = mpsc::channel::<String>(256);
        let server = tokio::spawn(halterio_rpc::serve_connection_as(
            halterio_rpc::Caller::DirectLink {
                device_id: device.id.clone(),
            },
            Arc::new(service),
            out_tx,
            in_rx,
        ));
        let end = link::pump(
            ws,
            session,
            Some(first),
            out_rx,
            in_tx,
            Side::Host { kick: kicked },
            self.limits.lease,
        )
        .await;
        // `in_tx` is gone, so the server returns and aborts its calls.
        let _ = server.await;

        let mut state = self.state.lock().unwrap();
        state.live.remove(&conn);
        if let Err(err) = state.store.touch(&device.id, unix_now()) {
            tracing::warn!(error = %err, "remote: recording last seen failed");
        }
        self.publish_presence(&state);
        self.record(with_route(
            AuditEntry::event(unix_now(), device.id.clone(), Event::Disconnected),
            peer,
        ));
        tracing::info!(%peer, device = %device.id, ?end, "remote: device disconnected");
    }

    fn publish_pairing(&self, state: &mut State) {
        let pending = state.pairing.pending(unix_now()).cloned();
        self.pairing_tx.send_if_modified(|view| {
            let changed = view.pending != pending;
            view.pending = pending;
            changed
        });
    }

    fn publish_presence(&self, state: &State) {
        let mut rows: Vec<Presence> = state
            .store
            .list()
            .iter()
            .filter(|d| !d.revoked)
            .map(|d| Presence {
                device_id: d.id.clone(),
                name: d.name.clone(),
                platform: d.platform.clone(),
                connections: connections(state, &d.id),
                last_seen_at: d.last_seen_at,
            })
            .collect();
        // Connected first, then most recently seen.
        rows.sort_by(|a, b| {
            (b.connections > 0, b.last_seen_at).cmp(&(a.connections > 0, a.last_seen_at))
        });
        self.presence_tx.send_if_modified(|current| {
            let changed = *current != rows;
            *current = rows;
            changed
        });
    }
}

type Ws = tokio_tungstenite::WebSocketStream<TcpStream>;

/// The client a relay on this machine forwards for: the `hops`-th address
/// from the end of the request's `X-Forwarded-For`, the one the outermost
/// of the `hops` relays appended (D-04). Every relay appends the address it
/// was reached from, so anything before that is what the client itself sent
/// and may be made up. `None` with no header, `hops == 0`, fewer entries
/// than relays, or an entry that isn't an address: the connection then
/// counts as the relay's own.
fn forwarded_for(req: &Request, hops: usize) -> Option<IpAddr> {
    if hops == 0 {
        return None;
    }
    // Several headers are one list, in order (RFC 9110 §5.3).
    let mut entries = Vec::new();
    for value in req.headers().get_all("x-forwarded-for") {
        entries.extend(value.to_str().ok()?.split(',').map(str::trim));
    }
    let entry = *entries
        .len()
        .checked_sub(hops)
        .and_then(|i| entries.get(i))?;
    entry
        .parse::<IpAddr>()
        .ok()
        .or_else(|| entry.parse::<SocketAddr>().ok().map(|addr| addr.ip()))
}

/// A connection's handshake slot, from the listener or the relay.
enum SlotRef<'a> {
    Listener(&'a mut HandshakeSlot),
    Relay(&'a mut RelayHandshakeSlot),
}

impl SlotRef<'_> {
    fn claim(&mut self, device_id: &str) -> std::result::Result<(), crate::slots::Full> {
        match self {
            SlotRef::Listener(slot) => slot.claim(device_id),
            SlotRef::Relay(slot) => slot.claim(device_id),
        }
    }
}

enum Opened<W> {
    Pair {
        wire: W,
        session: Session,
        /// The offer whose PSK keyed the handshake.
        offer: u64,
        via: Via,
        request: PairRequest,
    },
    Resume {
        wire: W,
        session: Session,
        device: PairedDevice,
        /// The client's first envelope, which proved it is live.
        first: Vec<u8>,
    },
}

/// The name the waiting request `request_id` asked under.
fn pending_name(state: &mut State, request_id: &str) -> Option<String> {
    state
        .pairing
        .pending(unix_now())
        .filter(|p| p.request_id == request_id)
        .map(|p| p.name.clone())
}

/// "observe, drive, review".
fn scope_names(scopes: Scopes) -> String {
    scopes
        .iter()
        .map(|s| s.name())
        .collect::<Vec<_>>()
        .join(", ")
}

fn connections(state: &State, device_id: &str) -> usize {
    state
        .live
        .values()
        .filter(|l| l.device_id == device_id)
        .count()
}

/// Hand `result` to the connection waiting on `request_id`.
fn answer(state: &mut State, request_id: &str, result: PairResult) {
    if let Some(waiting) = state.waiting.take() {
        if waiting.request_id == request_id {
            let _ = waiting.answer.send(result);
        } else {
            state.waiting = Some(waiting);
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use halterio_rpc::{RpcError, RpcReply};

    use super::*;
    use crate::store::NewDevice;

    fn forwarded(values: &[&str], hops: usize) -> Option<IpAddr> {
        let mut request = Request::builder().uri("/link");
        for value in values {
            request = request.header("x-forwarded-for", *value);
        }
        forwarded_for(&request.body(()).unwrap(), hops)
    }

    #[test]
    fn only_the_hops_the_relays_appended_are_believed() {
        let ip = |text: &str| Some(text.parse::<IpAddr>().unwrap());
        // One relay (Boat's): the last entry, whatever the client sent.
        assert_eq!(forwarded(&["203.0.113.5"], 1), ip("203.0.113.5"));
        assert_eq!(
            forwarded(&["10.0.0.1, 198.51.100.77, 203.0.113.5"], 1),
            ip("203.0.113.5")
        );
        // Several headers are one list.
        assert_eq!(
            forwarded(&["10.0.0.1", "203.0.113.5"], 1),
            ip("203.0.113.5")
        );
        // Two relays: the one the outer relay appended.
        assert_eq!(
            forwarded(&["10.0.0.1, 203.0.113.5, 172.16.0.2"], 2),
            ip("203.0.113.5")
        );
        // Fewer entries than relays, none believed, or a made-up entry.
        assert_eq!(forwarded(&["203.0.113.5"], 2), None);
        assert_eq!(forwarded(&["203.0.113.5"], 0), None);
        assert_eq!(forwarded(&[], 1), None);
        assert_eq!(forwarded(&["203.0.113.5, unknown"], 1), None);
        // With a port, either family.
        assert_eq!(forwarded(&["203.0.113.5:4433"], 1), ip("203.0.113.5"));
        assert_eq!(forwarded(&["[2001:db8::7]:4433"], 1), ip("2001:db8::7"));
        assert_eq!(forwarded(&["2001:db8::7"], 1), ip("2001:db8::7"));
    }

    struct Nothing;

    #[async_trait]
    impl RpcService for Nothing {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(serde_json::Value::Null))
        }
    }

    /// A host with one paired phone, as its handshake authorized it.
    fn host_with_phone() -> (Arc<RemoteHost>, PairedDevice, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedDevices::load(dir.path()).unwrap();
        let phone = store
            .add(
                NewDevice {
                    name: "Phone".into(),
                    platform: "ios".into(),
                    public_key: [7; KEY_LEN],
                    scopes: Scopes::phone(),
                },
                1,
            )
            .unwrap();
        let host = RemoteHost::new(
            Identity::generate().unwrap(),
            store,
            Arc::new(Audit::in_memory()),
            "host-1".into(),
            "Desk".into(),
            Arc::new(Nothing),
            HandshakeLimits::default(),
        );
        (host, phone, dir)
    }

    fn epoch(host: &RemoteHost) -> u64 {
        host.state.lock().unwrap().epoch
    }

    const PEER: Route = Route::Address(SocketAddr::new(
        IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 9)),
        5000,
    ));

    /// Security review R-11: a device's fifth session closes its oldest, so
    /// it never holds more than its share, and reconnecting still works.
    #[test]
    fn a_device_keeps_at_most_four_sessions() {
        let (host, phone, _dir) = host_with_phone();
        let mut sessions: Vec<_> = (0..MAX_SESSIONS_PER_DEVICE)
            .map(|_| host.admit(&phone, PEER, epoch(&host)).unwrap())
            .collect();
        assert!(
            sessions
                .iter_mut()
                .all(|(_, _, kicked)| kicked.try_recv().is_err())
        );
        let (_, newest, _) = host.admit(&phone, PEER, epoch(&host)).unwrap();
        let (_, oldest, kicked) = &mut sessions[0];
        assert_eq!(kicked.try_recv(), Ok(Kick::Stop));
        assert_eq!(oldest.scopes(), Scopes::NONE);
        assert_eq!(newest.scopes(), Scopes::phone());
        for (_, grant, kicked) in &mut sessions[1..] {
            assert!(kicked.try_recv().is_err());
            assert_eq!(grant.scopes(), Scopes::phone());
        }
        // The kicked one is still leaving; the next admit closes the next oldest.
        host.admit(&phone, PEER, epoch(&host)).unwrap();
        assert_eq!(sessions[1].2.try_recv(), Ok(Kick::Stop));
        assert!(sessions[2].2.try_recv().is_err());
    }

    /// Security review R-13: pairing outcomes, connections, access changes
    /// and revokes are in the audit, next to the calls.
    #[test]
    fn device_lifecycle_events_are_audited() {
        let (host, phone, _dir) = host_with_phone();
        host.admit(&phone, PEER, epoch(&host)).unwrap();
        host.update_device(
            &phone.id,
            Some("Work phone"),
            Some(Scopes::NONE.with(crate::Scope::Observe)),
        )
        .unwrap();
        // Unchanged values aren't events.
        host.update_device(
            &phone.id,
            Some("Work phone"),
            Some(Scopes::NONE.with(crate::Scope::Observe)),
        )
        .unwrap();
        host.revoke_device(&phone.id).unwrap();
        let events: Vec<_> = host
            .audit()
            .list(Some(&phone.id))
            .into_iter()
            .rev()
            .map(|e| (e.event.unwrap(), e.address, e.detail))
            .collect();
        assert_eq!(
            events,
            [
                (Event::Connected, Some("192.168.1.9".to_string()), None),
                (Event::Renamed, None, Some("Work phone".to_string())),
                (Event::AccessChanged, None, Some("observe".to_string())),
                (Event::Revoked, None, None),
            ]
        );
    }

    #[test]
    fn a_blocked_address_is_audited_once() {
        let (host, _phone, _dir) = host_with_phone();
        let peer = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::new(10, 0, 0, 7)), 5000);
        for _ in 0..crate::listener::MAX_FAILURES {
            host.handshake_failed(peer, false, &RemoteError::UnknownDevice);
        }
        let entries = host.audit().list(None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].event, Some(Event::Blocked));
        assert_eq!(entries[0].address.as_deref(), Some("10.0.0.7"));
        assert!(entries[0].is_anonymous());
    }

    /// Security review 2026-10-28, R-01: revoking a device between its
    /// handshake reading the key and the session starting must still win.
    #[test]
    fn a_device_revoked_during_its_handshake_gets_no_session() {
        let (host, phone, _dir) = host_with_phone();
        let started = epoch(&host);
        assert!(host.revoke_device(&phone.id).unwrap());
        assert!(host.admit(&phone, PEER, started).is_none());
        assert_eq!(host.devices()[0].connections, 0);
    }

    /// R-01: the session starts from the scopes the device has now, not the
    /// ones it had when the handshake looked it up.
    #[test]
    fn a_session_starts_from_the_current_scopes() {
        let (host, phone, _dir) = host_with_phone();
        let started = epoch(&host);
        host.update_device(
            &phone.id,
            None,
            Some(Scopes::NONE.with(crate::Scope::Observe)),
        )
        .unwrap();
        let (_, grant, _) = host.admit(&phone, PEER, started).unwrap();
        assert_eq!(grant.scopes(), Scopes::NONE.with(crate::Scope::Observe));
        assert_eq!(host.devices()[0].connections, 1);
    }

    /// Granting or taking `cloud` closes the device's connections (their
    /// streams keep the view they were opened on, with or without Cloud
    /// computers' rows); changing anything else keeps them open.
    #[test]
    fn granting_or_losing_cloud_closes_the_device_s_connections() {
        let (host, phone, _dir) = host_with_phone();
        let (_, grant, mut kicked) = host.admit(&phone, PEER, epoch(&host)).unwrap();
        host.update_device(
            &phone.id,
            None,
            Some(Scopes::phone().with(crate::Scope::Terminal)),
        )
        .unwrap();
        assert!(kicked.try_recv().is_err());
        let cloud = Scopes::phone().with(crate::Scope::Cloud);
        host.update_device(&phone.id, None, Some(cloud)).unwrap();
        assert_eq!(grant.scopes(), cloud);
        assert_eq!(kicked.try_recv(), Ok(Kick::Stop));

        let (_, grant, mut kicked) = host.admit(&phone, PEER, epoch(&host)).unwrap();
        host.update_device(&phone.id, None, Some(cloud.with(crate::Scope::Terminal)))
            .unwrap();
        assert!(kicked.try_recv().is_err());
        host.update_device(&phone.id, None, Some(Scopes::phone()))
            .unwrap();
        assert_eq!(grant.scopes(), Scopes::phone());
        assert_eq!(kicked.try_recv(), Ok(Kick::Stop));
    }

    /// Security review 2026-10-28, R-02: turning remote access off while a
    /// handshake is in flight leaves no session behind.
    #[test]
    fn a_handshake_that_outlives_the_listener_gets_no_session() {
        let (host, phone, _dir) = host_with_phone();
        let started = epoch(&host);
        host.disconnect_all();
        assert!(host.admit(&phone, PEER, started).is_none());
        // A handshake that starts after the restart is fine.
        assert!(host.admit(&phone, PEER, epoch(&host)).is_some());
    }

    fn relay_epoch(host: &RemoteHost) -> u64 {
        host.state.lock().unwrap().relay_epoch
    }

    /// R-01 through the relay: a device revoked (or dropped from the
    /// account) while its relayed handshake runs gets no session.
    #[test]
    fn a_device_revoked_during_its_relayed_handshake_gets_no_session() {
        let (host, phone, _dir) = host_with_phone();
        let started = relay_epoch(&host);
        assert!(host.revoke_device(&phone.id).unwrap());
        assert!(host.admit(&phone, Route::Relay, started).is_none());
        assert_eq!(host.devices()[0].connections, 0);
    }

    /// R-02 for the relay: relayed sessions have their own epoch. Stopping
    /// the listener leaves them (and their handshakes) alone; leaving the
    /// relay closes them and refuses a handshake that started before.
    #[test]
    fn the_relay_and_the_listener_have_their_own_epochs() {
        let (host, phone, _dir) = host_with_phone();
        let relay_started = relay_epoch(&host);
        let (_, relayed, mut relayed_kick) =
            host.admit(&phone, Route::Relay, relay_started).unwrap();
        let (_, direct, mut direct_kick) = host.admit(&phone, PEER, epoch(&host)).unwrap();
        host.disconnect_all();
        assert_eq!(direct_kick.try_recv(), Ok(Kick::Stop));
        assert_eq!(direct.scopes(), Scopes::NONE);
        assert!(relayed_kick.try_recv().is_err());
        assert_eq!(relayed.scopes(), Scopes::phone());
        assert!(host.admit(&phone, Route::Relay, relay_started).is_some());

        host.disconnect_relayed();
        assert_eq!(relayed_kick.try_recv(), Ok(Kick::Stop));
        assert_eq!(relayed.scopes(), Scopes::NONE);
        assert!(host.admit(&phone, Route::Relay, relay_started).is_none());
        assert!(
            host.admit(&phone, Route::Relay, relay_epoch(&host))
                .is_some()
        );
    }

    /// A relayed session is audited as the relay's, with no address.
    #[test]
    fn a_relayed_session_is_audited_without_an_address() {
        let (host, phone, _dir) = host_with_phone();
        host.admit(&phone, Route::Relay, relay_epoch(&host))
            .unwrap();
        let entry = &host.audit().list(Some(&phone.id))[0];
        assert_eq!(entry.event, Some(Event::Connected));
        assert_eq!(entry.address, None);
        assert_eq!(entry.detail.as_deref(), Some("relay"));
    }

    /// Security review 2026-10-28, R-05: a revoke that can't be saved still
    /// cuts the device off now, and says it failed.
    #[test]
    fn a_revoke_that_cant_be_saved_still_closes_the_device() {
        let (host, phone, dir) = host_with_phone();
        let (_, grant, mut kicked) = host.admit(&phone, PEER, epoch(&host)).unwrap();
        crate::store::tests::break_saving(dir.path());
        assert!(host.revoke_device(&phone.id).is_err());
        assert_eq!(grant.scopes(), Scopes::NONE);
        assert_eq!(kicked.try_recv(), Ok(Kick::Revoked));
        assert!(host.admit(&phone, PEER, epoch(&host)).is_none());
    }
}
