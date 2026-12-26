//! The account device directory on this engine
//! (docs/design/one-connection-model.md §3, P1).
//!
//! While signed in, this engine
//!
//! - **publishes** its own entry (`GET`/`POST /account/devices`): its device
//!   id, name, platform, Direct Link key and signing key, with a proof signed
//!   by the signing key, and the addresses Direct Link listens on while remote
//!   access is on. An unchanged entry isn't sent again;
//! - **watches** the directory: the registry room pushes a `devices` frame when
//!   it changes, and every (re)join reads it again (no polling);
//! - **mirrors** it into the Direct Link paired devices
//!   ([`RemoteAccess::set_account_devices`]) as `origin: account` devices with
//!   their kind's default scopes, so a signed-in phone or computer resumes
//!   Direct Link here with its own key and no QR code. A device that is
//!   revoked or leaves the directory loses its live sessions;
//! - **guards ids**: a paired host or a relayed row can't take an account
//!   device's id with another key ([`RemotePeers::set_account_devices`], D-02).
//!
//! The last directory read is kept in `remote/account-devices.json`, so the
//! id guard holds from the start, before the edge answers.
//!
//! A Cloud computer runs it **mirror-only** ([`AccountDevices::mirror_only`],
//! `cloud_computer_link.rs`): it reads the directory with its own narrow
//! token and mirrors it, but publishes nothing (its entry is the edge's,
//! pinned at its first pairing, D-06) and revokes nothing in the account (a
//! revoke in its Settings ends that device's access to it only).
//!
//! With account lock on (P5, [`lock`]), only entries with a valid approval
//! chain mirror, against the lock record this engine pinned
//! (`remote/account-lock.json`): the edge can't add a key on its own word,
//! or turn the lock off. Entries it stops listing still close their sessions.
//!
//! While the lock is on, the host's code pairings follow it too
//! ([`RemoteAccess::set_lock_guard`], EC-1): a key it holds back can't pair,
//! and a Cloud computer pairs only approved keys. A Cloud computer's entry
//! (kind `cloud`) gets no scopes here (RC-4, F3-10): a Cloud computer never
//! dials another computer.
//!
//! A device new on the account rings a desktop banner on desktop engines
//! ("New device on your account", RC-7, design §6), and Settings → Remote
//! access lists the devices added in the last week.
//!
//! The directory's live keys also go to [`DirectoryKeys`]: this engine dials
//! another computer through the relay with Direct Link (`dl` frames, Noise end
//! to end, P2) when that computer advertises `relay-noise-v1`
//! ([`crate::EngineCore::relay_dialer`]). An edge without the directory
//! (older or self-hosted) answers 404; the engine then keeps QR pairing only,
//! and plaintext relay frames.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use halterio_remote::account_lock::{Approval, ChainEntry, LockPin, LockRecord, Refusal};
use halterio_remote::{
    AccountEntry, AccountKind, Identity, KEY_LEN, LockGuard, directory_proof_message,
};
use std::time::Instant;
use halterio_rpc::TokenSource;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::remote_host::{AccountDirectory, RemoteAccess};
use crate::remote_peers::RemotePeers;

/// File name inside `{data_dir}/remote/`.
pub const LOCAL_COPY_FILE: &str = "account-devices.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// What the edge keeps of an entry (`edge/src/account-devices.ts`).
const MAX_ADDRESSES: usize = 8;
const MAX_NAME: usize = 64;
const RETRY_FIRST: Duration = Duration::from_secs(15);
const RETRY_CAP: Duration = Duration::from_secs(600);

/// One directory entry, as the edge lists it (`edge/src/account-devices.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryDevice {
    pub device_id: String,
    pub kind: AccountKind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub platform: String,
    pub public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<String>,
    /// It revoked itself with a signature (sign-out): it may sign in again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_revoked: bool,
    /// How many times the id joined the account (1 when absent).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub admission: u64,
    /// Its approval, while account lock is on (P5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<Approval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<i64>,
}

fn one() -> u64 {
    1
}

fn is_one(n: &u64) -> bool {
    *n == 1
}

impl DirectoryDevice {
    fn key(&self) -> Option<[u8; KEY_LEN]> {
        decode_key(&self.public_key)
    }

