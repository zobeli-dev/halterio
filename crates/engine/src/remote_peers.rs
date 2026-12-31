//! Direct Link controller (docs/design/remote-control.md §3 `remote_peers.rs`,
//! RC3): the hosts this engine paired with, kept connected, and shown to its
//! own clients as devices.
//!
//! Each paired host gets a task that resumes the link (trying its addresses
//! in order), then follows the host's own `WatchDevices`, `WatchSpaces`,
//! `WatchChats` and `WatchSessions`. The rows the host owns become the
//! [`Overlay`], which the IPC service merges into its views, so the sidebar,
//! the project picker and MCP's `mesh` see the host like an account device.
//! Calls addressed to the host (`targetDeviceId`, and `Mutate` ops on its rows)
//! go over the link ([`RemotePeers::client`]); the host's scope policy decides
//! what they may do.
//!
//! While there is a host to reach or someone is looking, the engine also
//! browses mDNS ([`halterio_remote::discovery`]). An advertised address for a
//! paired host is tried after the known ones and wakes a host that is offline;
//! it is only kept once a link through it works, since anyone on the network
//! can advertise any id. `WatchNearbyHosts` lists what is advertised, for the
//! Connect form and `halterio remote connect`.
//!
//! Every method here is local only, like the host's: refused over the relay
//! ([`crate::remote_host::refuse_over_relay`]) and over Direct Link (policy).
//!
//! Relayed devices (docs/design/wsl.md §2.9): a host this engine marks with
//! [`RemotePeers::set_relayed`] (a WSL distro, which pairs over loopback and
//! can't be reached from anywhere else) is passed on to this engine's own
//! paired devices. Its rows are published apart ([`PeerView::relayed`]),
//! with [`capabilities::RELAYED_DEVICE`] on its device row. On the other
//! side, a controller keeps the relayed devices a host lists with the host's
//! own rows, and sends their calls over that host's link with their own
//! `targetDeviceId`. Relaying is one hop: only hosts this engine paired with
//! itself are passed on, never devices another host relays for it.
//!
//! A relayed device is known by the host that lists it (security review
//! 2026-11-26, D-02): its id may never be this engine's, a paired host's or an
//! account device's, and an id two hosts both list belongs to neither, so no
//! call goes to whichever host happens to come first. Its chats and projects
//! are routed only while that holds ([`RemotePeers::reaches`],
//! [`RemotePeers::chat_host`]).
//!
//! Cloud computers (docs/design/remote-control.md §5.3a): the paired hosts
//! this engine paired with through its account's Cloud pairing
//! ([`RemotePeers::add_cloud_host`], marked in their `KnownHost`) are relayed
//! only to paired devices that hold `cloud`, through a view of their own
//! ([`PeerView::relayed_cloud`]). The edge's `CloudComputers` list never makes
//! a host one (D-03): it repeats the device id each box reported itself.
//! Their device rows carry [`capabilities::RELAYED_DEVICE`] and
//! [`capabilities::CLOUD_COMPUTER`].

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use futures::StreamExt;
use halterio_proto::{Chat, Device, EngineInfo, Session, Space, capabilities};
use halterio_remote::{
    Browser, Identity, KnownHost, LinkEnd, NearbyHost, Offer, PairRequest, PairedHosts,
    PairingClient, PairingCode, RemoteError, Scopes, client,
};
use halterio_rpc::{RpcClient, RpcError, RpcReply, RpcSubscription, methods, parse_params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Notify, mpsc, watch};

/// First retry after a link drops or a dial fails; doubles up to [`MAX_BACKOFF`].
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A host that closed the handshake (it no longer knows this key, or rate
/// limits this address) is asked again rarely.
const REFUSED_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// How often a connected host's device row is marked seen; well inside the
/// sidebar's 70-second online window.
const SEEN_TICK: Duration = Duration::from_secs(20);
/// An advert wakes one host at most this often, so a chatty (or hostile)
/// network can't turn into a dial loop.
const NEARBY_WAKE_EVERY: Duration = Duration::from_secs(5);

/// Rows from every paired host, merged into the IPC service's views.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
    pub devices: Vec<Device>,
    pub spaces: Vec<Space>,
    pub chats: Vec<Chat>,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerState {
    Connecting,
    Connected,
    /// Nothing answered; retrying.
    Offline,
    /// The host closed the handshake: it no longer knows this computer, or
    /// is rate limiting it.
    Refused,
    /// The host revoked this computer. Not dialed again.
    Revoked,
}

/// One paired host, for Settings and `halterio remote hosts`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub fingerprint: String,
    pub addresses: Vec<String>,
    pub scopes: Scopes,
    pub paired_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<u64>,
    pub state: PeerState,
    /// The address of the live connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A host advertised on the local network, for the Connect form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyView {
    #[serde(flatten)]
    pub host: NearbyHost,
    /// This computer already paired with it.
    pub paired: bool,
}

pub struct RemotePeers {
    data_dir: PathBuf,
    device_id: String,
    state: Mutex<State>,
    hosts_tx: watch::Sender<Vec<HostView>>,
    overlay_tx: watch::Sender<Arc<Overlay>>,
    /// The rows of the hosts in [`State::relayed`], for this engine's own
    /// paired devices.
    relayed_tx: watch::Sender<Arc<Overlay>>,
    /// [`Self::relayed_tx`] plus the Cloud computers' own rows, for paired
    /// devices that hold `cloud`.
    relayed_cloud_tx: watch::Sender<Arc<Overlay>>,
    nearby_tx: watch::Sender<Vec<NearbyView>>,
}

struct State {
    /// Hosts whose rows and calls this engine passes on to its own paired
    /// devices ([`RemotePeers::set_relayed`]).
    relayed: HashSet<String>,
    /// The device ids of the account's Cloud computers, as the edge last
    /// listed them ([`RemotePeers::set_cloud_computers`]). Never makes a host
    /// a Cloud computer (that is its `KnownHost` mark, D-03); it marks hosts
    /// paired before the mark existed, with [`State::directory_cloud`].
    cloud_computers: HashSet<String>,
    /// The account directory's Cloud computer entries, by device id, with the
    /// key the edge pinned when each was created
    /// ([`RemotePeers::set_directory_cloud_computers`]).
    directory_cloud: HashMap<String, [u8; halterio_remote::KEY_LEN]>,
    /// The account device directory's keys, by device id (this engine's own
    /// entry included; `account_devices.rs`). A paired host or a relayed row
    /// may never take one of these ids with another key (D-02).
    account_keys: HashMap<String, [u8; halterio_remote::KEY_LEN]>,
    /// The file failed to load: say so, and don't overwrite it.
    store: Result<PairedHosts, String>,
    peers: HashMap<String, Peer>,
    started: bool,
    /// Browsing mDNS, with the task that follows it.
    browse: Option<(Browser, tokio::task::JoinHandle<()>)>,
    /// What the browser saw last.
    nearby: Vec<NearbyHost>,
    /// Open `WatchNearbyHosts` streams; browsing runs while there are any.
    nearby_watchers: usize,
    /// Chats this engine just placed on a host (a Cloud chat on a Cloud
    /// computer), by chat id: routed there before the host's rows show
    /// them, so a delete right after placement isn't lost
    /// ([`RemotePeers::note_placed`]).
    placed: HashMap<String, (String, std::time::Instant)>,
}

/// How long a placement is remembered: the host's rows show the chat long
/// before.
const PLACED_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 60);

struct Peer {
    task: Option<tokio::task::JoinHandle<()>>,
    wake: Arc<Notify>,
    state: PeerState,
    address: Option<String>,
    error: Option<String>,
    client: Option<Arc<RpcClient>>,
    rows: Rows,
}

impl Peer {
    fn new() -> Peer {
        Peer {
            task: None,
            wake: Arc::new(Notify::new()),
            state: PeerState::Connecting,
            address: None,
            error: None,
            client: None,
            rows: Rows::default(),
        }
    }
}

/// What one host showed last; kept while it is offline so its sessions stay
/// in the sidebar, like an account device's.
///
/// `spaces`, `chats` and `sessions` are what the host sent; `publish` picks
/// the ones that are its own or its relayed devices' ([`relayed_host`]),
/// since the device list naming those can come after the rows.
#[derive(Clone, Default)]
struct Rows {
    device: Option<Device>,
    /// The devices the host relays for this engine (a WSL distro of a
    /// Windows host), as shown here.
    relayed: Vec<Device>,
    spaces: Vec<Space>,
    chats: Vec<Chat>,
    sessions: Vec<Session>,
}