    /// The entry as the approval chain reads it.
    pub fn chain(&self) -> ChainEntry {
        ChainEntry {
            device_id: self.device_id.clone(),
            kind: self.kind.name().to_string(),
            public_key: self.public_key.clone(),
            signing_key: self.signing_key.clone(),
            admission: self.admission.max(1),
            approved_by: self.approved_by.clone(),
            revoked: self.revoked_at.is_some(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    user_id: String,
    #[serde(deserialize_with = "known_entries")]
    devices: Vec<DirectoryDevice>,
    /// The account lock record, when one was ever set (P5).
    #[serde(default)]
    lock: Option<LockRecord>,
    /// `new` or `existing`: the lock prompt is due.
    #[serde(default)]
    lock_offer: Option<String>,
    /// The devices that can act on the prompt (F3-5).
    #[serde(default)]
    lock_offer_to: Option<Vec<String>>,
}

/// The edge's lock prompt, as one read listed it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Offer {
    pub(crate) offer: Option<String>,
    pub(crate) to: Option<Vec<String>>,
}

impl Listing {
    fn offer(&self) -> Offer {
        Offer {
            offer: self.lock_offer.clone(),
            to: self.lock_offer_to.clone(),
        }
    }
}

/// The entries this engine can read. One of a kind it doesn't know yet (a
/// newer edge's) is skipped, not the whole directory: the rest still mirror.
fn known_entries<'de, D>(deserializer: D) -> Result<Vec<DirectoryDevice>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Publish<'a> {
    device_id: &'a str,
    kind: &'static str,
    name: &'a str,
    platform: &'a str,
    public_key: String,
    signing_key: String,
    addresses: &'a [String],
    proof: String,
}

/// The account directory's live (unrevoked) Direct Link keys by device id,
/// as last read, and its signing keys (signed rows, §5.2). Clones share them.
#[derive(Clone, Default)]
pub struct DirectoryKeys(
    Arc<std::sync::RwLock<HashMap<String, [u8; KEY_LEN]>>>,
    crate::signed_rows::DirectorySigners,
);

impl DirectoryKeys {
    /// `device_id`'s key, while the directory lists it unrevoked.
    pub fn get(&self, device_id: &str) -> Option<[u8; KEY_LEN]> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(device_id)
            .copied()
    }

    pub fn set(&self, keys: HashMap<String, [u8; KEY_LEN]>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = keys;
    }

    /// The directory's signing keys, for the signed-row check.
    pub fn signers(&self) -> &crate::signed_rows::DirectorySigners {
        &self.1
    }
}

/// This engine as the directory should list it.
#[derive(Clone, Debug)]
pub struct Me {
    pub device_id: String,
    pub name: String,
    pub platform: String,
}

/// Why the last read didn't go through.
#[derive(Debug)]
enum SyncError {
    /// No bearer: wait for a sign-in.
    SignedOut,
    /// The edge has no directory (older or self-hosted), or refused this
    /// token kind: nothing to do until the sign-in changes.
    Unsupported(u16),
    /// Try again later.
    Failed(String),
}

pub struct AccountDevices {
    edge_url: String,
    token: Arc<dyn TokenSource>,
    http: reqwest::Client,
    me: Me,
    identity: Identity,
    data_dir: PathBuf,
    remote: Arc<RemoteAccess>,
    peers: Arc<RemotePeers>,
    /// The directory as last read.
    devices: Mutex<Vec<DirectoryDevice>>,
    /// Its live keys, for dialing through the relay.
    keys: DirectoryKeys,
    /// Publishes this engine's entry and revokes in the account. Off on a
    /// Cloud computer ([`Self::mirror_only`]).
    publishes: bool,
    /// The account lock as this engine pinned it, and what the edge said.
    lock_state: Mutex<lock::LockState>,
    /// What Settings → Remote access shows of the lock.
    status: watch::Sender<lock::LockStatus>,
    /// How many device banners rang lately (F3-12).
    banners: Mutex<BannerBudget>,
}

impl AccountDevices {
    pub fn new(
        edge_url: &str,
        token: Arc<dyn TokenSource>,
        me: Me,
        data_dir: &Path,
        remote: Arc<RemoteAccess>,
        peers: Arc<RemotePeers>,
    ) -> Result<Arc<AccountDevices>, halterio_remote::RemoteError> {
        Self::with_keys(
            edge_url,
            token,
            me,
            data_dir,
            remote,
            peers,
            DirectoryKeys::default(),
        )
    }

    /// [`Self::new`], keeping the directory's live keys in `keys`.
    pub fn with_keys(
        edge_url: &str,
        token: Arc<dyn TokenSource>,
        me: Me,
        data_dir: &Path,
        remote: Arc<RemoteAccess>,
        peers: Arc<RemotePeers>,
        keys: DirectoryKeys,
    ) -> Result<Arc<AccountDevices>, halterio_remote::RemoteError> {
        Self::build(edge_url, token, me, data_dir, remote, peers, keys, true)
    }

    /// A Cloud computer's view of the directory: read and mirrored like
    /// [`Self::with_keys`], but this engine never publishes an entry (the
    /// edge publishes a Cloud computer's, from the key its machine reported
    /// first) and never revokes one in the account.
    pub fn mirror_only(
        edge_url: &str,
        token: Arc<dyn TokenSource>,
        me: Me,
        data_dir: &Path,
        remote: Arc<RemoteAccess>,
        peers: Arc<RemotePeers>,
        keys: DirectoryKeys,
    ) -> Result<Arc<AccountDevices>, halterio_remote::RemoteError> {
        Self::build(edge_url, token, me, data_dir, remote, peers, keys, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        edge_url: &str,
        token: Arc<dyn TokenSource>,
        me: Me,
        data_dir: &Path,
        remote: Arc<RemoteAccess>,
        peers: Arc<RemotePeers>,
        keys: DirectoryKeys,
        publishes: bool,
    ) -> Result<Arc<AccountDevices>, halterio_remote::RemoteError> {
        let identity = Identity::load_or_create(data_dir)?;
        let directory = Arc::new(AccountDevices {
            edge_url: edge_url.trim_end_matches('/').to_string(),
            token,
            http: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            me,
            identity,
            data_dir: data_dir.to_path_buf(),
            remote,
            peers,
            devices: Mutex::new(Vec::new()),
            keys,
            publishes,
            lock_state: Mutex::new(lock::LockState::load(data_dir)),
            status: watch::Sender::new(lock::LockStatus::default()),
            banners: Mutex::new(BannerBudget::default()),
        });
        // The id guard holds from the start, before the edge answers.
        if let Some(saved) = load_local_copy(data_dir) {
            let trusted = directory.trusted_now(&saved);
            directory.keys.set(live_keys(&trusted));
            directory
                .keys
                .signers()
                .set(crate::signed_rows::directory_signers(&trusted));
            directory.peers.set_account_devices(live_keys(&trusted));
            directory
                .peers
                .set_directory_cloud_computers(cloud_keys(&trusted));
            *directory.lock() = saved;
        }
        // F3-9: pairings follow the pinned lock from the start too, with or
        // without a saved copy (none: nothing listed is trusted yet).
        let guard = directory.guard_now(&directory.devices());
        directory.remote.preset_lock_guard(guard);
        if publishes {
            directory.remote.set_directory(directory.clone());
        }
        Ok(directory)
    }

    /// Keep the directory in step until the engine stops: read it now, then
    /// again on every nudge from the registry room (`changes`), every change
    /// of the Direct Link addresses and every sign-in change, retrying a
    /// failed read with a backoff.
    pub fn spawn(
        self: &Arc<Self>,
        mut changes: watch::Receiver<u64>,
    ) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            let mut addrs = this.remote.watch_addresses();
            let mut tokens = this.token.subscribe();
            let mut retry = RETRY_FIRST;
            loop {
                let wait_retry = match this.sync().await {
                    Ok(()) => {
                        retry = RETRY_FIRST;
                        None
                    }
                    Err(SyncError::SignedOut) => None,
                    Err(SyncError::Unsupported(status)) => {
                        tracing::info!(
                            status,
                            "account devices: this edge has no device directory"
                        );
                        None
                    }
                    Err(SyncError::Failed(err)) => {
                        tracing::warn!(error = %err, retry_s = retry.as_secs(), "account devices: sync failed");
                        let wait = retry;
                        retry = (retry * 2).min(RETRY_CAP);
                        Some(wait)
                    }
                };
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return },
                    changed = addrs.changed() => if changed.is_err() { return },
                    _ = token_changed(&mut tokens) => {}
                    _ = sleep_or_forever(wait_retry) => {}
                }
            }
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<DirectoryDevice>> {
        self.devices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The directory as last read.
    pub fn devices(&self) -> Vec<DirectoryDevice> {
        self.lock().clone()
    }

    /// Read the directory, publish this engine's entry if it isn't listed as
    /// it should be, and mirror the rest.
    async fn sync(&self) -> Result<(), SyncError> {
        let bearer = self.token.token().await.map_err(|_| SyncError::SignedOut)?;
        let listing: Listing = self
            .call(reqwest::Method::GET, "/account/devices", &bearer, None)
            .await
            .inspect_err(|err| {
                if matches!(err, SyncError::Unsupported(_)) {
                    self.status.send_modify(|s| s.available = false);
                }
            })?;
        let offer = listing.offer();
        let mut devices = listing.devices;
        if !self.publishes {
            self.apply(&listing.user_id, devices, listing.lock, offer)
                .await;
            return Ok(());
        }
        // As the edge keeps them: at most 8, so an unchanged entry compares equal.
        let addrs: Vec<String> = self
            .remote
            .watch_addresses()
            .borrow()
            .iter()
            .take(MAX_ADDRESSES)
            .cloned()
            .collect();
        let own = devices
            .iter()
            .find(|d| d.device_id == self.me.device_id)
            .cloned();
        let was_live = self
            .devices()
            .iter()
            .any(|d| d.device_id == self.me.device_id && d.revoked_at.is_none());
        if let Some(own) = own.as_ref().filter(|o| {
            was_live && o.revoked_at.is_some() && !o.self_revoked
        }) {
            let by = own
                .revoked_by
                .as_deref()
                .and_then(|id| devices.iter().find(|d| d.device_id == id));
            self.ring(vec![this_computer_removed_banner(by)]);
        }
        match own {
            // It signed itself out: signing in again is a new admission
            // (approved again while the lock is on).
            Some(own)
                if own.revoked_at.is_some()
                    && own.self_revoked
                    && own.key() == Some(*self.identity.public_key()) =>
            {
                self.publish(&listing.user_id, &bearer, &addrs, &mut devices)
                    .await?
            }
            // Another device removed it: that's final, lock on or off (the
            // person's answer to a stolen computer). It never publishes again.
            Some(own) if own.revoked_at.is_some() => {
                tracing::info!("account devices: this computer was removed from the account");
            }
            Some(own) if own.key() != Some(*self.identity.public_key()) => {
                tracing::warn!("account devices: the directory lists this id with another key");
            }
            Some(own) if self.lists_me(&own, &addrs) => {}
            _ => {
                self.publish(&listing.user_id, &bearer, &addrs, &mut devices)
                    .await?
            }
        }
        self.apply(&listing.user_id, devices, listing.lock, offer)
            .await;
        Ok(())
    }

    /// This computer's name as the directory keeps it.
    fn name(&self) -> String {
        let name: String = self.me.name.trim().chars().take(MAX_NAME).collect();
        if name.is_empty() {
            "Device".into()
        } else {
            name
        }
    }

    fn lists_me(&self, own: &DirectoryDevice, addrs: &[String]) -> bool {
        own.kind == AccountKind::Computer
            && own.name == self.name()
            && own.platform == self.me.platform
            && own.addresses == addrs
            && own.signing_key.as_deref()
                == Some(&*URL_SAFE_NO_PAD.encode(self.identity.signing().public_key()))
    }

    async fn publish(
        &self,
        user_id: &str,
        bearer: &str,
        addrs: &[String],
        devices: &mut Vec<DirectoryDevice>,
    ) -> Result<(), SyncError> {
        let public = *self.identity.public_key();
        let signing = self.identity.signing().public_key();
        let kind = AccountKind::Computer.name();
        let proof = self.identity.signing().sign(
            directory_proof_message(user_id, &self.me.device_id, kind, &public, &signing)
                .as_bytes(),
        );
        let name = self.name();
        let body = Publish {
            device_id: &self.me.device_id,
            kind,
            name: &name,
            platform: &self.me.platform,
            public_key: URL_SAFE_NO_PAD.encode(public),
            signing_key: URL_SAFE_NO_PAD.encode(signing),
            addresses: addrs,
            proof: URL_SAFE_NO_PAD.encode(proof),
        };
        #[derive(Deserialize)]
        struct Published {
            device: DirectoryDevice,
        }
        let published: Published = self
            .call(
                reqwest::Method::POST,
                "/account/devices",
                bearer,
                Some(serde_json::to_value(&body).expect("publish serializes")),
            )
            .await?;
        tracing::info!(
            addresses = addrs.len(),
            "account devices: published this computer"
        );
        devices.retain(|d| d.device_id != self.me.device_id);
        devices.push(published.device);
        Ok(())
    }

    /// Mirror `devices` into the Direct Link store and the id guard: all of
    /// them while the account lock is off, only those it approves while on
    /// (after re-approving the ones an approver's sign-out orphaned).
    async fn apply(
        &self,
        user_id: &str,
        mut devices: Vec<DirectoryDevice>,
        offered: Option<LockRecord>,
        offer: Offer,
    ) {
        let before = self.devices();
        let approved = self
            .apply_lock(user_id, &mut devices, offered, offer, &before)
            .await;
        let trusted: Vec<DirectoryDevice> = match &approved {
            None => devices.clone(),
            Some(ids) => devices
                .iter()
                .filter(|d| d.revoked_at.is_some() || ids.contains(&d.device_id))
                .cloned()
                .collect(),
        };
        let guard = approved
            .as_ref()
            .map(|ids| lock_guard(&devices, ids, &self.me.device_id));
        self.remote.set_lock_guard(guard).await;
        self.mirror(&trusted).await;
        if self.publishes {
            let mut banners = new_device_banners(
                &new_devices(&before, &devices, &self.me.device_id),
                approved.as_ref(),
                &devices,
            );
            banners.extend(removed_device_banners(
                &removed_devices(&before, &devices, &self.me.device_id),
                &devices,
            ));
            self.ring(banners);
        }
        save_local_copy(&self.data_dir, &devices);
        *self.lock() = devices;
    }

    /// Device banners (RC-7, F3-12): new devices, removed ones and this
    /// computer's removal, linked to Settings → Remote access, at most
    /// [`BANNERS_PER_HOUR`] an hour and then one summary. Desktop engines
    /// only, under the app's banner settings.
    fn ring(&self, banners: Vec<(String, String)>) {
        if banners.is_empty()
            || !crate::desktop_notify::enabled()
            || !crate::desktop_notify::banners_enabled(&self.data_dir)
        {
            return;
        }
        let banners = self
            .banners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(banners, Instant::now());
        for (title, body) in banners {
            tracing::info!(title, "account devices: new device banner");
            crate::notify_hook::post(
                &self.data_dir,
                crate::notify_hook::Kind::Notice,
                &title,
                &body,
                Some(halterio_notify::ACCOUNT_DEVICES_TARGET),
            );
        }
    }

    /// Hand `trusted` to the Direct Link store, the dialer and the id guard.
    async fn mirror(&self, trusted: &[DirectoryDevice]) {
        let devices = trusted;
        let entries = mirror_entries(devices, &self.me.device_id);
        match self.remote.set_account_devices(entries).await {
            Ok(sync) if !sync.is_empty() => tracing::info!(
                added = sync.added.len(),
                revoked = sync.revoked.len(),
                removed = sync.removed.len(),
                "account devices: mirrored"
            ),
            Ok(_) => {}
            Err(err) => tracing::warn!(error = %err, "account devices: mirroring failed"),
        }
        self.keys.set(live_keys(devices));
        self.keys
            .signers()
            .set(crate::signed_rows::directory_signers(devices));
        self.peers.set_account_devices(live_keys(devices));
        self.peers
            .set_directory_cloud_computers(cloud_keys(devices));
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        bearer: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, SyncError> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.edge_url))
            .bearer_auth(bearer);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|err| SyncError::Failed(err.to_string()))?;
        let status = response.status();
        if status.is_success() {
            return response
                .json()
                .await
                .map_err(|err| SyncError::Failed(err.to_string()));
        }
        let code = status.as_u16();
        let text = response.text().await.unwrap_or_default();
        match code {
            401 => Err(SyncError::SignedOut),
            403 | 404 | 501 => Err(SyncError::Unsupported(code)),
            _ => Err(SyncError::Failed(format!(
                "{code}: {}",
                text.chars().take(300).collect::<String>()
            ))),
        }
    }
}