impl RemotePeers {
    pub fn new(data_dir: &std::path::Path, device_id: &str) -> Arc<RemotePeers> {
        let store = PairedHosts::load(data_dir).map_err(|err| {
            tracing::warn!(error = %err, "remote: paired hosts unreadable");
            err.to_string()
        });
        let (hosts_tx, _) = watch::channel(Vec::new());
        let (overlay_tx, _) = watch::channel(Arc::new(Overlay::default()));
        let (relayed_tx, _) = watch::channel(Arc::new(Overlay::default()));
        let (relayed_cloud_tx, _) = watch::channel(Arc::new(Overlay::default()));
        let (nearby_tx, _) = watch::channel(Vec::new());
        let peers = Arc::new(RemotePeers {
            data_dir: data_dir.to_path_buf(),
            device_id: device_id.to_string(),
            state: Mutex::new(State {
                relayed: HashSet::new(),
                cloud_computers: HashSet::new(),
                directory_cloud: HashMap::new(),
                account_keys: HashMap::new(),
                store,
                peers: HashMap::new(),
                started: false,
                browse: None,
                nearby: Vec::new(),
                nearby_watchers: 0,
                placed: HashMap::new(),
            }),
            hosts_tx,
            overlay_tx,
            relayed_tx,
            relayed_cloud_tx,
            nearby_tx,
        });
        peers.publish(&peers.lock());
        peers
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Connect to every paired host. Call once the runtime is up.
    pub fn start(self: &Arc<Self>) {
        let ids: Vec<String> = {
            let mut state = self.lock();
            if state.started {
                return;
            }
            state.started = true;
            match &state.store {
                Ok(store) => store.list().iter().map(|h| h.id.clone()).collect(),
                Err(_) => Vec::new(),
            }
        };
        for id in ids {
            self.spawn_peer(&id);
        }
        self.refresh_browse();
    }

    /// Disconnect from every host (engine shutdown).
    pub fn stop(&self) {
        let mut state = self.lock();
        state.started = false;
        for peer in state.peers.values_mut() {
            if let Some(task) = peer.task.take() {
                task.abort();
            }
            peer.client = None;
        }
        stop_browse(&mut state);
    }

    // ── mDNS ────────────────────────────────────────────────────────────────

    /// Browse while started and there is a host to reach (paired, not
    /// revoked) or a `WatchNearbyHosts` open; otherwise stay off the network.
    fn refresh_browse(self: &Arc<Self>) {
        let mut state = self.lock();
        let reachable = state
            .store
            .as_ref()
            .is_ok_and(|store| store.list().iter().any(|h| !h.revoked));
        let wanted = state.started && (reachable || state.nearby_watchers > 0);
        if !wanted {
            stop_browse(&mut state);
            self.publish(&state);
            return;
        }
        if state.browse.is_some() {
            return;
        }
        let paired = Arc::downgrade(self);
        let paired = move |id: &str| {
            paired.upgrade().is_some_and(|this| {
                this.lock()
                    .store
                    .as_ref()
                    .is_ok_and(|store| store.list().iter().any(|h| h.id == id && !h.revoked))
            })
        };
        let browser = match Browser::start(&self.device_id, paired) {
            Ok(browser) => browser,
            Err(err) => {
                tracing::warn!(error = %err, "remote: mDNS browse failed; hosts are dialed by address only");
                return;
            }
        };
        let mut rx = browser.watch();
        let this = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            let mut woken: HashMap<String, (Vec<String>, tokio::time::Instant)> = HashMap::new();
            loop {
                let nearby = rx.borrow_and_update().clone();
                let Some(this) = this.upgrade() else { return };
                this.saw_nearby(nearby, &mut woken);
                drop(this);
                if rx.changed().await.is_err() {
                    return;
                }
            }
        });
        state.browse = Some((browser, task));
    }

    /// The browser's list changed: publish it, and wake each offline host
    /// that turned up at an address it doesn't know.
    fn saw_nearby(
        &self,
        nearby: Vec<NearbyHost>,
        woken: &mut HashMap<String, (Vec<String>, tokio::time::Instant)>,
    ) {
        let mut state = self.lock();
        state.nearby = nearby;
        self.publish(&state);
        let Ok(store) = &state.store else { return };
        let now = tokio::time::Instant::now();
        for host in store.list().iter().filter(|h| !h.revoked) {
            let offline = state
                .peers
                .get(&host.id)
                .is_some_and(|p| matches!(p.state, PeerState::Offline | PeerState::Connecting));
            let addrs = nearby_addrs(&state.nearby, host);
            if !offline || addrs.is_empty() {
                continue;
            }
            let fresh = match woken.get(&host.id) {
                Some((last, at)) => *last != addrs && now.duration_since(*at) >= NEARBY_WAKE_EVERY,
                None => true,
            };
            if fresh && let Some(peer) = state.peers.get(&host.id) {
                tracing::info!(host = %host.id, ?addrs, "remote: paired host seen on the local network");
                peer.wake.notify_one();
                woken.insert(host.id.clone(), (addrs, now));
            }
        }
    }

    /// Addresses advertised for `host` that it doesn't already list.
    fn nearby_for(&self, host: &KnownHost) -> Vec<String> {
        nearby_addrs(&self.lock().nearby, host)
    }

    fn spawn_peer(self: &Arc<Self>, id: &str) {
        let mut state = self.lock();
        if !state.started {
            return;
        }
        let peer = state.peers.entry(id.to_string()).or_insert_with(Peer::new);
        if let Some(task) = peer.task.take() {
            task.abort();
        }
        peer.client = None;
        let wake = peer.wake.clone();
        let this = self.clone();
        let id = id.to_string();
        peer.task = Some(tokio::spawn(async move { this.run_peer(id, wake).await }));
    }

    /// Dial again now (a new address was learned, or the person asked).
    pub fn wake(&self, id: &str) {
        if let Some(peer) = self.lock().peers.get(id) {
            peer.wake.notify_one();
        }
    }

    // ── routing ─────────────────────────────────────────────────────────────

    /// Whether `id` is a host this engine paired with.
    pub fn is_host(&self, id: &str) -> bool {
        self.known(id).is_some()
    }

    /// Whether calls for device `id` go over a link: it is a paired host, or
    /// a device one of them relays for this engine.
    pub fn reaches(&self, id: &str) -> bool {
        self.link_for(id).is_some()
    }

    /// The paired host whose link reaches device `id`: `id` itself, or the
    /// host that relays it.
    fn link_for(&self, id: &str) -> Option<String> {
        if self.is_host(id) {
            return Some(id.to_string());
        }
        relayed_host(&self.lock(), &self.device_id, id).map(str::to_string)
    }

    /// The live link that reaches device `id` ([`Self::reaches`]), if it is
    /// connected. A relayed device's calls keep its own `targetDeviceId`, so
    /// the host passes them on.
    pub fn client(&self, id: &str) -> Option<Arc<RpcClient>> {
        let host = self.link_for(id)?;
        self.lock().peers.get(&host)?.client.clone()
    }

    /// Why device `id` can't be reached right now.
    pub fn unreachable(&self, id: &str) -> RpcError {
        let host = self.link_for(id).unwrap_or_else(|| id.to_string());
        let host_name = self
            .known(&host)
            .map(|h| h.name)
            .unwrap_or_else(|| host.clone());
        let state = self.lock().peers.get(&host).map(|p| p.state);
        let name = if host == id {
            host_name.clone()
        } else {
            self.relayed_device(id)
                .map_or_else(|| id.to_string(), |d| d.name)
        };
        RpcError::Transport(match state {
            Some(PeerState::Revoked) => format!("{host_name} no longer accepts this computer"),
            Some(PeerState::Refused) => format!("{host_name} refused the connection"),
            _ if host != id => format!("{name} is offline ({host_name} isn't connected)"),
            _ => format!("{name} is offline (Direct Link)"),
        })
    }

    /// The row of a device a host relays for this engine.
    fn relayed_device(&self, id: &str) -> Option<Device> {
        let state = self.lock();
        let host = relayed_host(&state, &self.device_id, id)?;
        state.peers[host]
            .rows
            .relayed
            .iter()
            .find(|d| d.id == id)
            .cloned()
    }

    /// Pass host `id`'s rows and calls on to this engine's own paired
    /// devices, or stop. Only for a host that can't be reached any other
    /// way and belongs to the same person: a WSL distro.
    pub fn set_relayed(&self, id: &str, relayed: bool) {
        let mut state = self.lock();
        let changed = if relayed {
            state.relayed.insert(id.to_string())
        } else {
            state.relayed.remove(id)
        };
        if changed {
            self.publish(&state);
        }
    }

    /// Whether host `id` is passed on to this engine's paired devices.
    pub fn is_relayed(&self, id: &str) -> bool {
        let relayed = self.lock().relayed.contains(id);
        relayed && self.is_host(id)
    }

    /// The account's Cloud computers, by engine device id, as the edge
    /// listed them just now (`CloudComputers`). The list doesn't make a
    /// paired host a Cloud computer (D-03: each id is what that box reported
    /// itself); T14 refuses to copy to one ([`Self::lists_cloud_computer`]),
    /// and with the directory it marks hosts paired before the mark existed
    /// ([`Self::set_directory_cloud_computers`]).
    pub fn set_cloud_computers(&self, ids: impl IntoIterator<Item = String>) {
        let ids: HashSet<String> = ids.into_iter().collect();
        let mut state = self.lock();
        if state.cloud_computers != ids {
            state.cloud_computers = ids;
            self.mark_legacy_cloud_computers(&mut state);
            self.publish(&state);
        }
    }

    /// The account directory's Cloud computer entries (kind `cloud`), by
    /// device id, with their keys (`account_devices.rs`). A host paired
    /// before this engine marked its Cloud pairings is marked once both this
    /// and the edge's list name it with the key this engine pinned
    /// ([`PairedHosts::mark_cloud`]); any other host stays unmarked until the
    /// person connects it again in Settings → Cloud.
    pub fn set_directory_cloud_computers(
        &self,
        keys: HashMap<String, [u8; halterio_remote::KEY_LEN]>,
    ) {
        let mut state = self.lock();
        if state.directory_cloud != keys {
            state.directory_cloud = keys;
            self.mark_legacy_cloud_computers(&mut state);
            self.publish(&state);
        }
    }

    /// See [`Self::set_directory_cloud_computers`].
    fn mark_legacy_cloud_computers(&self, state: &mut State) {
        let State {
            store,
            cloud_computers,
            directory_cloud,
            ..
        } = state;
        let Ok(store) = store else { return };
        let unmarked: Vec<String> = store
            .list()
            .iter()
            .filter(|h| h.cloud.is_none() && !h.revoked)
            .filter(|h| cloud_computers.contains(&h.id))
            .filter(|h| directory_cloud.get(&h.id) == Some(&h.host_key))
            .map(|h| h.id.clone())
            .collect();
        for id in unmarked {
            match store.mark_cloud(&id) {
                Ok(_) => {
                    tracing::info!(host = %id, "remote: marked a Cloud computer paired before the mark")
                }
                Err(err) => {
                    tracing::warn!(host = %id, error = %err, "remote: couldn't mark a Cloud computer")
                }
            }
        }
    }

    /// The account device directory's live keys, by device id. A paired host
    /// whose id is one of them with another key is cut off: no calls go to
    /// it, and its rows are dropped (D-02).
    pub fn set_account_devices(&self, keys: HashMap<String, [u8; halterio_remote::KEY_LEN]>) {
        let mut state = self.lock();
        if state.account_keys != keys {
            state.account_keys = keys;
            for host in shadowing_hosts(&state) {
                tracing::warn!(host = %host, "remote: a paired host claims an account device's id; ignoring it");
            }
            self.publish(&state);
        }
    }

    /// Whether host `id` is one of the account's Cloud computers that this
    /// engine paired with: it paired through Cloud ([`Self::add_cloud_host`]),
    /// whatever the edge lists (D-03).
    pub fn is_cloud_computer(&self, id: &str) -> bool {
        self.known(id).is_some_and(|host| host.is_cloud())
    }

    /// The pinned key of Cloud computer `id`, when this engine paired it
    /// through Cloud ([`Self::is_cloud_computer`]) and it hasn't revoked
    /// this engine: the key the account lock approves it with.
    pub fn cloud_computer_key(&self, id: &str) -> Option<[u8; halterio_remote::KEY_LEN]> {
        self.known(id)
            .filter(|host| host.is_cloud() && !host.revoked)
            .map(|host| host.host_key)
    }

    /// Whether the edge lists `id` as one of the account's Cloud computers,
    /// paired with this engine or not (T14 refuses to copy to one).
    pub fn lists_cloud_computer(&self, id: &str) -> bool {
        self.lock().cloud_computers.contains(id)
    }

    /// What device `id` is to this engine's own paired devices
    /// ([`halterio_remote::Relay`]).
    pub fn relay_kind(&self, id: &str) -> Option<halterio_remote::Relayed> {
        if self.is_relayed(id) {
            Some(halterio_remote::Relayed::Device)
        } else if self.is_cloud_computer(id) {
            Some(halterio_remote::Relayed::CloudComputer)
        } else {
            None
        }
    }

    /// The device that owns chat `chat_id`, among the paired hosts' rows,
    /// else the host this engine just placed it on.
    pub fn chat_host(&self, chat_id: &str) -> Option<String> {
        chat_device(&self.overlay_tx.borrow(), chat_id).or_else(|| self.placed_host(chat_id))
    }

    /// Chat `chat_id` was just created on host `host` by this engine.
    pub fn note_placed(&self, chat_id: &str, host: &str) {
        let mut state = self.lock();
        let now = std::time::Instant::now();
        state
            .placed
            .retain(|_, (_, at)| now.duration_since(*at) < PLACED_FOR);
        state
            .placed
            .insert(chat_id.to_string(), (host.to_string(), now));
    }

    /// The host [`Self::note_placed`] put `chat_id` on, while remembered and
    /// still paired.
    fn placed_host(&self, chat_id: &str) -> Option<String> {
        let host = {
            let state = self.lock();
            let (host, at) = state.placed.get(chat_id)?;
            (at.elapsed() < PLACED_FOR).then(|| host.clone())?
        };
        self.is_host(&host).then_some(host)
    }

    /// The device that owns space `space_id`, among the paired hosts' rows.
    pub fn space_host(&self, space_id: &str) -> Option<String> {
        space_device(&self.overlay_tx.borrow(), space_id)
    }

    pub fn watch_overlay(&self) -> watch::Receiver<Arc<Overlay>> {
        self.overlay_tx.subscribe()
    }

    pub fn overlay(&self) -> Arc<Overlay> {
        self.overlay_tx.borrow().clone()
    }

    /// Rename a host on this computer (the sidebar's device rename).
    pub fn rename(&self, id: &str, name: &str) -> Result<bool, RpcError> {
        self.refuse_relayed(id, "renamed")?;
        let mut state = self.lock();
        let renamed = store_mut(&mut state)?.rename(id, name).map_err(failed)?;
        if renamed && let Some(row) = state.peers.get_mut(id).and_then(|p| p.rows.device.as_mut()) {
            row.name = name.trim().to_string();
        }
        self.publish(&state);
        Ok(renamed)
    }

    /// A device another host relays is that host's to rename or remove.
    fn refuse_relayed(&self, id: &str, what: &str) -> Result<(), RpcError> {
        if self.is_host(id) {
            return Ok(());
        }
        let Some(host) = self.link_for(id) else {
            return Ok(());
        };
        let host = self.known(&host).map_or(host, |h| h.name);
        Err(RpcError::Failed(format!(
            "This device belongs to {host}. It's {what} there (Settings → Devices → WSL)."
        )))
    }

    /// Forget a host and drop its connection and rows.
    pub fn remove(self: &Arc<Self>, id: &str) -> Result<bool, RpcError> {
        self.refuse_relayed(id, "removed")?;
        let mut state = self.lock();
        state.relayed.remove(id);
        let removed = store_mut(&mut state)?.remove(id).map_err(failed)?;
        if let Some(mut peer) = state.peers.remove(id)
            && let Some(task) = peer.task.take()
        {
            task.abort();
        }
        self.publish(&state);
        drop(state);
        self.refresh_browse();
        Ok(removed)
    }

    // ── the per-host task ───────────────────────────────────────────────────

    /// The pinned key of paired host `id`.
    pub fn host_key(&self, id: &str) -> Option<[u8; halterio_remote::KEY_LEN]> {
        self.known(id).map(|host| host.host_key)
    }

    fn known(&self, id: &str) -> Option<KnownHost> {
        let state = self.lock();
        let host = state.store.as_ref().ok()?.get(id)?;
        (!shadows(&state, host)).then(|| host.clone())
    }

    /// Whether a device `host` relays may be listed as `id`
    /// ([`relayed_id_free`]); checked again on every use, since the account
    /// directory can name it later.
    fn relayed_id_free(&self, host: &str, id: &str) -> bool {
        id != host && relayed_id_free(&self.lock(), &self.device_id, id)
    }

    fn identity(&self) -> Result<Identity, RemoteError> {
        Identity::load_or_create(&self.data_dir)
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Peer)) {
        let mut state = self.lock();
        if let Some(peer) = state.peers.get_mut(id) {
            change(peer);
        }
        self.publish(&state);
    }

    async fn run_peer(self: Arc<Self>, id: String, wake: Arc<Notify>) {
        let mut backoff = MIN_BACKOFF;
        loop {
            let Some(host) = self.known(&id) else {
                return;
            };
            if host.revoked {
                self.update(&id, |p| p.state = PeerState::Revoked);
                return;
            }
            self.update(&id, |p| p.state = PeerState::Connecting);
            let identity = match self.identity() {
                Ok(identity) => identity,
                Err(err) => {
                    self.update(&id, |p| {
                        p.state = PeerState::Offline;
                        p.error = Some(err.to_string());
                    });
                    backoff = MAX_BACKOFF;
                    sleep_or_wake(backoff, &wake).await;
                    continue;
                }
            };
            let nearby = self.nearby_for(&host);
            match dial(&host.addrs, &nearby, &identity, &host.host_key).await {
                Ok((link, addr)) => {
                    backoff = MIN_BACKOFF;
                    if let Ok(store) = &mut self.lock().store
                        && let Err(err) = store.connected(&id, &addr, unix_now())
                    {
                        tracing::warn!(host = %id, error = %err, "remote: couldn't save the host's address");
                    }
                    let end = self.serve(&host, link, addr).await;
                    tracing::info!(host = %id, ?end, "remote: link to paired host ended");
                    if matches!(end, LinkEnd::Revoked) {
                        if let Ok(store) = &mut self.lock().store {
                            let _ = store.mark_revoked(&id);
                        }
                        self.update(&id, |p| {
                            p.state = PeerState::Revoked;
                            p.error = None;
                        });
                        self.refresh_browse();
                        return;
                    }
                }
                Err(RemoteError::Closed) => {
                    self.update(&id, |p| {
                        p.state = PeerState::Refused;
                        p.error = Some(
                            "The computer closed the connection. It may have removed this one."
                                .into(),
                        );
                    });
                    backoff = REFUSED_BACKOFF;
                }
                Err(err) => {
                    self.update(&id, |p| {
                        p.state = PeerState::Offline;
                        p.error = Some(err.to_string());
                    });
                }
            }
            sleep_or_wake(backoff, &wake).await;
            if backoff < MAX_BACKOFF {
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }

    /// Follow a connected host's rows until the link ends.
    async fn serve(&self, host: &KnownHost, mut link: client::DirectLink, addr: String) -> LinkEnd {
        let client = link.shared_client();
        let info = match client.call(methods::ENGINE_INFO, json!({})).await {
            Ok(value) => serde_json::from_value::<EngineInfo>(value).ok(),
            // The host drops a revoked key right after the handshake.
            Err(RpcError::Closed) => return link.ended().await,
            Err(_) => None,
        };
        if info.as_ref().is_some_and(|i| i.device_id != host.id) {
            tracing::warn!(host = %host.id, "remote: paired host answered with another device id");
            return LinkEnd::Closed;
        }
        let mut streams = match Streams::open(&client).await {
            Ok(streams) => streams,
            Err(err) => return LinkEnd::Failed(RemoteError::WebSocket(err.to_string())),
        };
        let seen = Utc::now();
        self.update(&host.id, |p| {
            p.state = PeerState::Connected;
            p.address = Some(addr);
            p.error = None;
            p.client = Some(client.clone());
            p.rows.device = Some(device_row(
                host,
                p.rows.device.as_ref(),
                info.as_ref(),
                seen,
            ));
        });
        let mut tick = tokio::time::interval(SEEN_TICK);
        tick.tick().await;
        let end = loop {
            tokio::select! {
                end = link.ended() => break Some(end),
                _ = tick.tick() => {
                    self.update(&host.id, |p| {
                        if let Some(row) = &mut p.rows.device {
                            row.last_seen_at = Some(Utc::now());
                        }
                    });
                }
                item = streams.devices.recv() => {
                    let Some(item) = item else { break None };
                    let Ok(devices) = serde_json::from_value::<Vec<Device>>(item) else { continue };
                    let own = devices.iter().find(|d| d.id == host.id);
                    let relayed: Vec<Device> = relayed_rows(host, &self.device_id, &devices)
                        .into_iter()
                        .filter(|d| self.relayed_id_free(&host.id, &d.id))
                        .collect();
                    self.update(&host.id, |p| {
                        let row = device_row(host, own, info.as_ref(), Utc::now());
                        p.rows.device = Some(row);
                        p.rows.relayed = relayed;
                    });
                }
                // Kept whole; `publish` keeps the host's and its relayed
                // devices' rows.
                item = streams.spaces.recv() => {
                    let Some(item) = item else { break None };
                    let Ok(spaces) = serde_json::from_value::<Vec<Space>>(item) else { continue };
                    self.update(&host.id, |p| p.rows.spaces = spaces);
                }
                item = streams.chats.recv() => {
                    let Some(item) = item else { break None };
                    let Ok(chats) = serde_json::from_value::<Vec<Chat>>(item) else { continue };
                    self.update(&host.id, |p| p.rows.chats = chats);
                }
                item = streams.sessions.recv() => {
                    let Some(item) = item else { break None };
                    let Ok(sessions) = serde_json::from_value::<Vec<Session>>(item) else { continue };
                    self.update(&host.id, |p| p.rows.sessions = sessions);
                }
            }
        };
        // A stream can end before the link says why (the host drops a
        // revoked device's streams as it sends the revoke): ask the link.
        let end = match end {
            Some(end) => end,
            None => tokio::time::timeout(Duration::from_secs(2), link.ended())
                .await
                .unwrap_or(LinkEnd::Closed),
        };
        let gone = Utc::now();
        self.update(&host.id, |p| {
            p.state = PeerState::Offline;
            p.address = None;
            p.client = None;
            if let Some(row) = &mut p.rows.device {
                row.last_seen_at = Some(gone);
            }
            // A session that was working when the link dropped isn't known
            // to be working any more.
            p.rows.sessions.clear();
        });
        end
    }

    // ── views ───────────────────────────────────────────────────────────────

    fn publish(&self, state: &State) {
        let hosts = match &state.store {
            Ok(store) => store
                .list()
                .iter()
                .map(|host| {
                    let peer = state.peers.get(&host.id);
                    HostView {
                        id: host.id.clone(),
                        name: host.name.clone(),
                        fingerprint: host.fingerprint(),
                        addresses: host.addrs.clone(),
                        scopes: host.scopes,
                        paired_at: host.paired_at,
                        last_connected_at: host.last_connected_at,
                        state: if host.revoked {
                            PeerState::Revoked
                        } else {
                            peer.map_or(PeerState::Offline, |p| p.state)
                        },
                        address: peer.and_then(|p| p.address.clone()),
                        error: peer.and_then(|p| p.error.clone()),
                    }
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        self.hosts_tx.send_if_modified(|current| {
            let changed = !same_hosts(current, &hosts);
            *current = hosts;
            changed
        });
        let mut overlay = Overlay::default();
        let mut relayed = Overlay::default();
        let mut cloud = Overlay::default();
        if let Ok(store) = &state.store {
            for host in store.list() {
                if shadows(state, host) {
                    continue;
                }
                let Some(peer) = state.peers.get(&host.id) else {
                    continue;
                };
                let rows = &peer.rows;
                // Only the relayed devices that are this host's alone (D-02).
                let relays: Vec<&Device> = rows
                    .relayed
                    .iter()
                    .filter(|d| {
                        relayed_host(state, &self.device_id, &d.id) == Some(host.id.as_str())
                    })
                    .collect();
                let ours = |device_id: &str| {
                    device_id == host.id || relays.iter().any(|d| d.id == device_id)
                };
                if let Some(device) = &rows.device {
                    overlay.devices.push(device.clone());
                }
                overlay.devices.extend(relays.iter().map(|d| (*d).clone()));
                overlay
                    .spaces
                    .extend(rows.spaces.iter().filter(|s| ours(&s.device_id)).cloned());
                overlay
                    .chats
                    .extend(rows.chats.iter().filter(|c| ours(&c.device_id)).cloned());
                overlay
                    .sessions
                    .extend(rows.sessions.iter().filter(|s| ours(&s.device_id)).cloned());
                // One hop: only the host's own rows are passed on.
                let target = if state.relayed.contains(&host.id) {
                    &mut relayed
                } else if host.is_cloud() {
                    &mut cloud
                } else {
                    continue;
                };
                let is_cloud = !state.relayed.contains(&host.id);
                if let Some(device) = &rows.device {
                    let mut device = device.clone();
                    add_capability(&mut device, capabilities::RELAYED_DEVICE);
                    if is_cloud {
                        add_capability(&mut device, capabilities::CLOUD_COMPUTER);
                    }
                    target.devices.push(device);
                }
                let own = |device_id: &str| device_id == host.id;
                target
                    .spaces
                    .extend(rows.spaces.iter().filter(|s| own(&s.device_id)).cloned());
                target
                    .chats
                    .extend(rows.chats.iter().filter(|c| own(&c.device_id)).cloned());
                target
                    .sessions
                    .extend(rows.sessions.iter().filter(|s| own(&s.device_id)).cloned());
            }
        }
        // Devices with `cloud` see the WSL distros too.
        let mut with_cloud = relayed.clone();
        with_cloud.devices.extend(cloud.devices);
        with_cloud.spaces.extend(cloud.spaces);
        with_cloud.chats.extend(cloud.chats);
        with_cloud.sessions.extend(cloud.sessions);
        for (tx, overlay) in [
            (&self.overlay_tx, overlay),
            (&self.relayed_tx, relayed),
            (&self.relayed_cloud_tx, with_cloud),
        ] {
            tx.send_if_modified(|current| {
                if **current == overlay {
                    return false;
                }
                *current = Arc::new(overlay);
                true
            });
        }
        let paired: HashSet<&str> = match &state.store {
            Ok(store) => store.list().iter().map(|h| h.id.as_str()).collect(),
            Err(_) => HashSet::new(),
        };
        let nearby: Vec<NearbyView> = state
            .nearby
            .iter()
            .map(|host| NearbyView {
                host: host.clone(),
                paired: paired.contains(host.id.as_str()),
            })
            .collect();
        self.nearby_tx.send_if_modified(|current| {
            if *current == nearby {
                return false;
            }
            *current = nearby;
            true
        });
    }

    fn hosts(&self) -> Vec<HostView> {
        self.hosts_tx.borrow().clone()
    }

    // ── RPC ─────────────────────────────────────────────────────────────────

    pub async fn dispatch(
        self: &Arc<Self>,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::LIST_REMOTE_HOSTS => RpcReply::value(&json!({ "hosts": self.hosts() })),
            methods::WATCH_REMOTE_HOSTS => {
                let rx = self.hosts_tx.subscribe();
                let stream = futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
                    if emitted {
                        rx.changed().await.ok()?;
                    }
                    let hosts = rx.borrow_and_update().clone();
                    Some((json!({ "hosts": hosts }), (rx, true)))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::REMOVE_REMOTE_HOST => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    host_id: String,
                }
                let p: P = parse_params(params)?;
                if !self.remove(&p.host_id)? {
                    return Err(RpcError::Failed("no such paired computer".into()));
                }
                RpcReply::value(&json!({ "ok": true }))
            }
            methods::ADD_REMOTE_HOST => self.add_host(params, false),
            methods::LIST_NEARBY_HOSTS => {
                RpcReply::value(&json!({ "hosts": *self.nearby_tx.borrow() }))
            }
            methods::WATCH_NEARBY_HOSTS => {
                // Browsing runs while the stream is open.
                let guard = NearbyWatcher::new(self);
                let rx = self.nearby_tx.subscribe();
                let stream = futures::stream::unfold(
                    (rx, false, guard),
                    |(mut rx, emitted, guard)| async move {
                        if emitted {
                            rx.changed().await.ok()?;
                        }
                        let hosts = rx.borrow_and_update().clone();
                        Some((json!({ "hosts": hosts }), (rx, true, guard)))
                    },
                );
                Ok(RpcReply::Stream(stream.boxed()))
            }
            _ => Err(RpcError::UnknownMethod(method.to_string())),
        }
    }

    /// `AddRemoteHost`, for a pairing offer the edge opened on one of the
    /// account's Cloud computers (`EngineRpc::pair_cloud_computer`): the host
    /// is saved as a Cloud computer ([`KnownHost::cloud`], D-03). Not an RPC
    /// of its own, so no client can mark a host it paired by hand.
    pub fn add_cloud_host(
        self: &Arc<Self>,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        self.add_host(params, true)
    }

    fn add_host(
        self: &Arc<Self>,
        params: serde_json::Value,
        cloud: bool,
    ) -> Result<RpcReply, RpcError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct P {
            #[serde(default)]
            link: Option<String>,
            #[serde(default)]
            code: Option<String>,
            #[serde(default)]
            address: Option<String>,
        }
        let p: P = parse_params(params)?;
        let bad = |err: RemoteError| RpcError::BadParams(err.to_string());
        let (pairing, addrs) = match (p.link, p.code) {
            (Some(link), None) => {
                let offer = Offer::parse(link.trim()).map_err(bad)?;
                if offer.device_id == self.device_id {
                    return Err(RpcError::Failed("That link is for this computer.".into()));
                }
                let mut addrs = offer.addrs.clone();
                if let Some(address) = p.address.filter(|a| !a.trim().is_empty()) {
                    addrs.insert(0, address.trim().to_string());
                }
                // The host's adverts, after its own list. The handshake pins
                // the key from the link, so a wrong advert just fails.
                let fingerprint = halterio_remote::fingerprint(&offer.host_key);
                for host in self.lock().nearby.iter() {
                    if host.id == offer.device_id && host.fingerprint == fingerprint {
                        for addr in &host.addresses {
                            if !addrs.contains(addr) {
                                addrs.push(addr.clone());
                            }
                        }
                    }
                }
                (PairingClient::Offer(offer), addrs)
            }
            (None, Some(code)) => {
                let code = PairingCode::parse(&code).map_err(bad)?;
                let address = p
                    .address
                    .map(|a| a.trim().to_string())
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| {
                        RpcError::BadParams("a typed code needs the computer's address".into())
                    })?;
                (PairingClient::Code(code), vec![with_default_port(&address)])
            }
            _ => {
                return Err(RpcError::BadParams(
                    "pass either a link, or a code and an address".into(),
                ));
            }
        };
        store_mut(&mut self.lock())?;
        let identity = self.identity().map_err(failed)?;
        let request = PairRequest {
            name: crate::local_device_name(&self.device_id),
            platform: crate::runner::device_platform(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            requested_scopes: Some(Scopes::computer()),
        };
        let (tx, rx) = mpsc::channel::<serde_json::Value>(4);
        let this = self.clone();
        let task = tokio::spawn(async move {
            let event = match this
                .pair(&identity, pairing, addrs, &request, cloud, &tx)
                .await
            {
                Ok(host) => json!({ "event": "paired", "host": host }),
                Err(message) => json!({ "event": "failed", "message": message }),
            };
            let _ = tx.send(event).await;
        });
        // Dropping the stream cancels the attempt: the host sees the
        // connection close and burns its offer.
        let guard = AbortOnDrop(task);
        let stream = futures::stream::unfold((rx, guard), |(mut rx, guard)| async move {
            rx.recv().await.map(|item| (item, (rx, guard)))
        });
        Ok(RpcReply::Stream(stream.boxed()))
    }

    async fn pair(
        self: &Arc<Self>,
        identity: &Identity,
        pairing: PairingClient,
        addrs: Vec<String>,
        request: &PairRequest,
        cloud: bool,
        events: &mpsc::Sender<serde_json::Value>,
    ) -> Result<HostView, String> {
        let mut last = "the link lists no address".to_string();
        for addr in &addrs {
            // Past the handshake, a dropped connection is the host's answer.
            let handshaken = std::sync::atomic::AtomicBool::new(false);
            let waiting = |key: &[u8; halterio_remote::KEY_LEN]| {
                handshaken.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = events.try_send(json!({
                    "event": "waiting",
                    "fingerprint": halterio_remote::fingerprint(key),
                    "address": addr,
                }));
            };
            match client::pair_watching(addr, identity, pairing.clone(), request, waiting).await {
                Ok(host) => {
                    if host.device_id == self.device_id {
                        return Err("That is this computer.".into());
                    }
                    let id = host.device_id.clone();
                    {
                        let mut state = self.lock();
                        if state
                            .account_keys
                            .get(&id)
                            .is_some_and(|key| *key != host.host_key)
                        {
                            return Err(pairing_message(&RemoteError::IdInUse));
                        }
                        let store = store_mut(&mut state).map_err(|e| e.to_string())?;
                        let added = if cloud {
                            store.add_cloud(host, unix_now())
                        } else {
                            store.add(host, unix_now())
                        };
                        added.map_err(|e| e.to_string())?;
                        self.publish(&state);
                    }
                    self.spawn_peer(&id);
                    self.refresh_browse();
                    return self
                        .hosts()
                        .into_iter()
                        .find(|h| h.id == id)
                        .ok_or_else(|| "the paired computer wasn't saved".to_string());
                }
                Err(err @ (RemoteError::Io(_) | RemoteError::WebSocket(_)))
                    if handshaken.load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    tracing::info!(%addr, error = %err, "remote: host dropped the pairing");
                    return Err(pairing_message(&RemoteError::Closed));
                }
                Err(
                    err @ (RemoteError::Io(_) | RemoteError::WebSocket(_) | RemoteError::Timeout),
                ) => {
                    last = format!("{addr}: {err}");
                }
                Err(err) => return Err(pairing_message(&err)),
            }
        }
        Err(format!("Couldn't reach the computer ({last})"))
    }
}

fn stop_browse(state: &mut State) {
    if let Some((browser, task)) = state.browse.take() {
        task.abort();
        drop(browser);
    }
    state.nearby.clear();
}

/// Addresses advertised for `host` (same id and key fingerprint) that its
/// list doesn't have yet.
fn nearby_addrs(nearby: &[NearbyHost], host: &KnownHost) -> Vec<String> {
    let fingerprint = host.fingerprint();
    let mut addrs = Vec::new();
    for seen in nearby
        .iter()
        .filter(|n| n.id == host.id && n.fingerprint == fingerprint)
    {
        for addr in &seen.addresses {
            if !host.addrs.contains(addr) && !addrs.contains(addr) {
                addrs.push(addr.clone());
            }
        }
    }
    addrs
}

/// Resume through the known addresses, then the advertised ones. An
/// advertised address can come from anyone on the network, so its answer
/// never counts as the host's: a refusal there is just one more address
/// that didn't work.
async fn dial(
    known: &[String],
    nearby: &[String],
    identity: &Identity,
    host_key: &[u8; halterio_remote::KEY_LEN],
) -> Result<(client::DirectLink, String), RemoteError> {
    let err = match client::resume_any(known, identity, host_key).await {
        Ok(link) => return Ok(link),
        Err(err) => err,
    };
    let unreachable = matches!(
        err,
        RemoteError::Io(_) | RemoteError::WebSocket(_) | RemoteError::Timeout
    );
    if !unreachable || nearby.is_empty() {
        return Err(err);
    }
    for addr in nearby {
        match client::resume(addr, identity, host_key).await {
            Ok(link) => return Ok((link, addr.clone())),
            Err(err) => tracing::info!(%addr, error = %err, "remote: advertised address failed"),
        }
    }
    Err(err)
}