#[async_trait::async_trait]
impl AccountDirectory for AccountDevices {
    async fn revoke(&self, device_id: &str) -> Result<(), String> {
        let bearer = self
            .token
            .token()
            .await
            .map_err(|_| "you're signed out of Halterio".to_string())?;
        let path = format!("/account/devices/{}/revoke", urlencode(device_id));
        let body = self.revocation(device_id);
        match self
            .call::<serde_json::Value>(reqwest::Method::POST, &path, &bearer, Some(body))
            .await
        {
            // Gone already, or an edge without the directory: nothing to remove.
            Ok(_) | Err(SyncError::Unsupported(404)) => {}
            Err(SyncError::SignedOut) => return Err("you're signed out of Halterio".into()),
            Err(SyncError::Unsupported(code)) => {
                return Err(format!("the server refused ({code})"));
            }
            Err(SyncError::Failed(err)) => return Err(err),
        }
        let mut devices = self.devices();
        if let Some(d) = devices.iter_mut().find(|d| d.device_id == device_id) {
            d.revoked_at
                .get_or_insert(chrono::Utc::now().timestamp_millis());
            d.addresses.clear();
        }
        let user_id = self.user_id();
        if let Some(user_id) = user_id {
            // Devices the revoked one approved: re-approve those this
            // computer trusted, before it drops them.
            let (offered, offer) = {
                let state = self
                    .lock_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                (
                    state.offered.clone(),
                    Offer {
                        offer: state.offer.clone(),
                        to: state.offer_to.clone(),
                    },
                )
            };
            self.apply(&user_id, devices, offered, offer).await;
        } else {
            self.mirror(&devices).await;
            *self.lock() = devices;
        }
        Ok(())
    }

    async fn lock_status(&self) -> lock::LockStatus {
        self.status.borrow().clone()
    }

    fn watch_lock(&self) -> watch::Receiver<lock::LockStatus> {
        self.status.subscribe()
    }

    async fn lock_change(&self, change: lock::LockChange) -> Result<lock::LockChanged, String> {
        self.change_lock(change).await
    }

    async fn revoke_self(&self) {
        self.sign_out_of_directory().await;
    }

    async fn approve_cloud(&self, device_id: &str, host_key: &[u8; KEY_LEN]) {
        self.approve_cloud_computer(device_id, host_key).await;
    }
}

/// The entries a host mirrors: everyone but itself, with a key that parses.
fn mirror_entries(devices: &[DirectoryDevice], own_id: &str) -> Vec<AccountEntry> {
    devices
        .iter()
        .filter(|d| d.device_id != own_id)
        .filter_map(|d| {
            let key = d.key()?;
            Some(AccountEntry {
                id: d.device_id.clone(),
                kind: d.kind,
                name: d.name.clone(),
                platform: d.platform.clone(),
                public_key: key,
                revoked: d.revoked_at.is_some(),
                admission: d.admission.max(1),
            })
        })
        .collect()
}

/// What the account lock lets this host pair (EC-1): the keys of the live
/// entries it approves, and of those it holds back.
fn lock_guard(
    devices: &[DirectoryDevice],
    approved: &std::collections::BTreeSet<String>,
    own_id: &str,
) -> LockGuard {
    let mut guard = LockGuard::default();
    for d in devices
        .iter()
        .filter(|d| d.revoked_at.is_none() && d.device_id != own_id)
    {
        let Some(key) = d.key() else { continue };
        if approved.contains(&d.device_id) {
            guard.trusted.insert(key);
        } else {
            guard.held.insert(key);
        }
    }
    guard
}