/// Counts an open `WatchNearbyHosts`, so browsing runs while it is.
struct NearbyWatcher(std::sync::Weak<RemotePeers>);

impl NearbyWatcher {
    fn new(peers: &Arc<RemotePeers>) -> NearbyWatcher {
        peers.lock().nearby_watchers += 1;
        peers.refresh_browse();
        NearbyWatcher(Arc::downgrade(peers))
    }
}

impl Drop for NearbyWatcher {
    fn drop(&mut self) {
        if let Some(peers) = self.0.upgrade() {
            {
                let mut state = peers.lock();
                state.nearby_watchers = state.nearby_watchers.saturating_sub(1);
            }
            peers.refresh_browse();
        }
    }
}

/// Words for a pairing that the host answered but didn't approve.
fn pairing_message(err: &RemoteError) -> String {
    use halterio_remote::PairingError as P;
    match err {
        RemoteError::Offer(_) => "The other computer declined.".into(),
        RemoteError::Pairing(P::Expired | P::Claimed | P::NoOffer) => {
            "The pairing code expired or was already used. Start pairing again on the other computer."
                .into()
        }
        RemoteError::Pairing(P::LockRefused) => {
            "Account lock hasn’t approved this computer yet. On a device you already use, open Halterio and approve this computer under Account lock. If nothing is waiting there, restart Halterio on it. Then pair again."
                .into()
        }
        RemoteError::HostKeyMismatch => {
            "The computer at that address isn't the one in the link.".into()
        }
        RemoteError::IdInUse => {
            "That computer says it’s a device you already have, with a different key. Remove the old one first, or check you’re pairing the right computer."
                .into()
        }
        // A wrong code fails the handshake: the host just closes.
        RemoteError::Closed | RemoteError::Noise(_) => {
            "The other computer didn't accept the code. Check it and try again.".into()
        }
        other => other.to_string(),
    }
}