/// The devices `current` lists live that `before` didn't (or listed revoked,
/// or with an older admission): new on the account. Nothing on a first read
/// (`before` empty), nothing for this computer, and no Cloud computers (the
/// person made those, and they reach nothing on their own, RC-4).
fn new_devices<'a>(
    before: &[DirectoryDevice],
    current: &'a [DirectoryDevice],
    own_id: &str,
) -> Vec<&'a DirectoryDevice> {
    if before.is_empty() {
        return Vec::new();
    }
    current
        .iter()
        .filter(|d| d.revoked_at.is_none() && d.device_id != own_id && d.kind != AccountKind::Cloud)
        .filter(|d| {
            !before.iter().any(|b| {
                b.device_id == d.device_id && b.revoked_at.is_none() && b.admission >= d.admission
            })
        })
        .collect()
}

const BANNER_WHERE: &str = "Settings \u{2192} Remote access";

/// "a phone", "a computer": what a banner calls a device before its name.
fn kind_phrase(kind: AccountKind) -> &'static str {
    match kind {
        AccountKind::Phone => "A phone",
        AccountKind::Browser => "A browser",
        AccountKind::Cloud => "A Cloud computer",
        AccountKind::Computer => "A computer",
    }
}

/// A device's name for a banner: in quotes, after fixed text, so a name
/// can't pass for the banner's own words (F3-12).
fn quoted(d: &DirectoryDevice) -> String {
    match d.name.trim() {
        "" => "\u{201c}Device\u{201d}".to_string(),
        name => format!("\u{201c}{name}\u{201d}"),
    }
}