struct Streams {
    devices: RpcSubscription,
    spaces: RpcSubscription,
    chats: RpcSubscription,
    sessions: RpcSubscription,
}

impl Streams {
    async fn open(client: &RpcClient) -> Result<Streams, RpcError> {
        Ok(Streams {
            devices: client
                .subscribe_scoped(methods::WATCH_DEVICES, json!({}))
                .await?,
            spaces: client
                .subscribe_scoped(methods::WATCH_SPACES, json!({}))
                .await?,
            chats: client
                .subscribe_scoped(methods::WATCH_CHATS, json!({}))
                .await?,
            sessions: client
                .subscribe_scoped(methods::WATCH_SESSIONS, json!({}))
                .await?,
        })
    }
}

/// The host's device row as this engine shows it: the host's own row when it
/// has one, named as this computer knows it, seen `seen`, and marked as a
/// Direct Link host.
fn device_row(
    host: &KnownHost,
    own: Option<&Device>,
    info: Option<&EngineInfo>,
    seen: DateTime<Utc>,
) -> Device {
    let mut capabilities: Vec<String> = info
        .map(|i| i.capabilities.clone())
        .or_else(|| own.map(|d| d.capabilities.clone()))
        .unwrap_or_default();
    capabilities.push(capabilities::DIRECT_LINK_HOST.to_string());
    Device {
        id: host.id.clone(),
        name: host.name.clone(),
        platform: own.map_or_else(|| "unknown".into(), |d| d.platform.clone()),
        last_seen_at: Some(seen),
        created_at: Utc.timestamp_opt(host.paired_at as i64, 0).single(),
        version: own.and_then(|d| d.version.clone()),
        cursor_sdk_version: info
            .and_then(|i| i.cursor_sdk_version.clone())
            .or_else(|| own.and_then(|d| d.cursor_sdk_version.clone())),
        capabilities,
    }
}

/// Whether paired `host` claims an account device's id with another key.
fn shadows(state: &State, host: &KnownHost) -> bool {
    !host.revoked
        && state
            .account_keys
            .get(&host.id)
            .is_some_and(|key| *key != host.host_key)
}

fn shadowing_hosts(state: &State) -> Vec<String> {
    match &state.store {
        Ok(store) => store
            .list()
            .iter()
            .filter(|h| shadows(state, h))
            .map(|h| h.id.clone())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The devices `host` relays for this engine, from its device list: rows it
/// marks [`capabilities::RELAYED_DEVICE`], other than the host and this
/// engine. Named after the host, since every Windows computer may have an
/// "Ubuntu (WSL)".
fn relayed_rows(host: &KnownHost, own_id: &str, devices: &[Device]) -> Vec<Device> {
    devices
        .iter()
        .filter(|d| d.id != host.id && d.id != own_id)
        .filter(|d| d.supports(capabilities::RELAYED_DEVICE))
        .map(|d| {
            let mut row = d.clone();
            row.name = format!("{} on {}", d.name, host.name);
            add_capability(&mut row, capabilities::DIRECT_LINK_HOST);
            row
        })
        .collect()
}

fn add_capability(device: &mut Device, capability: &str) {
    if !device.supports(capability) {
        device.capabilities.push(capability.to_string());
    }
}

/// The device that owns chat `chat_id` in `overlay`. A chat id two devices
/// both list (a host lying about another's chat) belongs to neither (D-02).
fn chat_device(overlay: &Overlay, chat_id: &str) -> Option<String> {
    only_device(
        overlay
            .chats
            .iter()
            .filter(|c| c.id == chat_id)
            .map(|c| c.device_id.as_str()),
    )
}

/// [`chat_device`] for a project.
fn space_device(overlay: &Overlay, space_id: &str) -> Option<String> {
    only_device(
        overlay
            .spaces
            .iter()
            .filter(|s| s.id == space_id)
            .map(|s| s.device_id.as_str()),
    )
}

fn only_device<'a>(mut devices: impl Iterator<Item = &'a str>) -> Option<String> {
    let first = devices.next()?;
    devices.all(|d| d == first).then(|| first.to_string())
}

/// Whether a device a paired host relays may be listed as `id`: never this
/// engine (`own_id`), a paired host or an account device (D-02).
fn relayed_id_free(state: &State, own_id: &str, id: &str) -> bool {
    id != own_id
        && !state.account_keys.contains_key(id)
        && state
            .store
            .as_ref()
            .map_or(true, |store| store.get(id).is_none())
}

/// The paired host whose link reaches relayed device `id`: the one host that
/// lists it, while its id is free ([`relayed_id_free`]). Relayed ids aren't
/// namespaced under their host on the wire (phones and older engines name a
/// WSL distro by its own engine id), so they are keyed by (host, id) here
/// instead: an id two hosts list routes to neither (D-02).
fn relayed_host<'a>(state: &'a State, own_id: &str, id: &str) -> Option<&'a str> {
    if !relayed_id_free(state, own_id, id) {
        return None;
    }
    let Ok(store) = &state.store else {
        return None;
    };
    let mut hosts = state
        .peers
        .iter()
        .filter(|(host, peer)| host.as_str() != id && peer.rows.relayed.iter().any(|d| d.id == id))
        .filter(|(host, _)| store.get(host).is_some_and(|h| !shadows(state, h)))
        .map(|(host, _)| host.as_str());
    let host = hosts.next()?;
    hosts.next().is_none().then_some(host)
}

/// The paired hosts as one RPC service sees them. The local UI's sees every
/// host and the devices they relay ([`PeerView::all`]); the service paired
/// devices get over Direct Link sees only the hosts this engine relays for
/// them ([`PeerView::relayed`]), and can't manage any.
#[derive(Clone)]
pub struct PeerView {
    peers: Arc<RemotePeers>,
    relayed_only: bool,
    /// Paired devices holding `cloud`: the Cloud computers too (§5.3a).
    cloud: bool,
}

impl PeerView {
    pub fn all(peers: Arc<RemotePeers>) -> PeerView {
        PeerView {
            peers,
            relayed_only: false,
            cloud: false,
        }
    }

    pub fn relayed(peers: Arc<RemotePeers>) -> PeerView {
        PeerView {
            peers,
            relayed_only: true,
            cloud: false,
        }
    }

    /// [`Self::relayed`], plus this engine's Cloud computers: the view of
    /// paired devices that hold `cloud`.
    pub fn relayed_cloud(peers: Arc<RemotePeers>) -> PeerView {
        PeerView {
            peers,
            relayed_only: true,
            cloud: true,
        }
    }

    /// The pinned key of paired host `id`.
    pub fn host_key(&self, id: &str) -> Option<[u8; halterio_remote::KEY_LEN]> {
        self.peers.host_key(id)
    }

    /// Whether `key` is computer `id`'s own, by the account directory or by
    /// this engine's pairing with it. A computer paired with a code calls
    /// under an id its host made up, so its key says which one it is.
    pub fn is_key_of(&self, id: &str, key: &[u8; halterio_remote::KEY_LEN]) -> bool {
        let listed = self.peers.lock().account_keys.get(id).copied();
        listed.or_else(|| self.peers.host_key(id)).as_ref() == Some(key)
    }

    /// Whether this is a view paired devices get ([`Self::relayed`],
    /// [`Self::relayed_cloud`]).
    pub fn relays_only(&self) -> bool {
        self.relayed_only
    }

    /// Whether this view reaches the account's Cloud computers: the local
    /// UI's, and that of paired devices holding `cloud`.
    pub fn reaches_cloud(&self) -> bool {
        !self.relayed_only || self.cloud
    }

    /// Whether device `id` is one of the account's Cloud computers
    /// ([`RemotePeers::is_cloud_computer`]) and this view reaches them.
    pub fn reaches_cloud_computer(&self, id: &str) -> bool {
        self.reaches_cloud() && self.peers.is_cloud_computer(id)
    }

    /// Note the account's Cloud computers, as the edge listed them
    /// ([`RemotePeers::set_cloud_computers`]). The list comes from the edge,
    /// never from a client, so any view may pass it on; it doesn't make any
    /// host a Cloud computer (D-03).
    pub fn set_cloud_computers(&self, list: &halterio_proto::CloudComputers) {
        self.peers.set_cloud_computers(
            list.computers
                .iter()
                .filter(|c| c.state != "deleting")
                .filter_map(|c| c.device_id.clone()),
        );
    }

    /// Whether calls for device `id` go over a link in this view.
    pub fn is_host(&self, id: &str) -> bool {
        if self.relayed_only {
            self.peers.is_relayed(id) || (self.cloud && self.peers.is_cloud_computer(id))
        } else {
            self.peers.reaches(id)
        }
    }