/// Whether another live device of `devices` has `d`'s name (F3-12).
pub(crate) fn name_clash(d: &DirectoryDevice, devices: &[DirectoryDevice]) -> bool {
    let name = d.name.trim().to_lowercase();
    !name.is_empty()
        && devices.iter().any(|o| {
            o.device_id != d.device_id
                && o.revoked_at.is_none()
                && o.name.trim().to_lowercase() == name
        })
}

/// The banners for `new` devices: one each, or one for all when more than
/// three arrive at once. A device the lock holds back "wants to join". The
/// text is fixed and the name quoted; a name another device has too is
/// flagged (F3-12).
fn new_device_banners(
    new: &[&DirectoryDevice],
    approved: Option<&std::collections::BTreeSet<String>>,
    devices: &[DirectoryDevice],
) -> Vec<(String, String)> {
    if new.len() > 3 {
        return vec![(
            format!("{} new devices on your account", new.len()),
            format!("Check them in {BANNER_WHERE}, and remove any that aren\u{2019}t yours."),
        )];
    }
    new.iter()
        .map(|d| {
            let clash = if name_clash(d, devices) {
                " Another of your devices has the same name."
            } else {
                ""
            };
            let named = format!("{} named {}", kind_phrase(d.kind), quoted(d));
            if approved.is_some_and(|ids| !ids.contains(&d.device_id)) {
                (
                    "A device wants to join your account".to_string(),
                    format!(
                        "{named}, code {}.{clash} Approve or deny it in {BANNER_WHERE}.",
                        d.chain().join_code()
                    ),
                )
            } else {
                (
                    "New device on your account".to_string(),
                    format!(
                        "{named} signed in.{clash} If it isn\u{2019}t yours, remove it in {BANNER_WHERE}."
                    ),
                )
            }
        })
        .collect()
}

/// The devices `before` listed live that `current` lists as removed by
/// another device (not signed out, not this computer, not a Cloud computer,
/// which goes when the person deletes it).
fn removed_devices<'a>(
    before: &[DirectoryDevice],
    current: &'a [DirectoryDevice],
    own_id: &str,
) -> Vec<&'a DirectoryDevice> {
    current
        .iter()
        .filter(|d| {
            d.revoked_at.is_some()
                && !d.self_revoked
                && d.device_id != own_id
                && d.kind != AccountKind::Cloud
        })
        .filter(|d| {
            before
                .iter()
                .any(|b| b.device_id == d.device_id && b.revoked_at.is_none())
        })
        .collect()
}

/// "A device was removed from your account" (F3-12): what a token holder
/// clearing the way for a lock of its own looks like to the person.
fn removed_device_banners(
    removed: &[&DirectoryDevice],
    devices: &[DirectoryDevice],
) -> Vec<(String, String)> {
    if removed.len() > 3 {
        return vec![(
            format!("{} devices were removed from your account", removed.len()),
            format!("If you didn\u{2019}t remove them, check {BANNER_WHERE}."),
        )];
    }
    removed
        .iter()
        .map(|d| {
            let by = d
                .revoked_by
                .as_deref()
                .and_then(|id| devices.iter().find(|o| o.device_id == id))
                .map(|o| format!(" by {}", quoted(o)))
                .unwrap_or_default();
            (
                "A device was removed from your account".to_string(),
                format!(
                    "{} named {} was removed{by}. If you didn\u{2019}t remove it, check {BANNER_WHERE}.",
                    kind_phrase(d.kind),
                    quoted(d)
                ),
            )
        })
        .collect()
}