    /// [`RemotePeers::lists_cloud_computer`], whatever this view reaches.
    pub fn lists_cloud_computer(&self, id: &str) -> bool {
        self.peers.lists_cloud_computer(id)
    }

    pub fn client(&self, id: &str) -> Option<Arc<RpcClient>> {
        if !self.is_host(id) {
            return None;
        }
        self.peers.client(id)
    }

    pub fn unreachable(&self, id: &str) -> RpcError {
        self.peers.unreachable(id)
    }

    /// Redial host `id` now (a Cloud computer that was just started).
    pub fn wake(&self, id: &str) {
        if self.is_host(id) {
            self.peers.wake(id);
        }
    }

    pub fn chat_host(&self, chat_id: &str) -> Option<String> {
        chat_device(&self.overlay(), chat_id).or_else(|| {
            self.peers
                .placed_host(chat_id)
                .filter(|host| self.is_host(host))
        })
    }

    /// Whether a call through this view may pair this engine with a Cloud
    /// computer: only the person at it, or the account's own relay. A
    /// paired device's view (Direct Link) never may.
    pub fn may_pair(&self) -> bool {
        !self.relayed_only
    }

    /// See [`RemotePeers::note_placed`].
    pub fn note_placed(&self, chat_id: &str, host: &str) {
        if self.is_host(host) {
            self.peers.note_placed(chat_id, host);
        }
    }

    pub fn space_host(&self, space_id: &str) -> Option<String> {
        space_device(&self.overlay(), space_id)
    }

    pub fn overlay(&self) -> Arc<Overlay> {
        self.tx().borrow().clone()
    }

    pub fn watch_overlay(&self) -> watch::Receiver<Arc<Overlay>> {
        self.tx().subscribe()
    }

    fn tx(&self) -> &watch::Sender<Arc<Overlay>> {
        match (self.relayed_only, self.cloud) {
            (false, _) => &self.peers.overlay_tx,
            (true, false) => &self.peers.relayed_tx,
            (true, true) => &self.peers.relayed_cloud_tx,
        }
    }

    fn manage(&self) -> Result<&Arc<RemotePeers>, RpcError> {
        if self.relayed_only {
            return Err(RpcError::Failed(
                "Remote access is only managed on the device itself".into(),
            ));
        }
        Ok(&self.peers)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<bool, RpcError> {
        self.manage()?.rename(id, name)
    }

    pub fn remove(&self, id: &str) -> Result<bool, RpcError> {
        self.manage()?.remove(id)
    }

    pub async fn dispatch(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        self.manage()?.dispatch(method, params).await
    }

    /// See [`RemotePeers::add_cloud_host`].
    pub fn add_cloud_host(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        self.manage()?.add_cloud_host(params)
    }
}

/// Host lists compare without the clock: nothing here ticks.
fn same_hosts(a: &[HostView], b: &[HostView]) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

fn store_mut(state: &mut State) -> Result<&mut PairedHosts, RpcError> {
    state.store.as_mut().map_err(|err| {
        RpcError::Failed(format!(
            "the paired-computer list can't be read, so it won't be changed: {err}"
        ))
    })
}

/// `host` alone means the default Direct Link port.
fn with_default_port(address: &str) -> String {
    if halterio_remote::client::is_link_url(address) {
        return address.trim().to_string();
    }
    let has_port = match address.rsplit_once(':') {
        // `[v6]:port` or `name:port`; a bare IPv6 address has several colons.
        Some((host, port)) => {
            port.parse::<u16>().is_ok() && (host.ends_with(']') || !host.contains(':'))
        }
        None => false,
    };
    if has_port {
        address.to_string()
    } else if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]:{}", halterio_remote::listener::DEFAULT_PORT)
    } else {
        format!("{address}:{}", halterio_remote::listener::DEFAULT_PORT)
    }
}