/// "This computer was removed from your account" (F3-12). It stays removed:
/// its keys can't join the account again.
fn this_computer_removed_banner(by: Option<&DirectoryDevice>) -> (String, String) {
    let by = by.map(|o| format!(" by {}", quoted(o))).unwrap_or_default();
    (
        "This computer was removed from your account".to_string(),
        format!(
            "Removed{by}. Your other devices no longer reach it. If you didn\u{2019}t remove it, check {BANNER_WHERE} on a device you trust."
        ),
    )
}

/// Device banners an hour before they fold into one summary (F3-12).
pub(crate) const BANNERS_PER_HOUR: usize = 3;

/// Rate of device banners: a token holder publishing and removing devices in
/// a loop rings at most [`BANNERS_PER_HOUR`] an hour, then one summary.
#[derive(Default)]
pub(crate) struct BannerBudget {
    sent: std::collections::VecDeque<Instant>,
    summarized: Option<Instant>,
}

impl BannerBudget {
    /// What of `banners` to show at `now`.
    pub(crate) fn take(&mut self, banners: Vec<(String, String)>, now: Instant) -> Vec<(String, String)> {
        const HOUR: Duration = Duration::from_secs(3600);
        while self
            .sent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= HOUR)
        {
            self.sent.pop_front();
        }
        let mut out = Vec::new();
        let mut over = false;
        for banner in banners {
            if self.sent.len() < BANNERS_PER_HOUR {
                self.sent.push_back(now);
                out.push(banner);
            } else {
                over = true;
            }
        }
        if over
            && self
                .summarized
                .is_none_or(|at| now.duration_since(at) >= HOUR)
        {
            self.summarized = Some(now);
            out.push((
                "More changes to your account\u{2019}s devices".to_string(),
                format!(
                    "Devices keep joining or leaving your account. Check them in {BANNER_WHERE}."
                ),
            ));
        }
        out
    }
}

fn live_keys(devices: &[DirectoryDevice]) -> HashMap<String, [u8; KEY_LEN]> {
    devices
        .iter()
        .filter(|d| d.revoked_at.is_none())
        .filter_map(|d| Some((d.device_id.clone(), d.key()?)))
        .collect()
}

/// The live Cloud computer entries (kind `cloud`): what marks a Cloud
/// computer paired before this engine marked its Cloud pairings (D-03).
fn cloud_keys(devices: &[DirectoryDevice]) -> HashMap<String, [u8; KEY_LEN]> {
    devices
        .iter()
        .filter(|d| d.kind == AccountKind::Cloud && d.revoked_at.is_none())
        .filter_map(|d| Some((d.device_id.clone(), d.key()?)))
        .collect()
}

fn decode_key(text: &str) -> Option<[u8; KEY_LEN]> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

fn urlencode(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

fn local_copy_path(data_dir: &Path) -> PathBuf {
    data_dir.join("remote").join(LOCAL_COPY_FILE)
}

fn load_local_copy(data_dir: &Path) -> Option<Vec<DirectoryDevice>> {
    let text = std::fs::read_to_string(local_copy_path(data_dir)).ok()?;
    serde_json::from_str(&text)
        .inspect_err(|err| tracing::warn!(error = %err, "account devices: ignoring an unreadable local copy"))
        .ok()
}

fn save_local_copy(data_dir: &Path, devices: &[DirectoryDevice]) {
    let json = serde_json::to_string_pretty(devices).expect("devices serialize");
    if let Err(err) = halterio_rpc::ipc_auth::write_token(&local_copy_path(data_dir), &json) {
        tracing::warn!(error = %err, "account devices: saving the local copy failed");
    }
}

async fn token_changed(tokens: &mut Option<watch::Receiver<u64>>) {
    match tokens {
        Some(rx) => {
            if rx.changed().await.is_err() {
                *tokens = None;
                std::future::pending::<()>().await;
            }
        }
        None => std::future::pending().await,
    }
}

async fn sleep_or_forever(wait: Option<Duration>) {
    match wait {
        Some(wait) => tokio::time::sleep(wait).await,
        None => std::future::pending().await,
    }
}

#[path = "account_lock.rs"]
pub mod lock;

#[cfg(test)]
#[path = "account_devices_tests.rs"]
mod tests;