async fn sleep_or_wake(delay: Duration, wake: &Notify) {
    tokio::select! {
        _ = tokio::time::sleep(delay) => {}
        _ = wake.notified() => {}
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn failed(err: RemoteError) -> RpcError {
    RpcError::Failed(err.to_string())
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Whether `method` is one of these.
pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::ADD_REMOTE_HOST
            | methods::LIST_REMOTE_HOSTS
            | methods::WATCH_REMOTE_HOSTS
            | methods::REMOVE_REMOTE_HOST
            | methods::LIST_NEARBY_HOSTS
            | methods::WATCH_NEARBY_HOSTS
    )
}

/// `local` with `overlay`'s rows added; a row `local` already has (the host
/// is also an account device) keeps the local one.
pub fn merge_rows<T: Clone>(local: &[T], overlay: &[T], id: impl Fn(&T) -> &str) -> Vec<T> {
    if overlay.is_empty() {
        return local.to_vec();
    }
    let known: std::collections::HashSet<&str> = local.iter().map(&id).collect();
    let mut rows = local.to_vec();
    rows.extend(
        overlay
            .iter()
            .filter(|row| !known.contains(id(row)))
            .cloned(),
    );
    rows
}

/// A watch of `local` merged with the overlay's `pick` rows ([`merge_rows`]).
/// A merge equal to the last one isn't sent.
pub fn merged_watch<T>(
    mut local: watch::Receiver<Vec<T>>,
    mut overlay: watch::Receiver<Arc<Overlay>>,
    pick: fn(&Overlay) -> &Vec<T>,
    id: fn(&T) -> &str,
) -> watch::Receiver<Vec<T>>
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    let merge = move |local: &[T], overlay: &Overlay| merge_rows(local, pick(overlay), id);
    let (tx, rx) = watch::channel(merge(
        &local.borrow_and_update(),
        &overlay.borrow_and_update(),
    ));
    tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = local.changed() => if changed.is_err() { break },
                changed = overlay.changed() => if changed.is_err() { break },
                _ = tx.closed() => break,
            }
            let merged = merge(&local.borrow_and_update(), &overlay.borrow_and_update());
            tx.send_if_modified(|current| {
                if *current == merged {
                    false
                } else {
                    *current = merged;
                    true
                }
            });
            if tx.is_closed() {
                break;
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_merge_equal_to_the_last_is_not_sent() {
        let (local_tx, local) = watch::channel(vec!["a".to_string()]);
        let (overlay_tx, overlay) = watch::channel(Arc::new(Overlay::default()));
        let mut merged = merged_watch(local, overlay, |_| &EMPTY, |s: &String| s.as_str());
        assert_eq!(*merged.borrow_and_update(), ["a"]);
        // The overlay changes, but not the rows this watch picks.
        overlay_tx.send_replace(Arc::new(Overlay::default()));
        local_tx.send_replace(vec!["a".to_string()]);
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!merged.has_changed().unwrap(), "same rows, no frame");
        local_tx.send_replace(vec!["a".to_string(), "b".to_string()]);
        tokio::time::timeout(std::time::Duration::from_secs(2), merged.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*merged.borrow_and_update(), ["a", "b"]);
    }

    static EMPTY: Vec<String> = Vec::new();

    #[test]
    fn a_bare_address_gets_the_default_port() {
        assert_eq!(with_default_port("10.0.0.2"), "10.0.0.2:28655");
        assert_eq!(with_default_port("10.0.0.2:9000"), "10.0.0.2:9000");
        assert_eq!(with_default_port("studio.tail"), "studio.tail:28655");
        assert_eq!(with_default_port("fd7a::1"), "[fd7a::1]:28655");
        assert_eq!(with_default_port("[fd7a::1]:9000"), "[fd7a::1]:9000");
        assert_eq!(
            with_default_port("wss://bx-1-28655.on.boat.dev"),
            "wss://bx-1-28655.on.boat.dev"
        );
    }

    fn known(id: &str, key: u8, addrs: &[&str]) -> KnownHost {
        KnownHost {
            id: id.into(),
            name: "Studio".into(),
            host_key: [key; halterio_remote::KEY_LEN],
            addrs: addrs.iter().map(|a| a.to_string()).collect(),
            scopes: Scopes::computer(),
            paired_at: 0,
            last_connected_at: None,
            revoked: false,
            cloud: Some(false),
        }
    }

    fn seen(id: &str, key: u8, addrs: &[&str]) -> NearbyHost {
        NearbyHost {
            id: id.into(),
            name: "Studio".into(),
            fingerprint: halterio_remote::fingerprint(&[key; halterio_remote::KEY_LEN]),
            addresses: addrs.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn a_chat_just_placed_on_a_host_routes_there_before_its_rows_do() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store
            .add(
                halterio_remote::PairedHost {
                    device_id: "cc-host".into(),
                    name: "Cloud computer".into(),
                    host_key: [1; halterio_remote::KEY_LEN],
                    addrs: vec!["wss://cc.example".into()],
                    scopes: Scopes::computer(),
                },
                0,
            )
            .unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        let view = PeerView::all(peers.clone());
        assert_eq!(view.chat_host("chat-1"), None);
        view.note_placed("chat-1", "cc-host");
        assert_eq!(view.chat_host("chat-1").as_deref(), Some("cc-host"));
        assert_eq!(peers.chat_host("chat-1").as_deref(), Some("cc-host"));
        // Never a device this engine isn't paired with.
        view.note_placed("chat-2", "stranger");
        peers.note_placed("chat-3", "stranger");
        assert_eq!(view.chat_host("chat-2"), None);
        assert_eq!(peers.chat_host("chat-3"), None);
    }

    #[test]
    fn only_adverts_with_the_pinned_key_add_addresses() {
        let host = known("host-1", 1, &["10.0.0.2:28655"]);
        let nearby = [
            seen("host-1", 1, &["10.0.0.2:28655", "10.0.0.7:28655"]),
            // Same id, another key: a reset host, or someone else.
            seen("host-1", 2, &["10.0.0.66:28655"]),
            seen("host-2", 1, &["10.0.0.8:28655"]),
        ];
        assert_eq!(nearby_addrs(&nearby, &host), ["10.0.0.7:28655"]);
        assert!(nearby_addrs(&nearby[1..], &host).is_empty());
    }

    #[tokio::test]
    async fn nearby_hosts_say_whether_they_are_paired() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store
            .add(
                halterio_remote::PairedHost {
                    device_id: "host-1".into(),
                    name: "Studio".into(),
                    host_key: [1; halterio_remote::KEY_LEN],
                    addrs: vec!["10.0.0.2:28655".into()],
                    scopes: Scopes::computer(),
                },
                0,
            )
            .unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        let mut woken = HashMap::new();
        peers.saw_nearby(
            vec![
                seen("host-1", 1, &["10.0.0.7:28655"]),
                seen("host-2", 3, &["10.0.0.8:28655"]),
            ],
            &mut woken,
        );
        let listed = match peers
            .dispatch(methods::LIST_NEARBY_HOSTS, json!({}))
            .await
            .unwrap()
        {
            RpcReply::Value(value) => value,
            RpcReply::Stream(_) => panic!("a list is a value"),
        };
        let hosts = listed["hosts"].as_array().unwrap();
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0]["id"], "host-1");
        assert_eq!(hosts[0]["paired"], true);
        assert_eq!(hosts[0]["addresses"], json!(["10.0.0.7:28655"]));
        assert_eq!(hosts[1]["paired"], false);
        assert_eq!(
            peers.nearby_for(&peers.known("host-1").unwrap()),
            ["10.0.0.7:28655"]
        );
        // Not started, so there is no peer task to wake.
        assert!(woken.is_empty());
    }

    fn paired(id: &str, key: u8) -> halterio_remote::PairedHost {
        halterio_remote::PairedHost {
            device_id: id.into(),
            name: id.into(),
            host_key: [key; halterio_remote::KEY_LEN],
            addrs: vec!["10.0.0.2:28655".into()],
            scopes: Scopes::computer(),
        }
    }

    fn relayed_row(id: &str) -> Device {
        Device {
            id: id.into(),
            name: "Ubuntu (WSL)".into(),
            platform: "linux".into(),
            last_seen_at: None,
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: vec![capabilities::RELAYED_DEVICE.into()],
        }
    }

    fn chat_row(id: &str, device_id: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": device_id, "archived": false,
            "createdAt": "2026-11-26T00:00:00Z",
        }))
        .unwrap()
    }

    /// What host `host` showed last: `relayed` devices, and `chats`.
    fn show(peers: &RemotePeers, host: &str, relayed: &[&str], chats: &[(&str, &str)]) {
        let mut state = peers.lock();
        let peer = state.peers.entry(host.into()).or_insert_with(Peer::new);
        peer.rows.relayed = relayed.iter().map(|id| relayed_row(id)).collect();
        peer.rows.chats = chats.iter().map(|(id, d)| chat_row(id, d)).collect();
        peers.publish(&state);
    }

    /// Security review 2026-11-26, D-02: relayed rows are keyed by the host
    /// that lists them. An id two hosts both relay belongs to neither (no
    /// call is routed to the one that happens to come first), and neither do
    /// its chats; the host that lists it alone gets it back.
    #[test]
    fn a_relayed_id_two_hosts_list_routes_to_neither() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store.add(paired("windows", 1), 0).unwrap();
        store.add(paired("mallory", 2), 0).unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        let view = PeerView::all(peers.clone());

        show(&peers, "windows", &["distro"], &[("c1", "distro")]);
        assert_eq!(peers.link_for("distro").as_deref(), Some("windows"));
        assert_eq!(view.chat_host("c1").as_deref(), Some("distro"));

        show(&peers, "mallory", &["distro"], &[("c1", "distro")]);
        assert_eq!(peers.link_for("distro"), None);
        assert!(!peers.reaches("distro"));
        assert!(peers.client("distro").is_none());
        assert_eq!(view.chat_host("c1"), None);
        let overlay = peers.overlay();
        assert!(overlay.devices.iter().all(|d| d.id != "distro"));
        assert!(overlay.chats.iter().all(|c| c.id != "c1"));

        show(&peers, "mallory", &[], &[]);
        assert_eq!(peers.link_for("distro").as_deref(), Some("windows"));
        assert_eq!(view.chat_host("c1").as_deref(), Some("distro"));
    }

    /// D-02: a chat id two hosts both list (one of them lying about it) is
    /// routed to neither.
    #[test]
    fn a_chat_id_two_hosts_list_routes_to_neither() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store.add(paired("studio", 1), 0).unwrap();
        store.add(paired("mallory", 2), 0).unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        show(&peers, "studio", &[], &[("c1", "studio")]);
        assert_eq!(peers.chat_host("c1").as_deref(), Some("studio"));
        show(&peers, "mallory", &[], &[("c1", "mallory")]);
        assert_eq!(peers.chat_host("c1"), None);
    }

    /// D-02: a relayed row whose id the account directory lists later (or
    /// that another host is paired as) stops routing as soon as that's
    /// known, not only when the host next sends its devices.
    #[test]
    fn a_relayed_id_the_account_takes_later_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store.add(paired("windows", 1), 0).unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        show(&peers, "windows", &["laptop"], &[("c1", "laptop")]);
        assert!(peers.reaches("laptop"));
        peers.set_account_devices(HashMap::from([(
            "laptop".to_string(),
            [9; halterio_remote::KEY_LEN],
        )]));
        assert!(!peers.reaches("laptop"));
        assert_eq!(peers.chat_host("c1"), None);
        assert!(peers.overlay().devices.iter().all(|d| d.id != "laptop"));
    }

    /// Security review 2026-11-26, D-03: the edge's list (whose device ids a
    /// Cloud computer reports itself) never makes a host a Cloud computer.
    /// Only a host this engine paired through its Cloud pairing path is one.
    #[test]
    fn only_a_host_paired_as_a_cloud_computer_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store.add(paired("laptop", 1), 0).unwrap();
        store.add_cloud(paired("cc-box", 2), 0).unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        // The box listed the laptop's id as its own.
        peers.set_cloud_computers(["laptop".to_string(), "cc-box".to_string()]);
        assert!(!peers.is_cloud_computer("laptop"));
        assert_eq!(peers.relay_kind("laptop"), None);
        assert!(peers.is_cloud_computer("cc-box"));
        assert_eq!(
            peers.relay_kind("cc-box"),
            Some(halterio_remote::Relayed::CloudComputer)
        );
        // Without the edge's list (signed out, or it failed) it still is.
        peers.set_cloud_computers(Vec::new());
        assert!(peers.is_cloud_computer("cc-box"));
        assert!(!PeerView::relayed(peers.clone()).is_host("cc-box"));
        assert!(PeerView::relayed_cloud(peers.clone()).is_host("cc-box"));
        assert!(!PeerView::relayed_cloud(peers).is_host("laptop"));
    }

    /// D-03 upgrade: a Cloud computer paired before the mark existed is
    /// marked once both the edge's list and the account directory say so,
    /// with the key this engine pinned; anything else stays unmarked.
    #[test]
    fn hosts_paired_before_the_mark_are_marked_from_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairedHosts::load(dir.path()).unwrap();
        store.add(paired("cc-old", 2), 0).unwrap();
        store.add(paired("cc-other-key", 3), 0).unwrap();
        store.add(paired("laptop", 4), 0).unwrap();
        // Written by a build without the mark: no `cloud` field at all.
        let path = halterio_remote::hosts::hosts_path(dir.path());
        let mut file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for host in file["hosts"].as_array_mut().unwrap() {
            host.as_object_mut().unwrap().remove("cloud");
        }
        std::fs::write(&path, file.to_string()).unwrap();

        let peers = RemotePeers::new(dir.path(), "me");
        let key = |k: u8| [k; halterio_remote::KEY_LEN];
        peers.set_cloud_computers(["cc-old".into(), "cc-other-key".into(), "laptop".into()]);
        // The edge's list alone marks nothing.
        assert!(!peers.is_cloud_computer("cc-old"));
        peers.set_directory_cloud_computers(HashMap::from([
            ("cc-old".to_string(), key(2)),
            ("cc-other-key".to_string(), key(9)),
        ]));
        assert!(peers.is_cloud_computer("cc-old"));
        assert!(!peers.is_cloud_computer("cc-other-key"));
        assert!(!peers.is_cloud_computer("laptop"));
        // The mark is saved.
        let reloaded = RemotePeers::new(dir.path(), "me");
        assert!(reloaded.is_cloud_computer("cc-old"));
        assert!(!reloaded.is_cloud_computer("laptop"));
    }

    #[test]
    fn local_rows_win_over_the_overlay() {
        let local = vec![("a", 1), ("b", 1)];
        let overlay = vec![("b", 2), ("c", 2)];
        let merged = merge_rows(&local, &overlay, |row| row.0);
        assert_eq!(merged, vec![("a", 1), ("b", 1), ("c", 2)]);
    }
}
