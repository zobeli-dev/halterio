//! Account lock on this engine (docs/design/one-connection-model.md §6, P5;
//! the rules are `halterio_remote::account_lock`).
//!
//! - **As a host.** Every directory read goes through the lock record this
//!   engine pinned (`remote/account-lock.json`, per account). While it's on,
//!   only entries with a valid approval chain mirror into Direct Link; one the
//!   edge adds by itself never does, and a newer record counts only when a
//!   device this engine trusted signed it. Entries the directory revokes or
//!   stops listing close their sessions as before.
//! - **As an approved device.** Settings → Remote access approves or denies
//!   devices waiting to join, turns the lock on or off, resets it, and makes a
//!   new recovery code ([`LockChange`]). When an approver signs out, the
//!   devices it approved that this engine trusted are approved again by this
//!   engine, so they don't drop off.
//! - **As a new device.** Its own entry waits for an approval; the status
//!   carries its join code for the "Approve this sign-in on another device"
//!   card, and a recovery code approves it too.
//! - **Turning it on is vouched for** (EC-2). While the lock is off, a
//!   record that turns it on is pinned only when this computer signed it, or
//!   a device it knew before did (`LockPin::vouched`); any other waits for
//!   the person to accept it here ([`LockChange::ConfirmLock`]), and until
//!   then this computer acts as with the lock off. "Reset account lock on
//!   this computer" ([`LockChange::ResetHere`]) forgets the pin without an
//!   approved device; the lock the account lists is pinned again once the
//!   person accepts it.
//! - **Sign-out** revokes its own entry with its signature
//!   ([`AccountDevices::sign_out_of_directory`]), so every computer drops its
//!   key; signing in again is a new admission.

use std::collections::BTreeSet;

use halterio_remote::account_lock::{
    RECOVERY_APPROVER, RecoveryCode, approved_ids, sign_approval, sign_decline, sign_revocation,
};

use super::*;

/// File name inside `{data_dir}/remote/`.
pub const PIN_FILE: &str = "account-lock.json";

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinFile {
    #[serde(default)]
    user_id: Option<String>,
    #[serde(default)]
    pin: LockPin,
}

/// What this engine holds of the lock.
#[derive(Default)]
pub(super) struct LockState {
    /// The account the pin belongs to.
    pub(super) user_id: Option<String>,
    pub(super) pin: LockPin,
    /// The record the edge listed last, taken or not.
    pub(super) offered: Option<LockRecord>,
    /// The edge's `lockOffer`.
    pub(super) offer: Option<String>,
    /// The edge's `lockOfferTo`: the devices that can act on the offer
    /// (F3-5). `None` from an edge before it: every device.
    pub(super) offer_to: Option<Vec<String>>,
    pub(super) refused: Option<Refusal>,
}

impl LockState {
    pub(super) fn load(data_dir: &Path) -> LockState {
        let file: PinFile = std::fs::read_to_string(pin_path(data_dir))
            .ok()
            .and_then(|text| {
                serde_json::from_str(&text)
                    .inspect_err(|err| tracing::warn!(error = %err, "account lock: ignoring an unreadable pin"))
                    .ok()
            })
            .unwrap_or_default();
        LockState {
            user_id: file.user_id,
            pin: file.pin,
            ..LockState::default()
        }
    }

    fn save(&self, data_dir: &Path) {
        let file = PinFile {
            user_id: self.user_id.clone(),
            pin: self.pin.clone(),
        };
        let json = serde_json::to_string_pretty(&file).expect("the pin serializes");
        if let Err(err) = halterio_rpc::ipc_auth::write_token(&pin_path(data_dir), &json) {
            tracing::warn!(error = %err, "account lock: saving the pin failed");
        }
    }
}

fn pin_path(data_dir: &Path) -> PathBuf {
    data_dir.join("remote").join(PIN_FILE)
}

/// A device waiting to join the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDevice {
    pub device_id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
    /// The code it shows on its own screen.
    pub join_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<i64>,
}

/// An approved device that can approve others (not a Cloud computer, which
/// has no signing key), for "Approve it on MacBook Pro or Pixel 9".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproverDevice {
    pub device_id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
}

/// The account lock as this computer sees it (`AccountLockStatus`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockStatus {
    /// Signed in to an edge that has the device directory.
    pub available: bool,
    pub enabled: bool,
    pub generation: u64,
    /// This computer is approved (meaningful while `enabled`).
    pub approved: bool,
    pub device_id: String,
    /// This computer's join code, while it's listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_code: Option<String>,
    pub has_recovery_code: bool,
    /// Devices waiting for an approval (while `enabled`).
    pub pending: Vec<PendingDevice>,
    /// `new` (turn it on and show the code) or `existing` (ask once).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<String>,
    /// The edge listed a lock record this computer didn't take, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Devices the lock approves (or, while off, that are listed).
    pub devices: usize,
    /// While on: the other approved devices that can approve this one (or
    /// another), so a waiting device can say where to go.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<ApproverDevice>,
    /// While off: the devices besides this one that turning it on approves,
    /// so Settings names them instead of a count (RC-7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listed: Vec<PendingDevice>,
    /// Devices that joined the account in the last [`RECENT_DAYS`] days
    /// (not Cloud computers, not ones waiting for approval), for "New
    /// devices" in Settings → Remote access (RC-7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<PendingDevice>,
    /// The account lists a lock that a device this computer doesn't know
    /// from before turned on: it waits for the person here (EC-2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<LockToConfirm>,
}

/// How long a device counts as new in Settings.
pub const RECENT_DAYS: i64 = 7;

/// A lock record this computer holds back until the person accepts it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockToConfirm {
    /// The device that turned it on.
    pub by: PendingDevice,
    /// The record's signature, which [`LockChange::ConfirmLock`] names.
    pub sig: String,
    /// The names of the devices it approves.
    pub approves: Vec<String>,
    /// Another live device of the account has the same name as `by`
    /// (F3-12): the card says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub name_clash: bool,
}

/// One change Settings asks for (`ChangeAccountLock {action, …}`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum LockChange {
    #[serde(rename_all = "camelCase")]
    Approve {
        device_id: String,
        /// The join code the person compared (MB-3): the approval is
        /// refused when the device's keys no longer give it. Older apps
        /// don't send it.
        #[serde(default)]
        join_code: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Deny {
        device_id: String,
    },
    /// Turn it on: this computer is the root, every listed device is
    /// approved, and a recovery code is made.
    Enable,
    Disable,
    /// Start over with this computer as the only approved device.
    Reset,
    NewRecoveryCode,
    /// Approve this computer with the recovery code.
    Recover {
        code: String,
    },
    /// Not now: the prompt doesn't come back.
    Decline,
    /// Accept the lock record with signature `sig` that the account lists,
    /// turned on by a device this computer didn't know from before (EC-2).
    #[serde(rename_all = "camelCase")]
    ConfirmLock {
        sig: String,
    },
    /// "Reset account lock on this computer": forget the lock this computer
    /// pinned and every device it trusted. Needs no approved device; the
    /// account's lock is pinned again once the person accepts it here.
    ResetHere,
}

/// What a change answers.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockChanged {
    pub status: LockStatus,
    /// A new recovery code, shown once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_code: Option<String>,
}

fn chain(devices: &[DirectoryDevice]) -> Vec<ChainEntry> {
    devices.iter().map(DirectoryDevice::chain).collect()
}

/// Why [`AccountDevices::apply_lock`] approves a device by itself.
#[derive(Clone, Copy)]
enum Heal {
    /// Its approver left the account.
    Orphan,
    /// A Cloud computer this computer paired, waiting.
    PairedCloud,
}

impl Heal {
    fn done(self) -> &'static str {
        match self {
            Heal::Orphan => "approved again after its approver left",
            Heal::PairedCloud => "approved a Cloud computer this computer paired",
        }
    }

    fn failed(self) -> &'static str {
        match self {
            Heal::Orphan => "approving again failed",
            Heal::PairedCloud => "approving the Cloud computer this computer paired failed",
        }
    }
}

/// The live Cloud computers of `devices` the lock holds back (not in
/// `approved`) that this computer paired through Cloud with the key their
/// entry names (`paired_key`, the key the pairing proved): this computer
/// approves them on every read, not only right after pairing, so a Cloud
/// computer listed after its pairing finished, or asked again after a lock
/// reset, doesn't wait for the person.
pub(super) fn paired_cloud_computers(
    devices: &[DirectoryDevice],
    approved: &BTreeSet<String>,
    paired_key: impl Fn(&str) -> Option<[u8; KEY_LEN]>,
) -> Vec<ChainEntry> {
    devices
        .iter()
        .filter(|d| {
            d.kind == AccountKind::Cloud
                && d.revoked_at.is_none()
                && !approved.contains(&d.device_id)
                && d.key().is_some()
                && paired_key(&d.device_id) == d.key()
        })
        .map(DirectoryDevice::chain)
        .collect()
}

const SIGNED_OUT: &str = "you’re signed out of Halterio";

impl AccountDevices {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, LockState> {
        self.lock_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The account the directory was last read for.
    pub(super) fn user_id(&self) -> Option<String> {
        self.lock_state().user_id.clone()
    }

    /// What the pin trusts in `devices`, without asking the edge (at start).
    pub(super) fn trusted_now(&self, devices: &[DirectoryDevice]) -> Vec<DirectoryDevice> {
        let state = self.lock_state();
        match (&state.user_id, &state.pin.record) {
            (Some(user), Some(record)) if record.enabled => {
                let ids = approved_ids(user, record, &chain(devices));
                devices
                    .iter()
                    .filter(|d| d.revoked_at.is_some() || ids.contains(&d.device_id))
                    .cloned()
                    .collect()
            }
            _ => devices.to_vec(),
        }
    }

    /// The lock guard the saved pin and directory copy give (F3-9), so
    /// pairings follow the lock from engine start, before the edge answers.
    /// `None` while the pinned lock is off.
    pub(super) fn guard_now(&self, devices: &[DirectoryDevice]) -> Option<LockGuard> {
        let state = self.lock_state();
        match (&state.user_id, &state.pin.record) {
            (Some(user), Some(record)) if record.enabled => {
                let ids = approved_ids(user, record, &chain(devices));
                Some(lock_guard(devices, &ids, &self.me.device_id))
            }
            _ => None,
        }
    }

    /// On a Cloud computer: the Direct Link keys paired here by code with
    /// `admin` (base64url), the computer that set it up (`--approve-key`).
    /// It vouches for their lock records (F3-6). Empty elsewhere.
    fn controllers(&self) -> BTreeSet<String> {
        if self.publishes {
            return BTreeSet::new();
        }
        let Ok(paired) = halterio_remote::PairedDevices::load(&self.data_dir) else {
            return BTreeSet::new();
        };
        paired
            .list()
            .iter()
            .filter(|d| {
                d.origin.is_paired()
                    && !d.revoked
                    && d.scopes.contains(halterio_remote::Scope::Admin)
            })
            .map(|d| URL_SAFE_NO_PAD.encode(d.public_key))
            .collect()
    }

    /// Run a directory read through the pin: the devices to trust while the
    /// lock is on (`None` while it's off), after re-approving orphans.
    pub(super) async fn apply_lock(
        &self,
        user_id: &str,
        devices: &mut [DirectoryDevice],
        offered: Option<LockRecord>,
        offer: Offer,
        before: &[DirectoryDevice],
    ) -> Option<BTreeSet<String>> {
        let controllers = self.controllers();
        let entries = chain(devices);
        let (applied, previous, record) = {
            let mut state = self.lock_state();
            let mut changed = false;
            if state.user_id.as_deref() != Some(user_id) {
                if state.user_id.is_some() {
                    tracing::info!("account lock: another account; starting a new pin");
                }
                state.pin = LockPin::default();
                state.user_id = Some(user_id.to_string());
                changed = true;
            } else if !state.pin.seeded && !before.is_empty() {
                // A pin from before EC-2's rule: the devices this computer
                // listed before this read are the ones it knew.
                state.pin.seed(&chain(before));
                changed = true;
            }
            let previous = state.pin.clone();
            let applied = state.pin.apply_vouching(
                user_id,
                offered.as_ref(),
                &entries,
                Some(&self.me.device_id),
                &controllers,
            );
            state.offered = offered;
            state.offer = offer.offer;
            state.offer_to = offer.to;
            state.refused = applied.refused;
            if changed || applied.changed {
                state.save(&self.data_dir);
            }
            (applied, previous, state.pin.record.clone())
        };
        if let Some(why) = applied.refused {
            tracing::warn!(
                reason = why.describe(),
                "account lock: kept this computer's lock record over the directory's"
            );
        }
        let mut approved = applied.approved;
        // A Cloud computer (mirror-only) has no signing key in the directory:
        // it never signs approvals.
        if let (Some(ids), Some(record)) = (&approved, &record)
            && self.publishes
            && ids.contains(&self.me.device_id)
        {
            let orphans: Vec<ChainEntry> = LockPin::orphans(&previous, record, ids, &entries)
                .into_iter()
                .cloned()
                .collect();
            let clouds =
                paired_cloud_computers(devices, ids, |id| self.peers.cloud_computer_key(id));
            let mut healed = false;
            for (entry, why) in orphans
                .into_iter()
                .map(|e| (e, Heal::Orphan))
                .chain(clouds.into_iter().map(|e| (e, Heal::PairedCloud)))
            {
                let approval = sign_approval(
                    self.identity.signing(),
                    user_id,
                    record.generation,
                    &self.me.device_id,
                    &entry.subject(),
                );
                match self.post_approval(&entry.device_id, &approval).await {
                    Ok(()) => {
                        tracing::info!(device = %entry.device_id, "account lock: {}", why.done());
                        if let Some(d) = devices.iter_mut().find(|d| d.device_id == entry.device_id)
                        {
                            d.approved_by = Some(approval);
                        }
                        healed = true;
                    }
                    Err(err) => {
                        tracing::warn!(device = %entry.device_id, error = %err, "account lock: {}", why.failed())
                    }
                }
            }
            if healed {
                let entries = chain(devices);
                let mut state = self.lock_state();
                let again = state.pin.apply(user_id, None, &entries);
                if again.changed {
                    state.save(&self.data_dir);
                }
                approved = again.approved;
            }
        }
        self.publish_status(devices, approved.as_ref());
        approved
    }

    fn publish_status(&self, devices: &[DirectoryDevice], approved: Option<&BTreeSet<String>>) {
        let state = self.lock_state();
        let record = state.pin.record.as_ref();
        let enabled = record.is_some_and(|r| r.enabled);
        let me = &self.me.device_id;
        let live = || devices.iter().filter(|d| d.revoked_at.is_none());
        let pending = match approved {
            Some(ids) if enabled => live()
                .filter(|d| &d.device_id != me && !ids.contains(&d.device_id))
                .map(|d| PendingDevice {
                    device_id: d.device_id.clone(),
                    name: d.name.clone(),
                    kind: d.kind.name().to_string(),
                    platform: d.platform.clone(),
                    join_code: d.chain().join_code(),
                    added_at: d.added_at,
                })
                .collect(),
            _ => Vec::new(),
        };
        let entry = |d: &DirectoryDevice| PendingDevice {
            device_id: d.device_id.clone(),
            name: d.name.clone(),
            kind: d.kind.name().to_string(),
            platform: d.platform.clone(),
            join_code: d.chain().join_code(),
            added_at: d.added_at,
        };
        let waiting = |d: &DirectoryDevice| {
            enabled && approved.is_some_and(|ids| !ids.contains(&d.device_id))
        };
        let since = chrono::Utc::now().timestamp_millis() - RECENT_DAYS * 24 * 3600 * 1000;
        let confirm = match (&state.refused, &state.offered) {
            (Some(Refusal::Unconfirmed), Some(offered)) => {
                let user = state.user_id.clone().unwrap_or_default();
                let ids = approved_ids(&user, offered, &chain(devices));
                live()
                    .find(|d| d.device_id == offered.by)
                    .map(|by| LockToConfirm {
                        by: entry(by),
                        sig: offered.sig.clone(),
                        approves: live()
                            .filter(|d| ids.contains(&d.device_id))
                            .map(|d| d.name.clone())
                            .collect(),
                        name_clash: name_clash(by, devices),
                    })
            }
            _ => None,
        };
        let status = LockStatus {
            available: true,
            enabled,
            generation: record.map_or(0, |r| r.generation),
            approved: enabled && approved.is_some_and(|ids| ids.contains(me)),
            device_id: me.clone(),
            join_code: live()
                .find(|d| &d.device_id == me)
                .map(|d| d.chain().join_code()),
            has_recovery_code: enabled && record.is_some_and(|r| r.recovery_key.is_some()),
            pending,
            // Offered once this computer is listed, and only when it can turn
            // the lock on itself (F3-5): turning it on approves it first.
            offer: if state.pin.record.is_none()
                && live().any(|d| &d.device_id == me)
                && state.offer_to.as_ref().is_none_or(|ids| ids.contains(me))
            {
                state.offer.clone()
            } else {
                None
            },
            refused: state
                .refused
                .filter(|_| confirm.is_none())
                .map(|r| r.describe().to_string()),
            devices: match approved {
                Some(ids) => ids.len(),
                None => live().count(),
            },
            approvers: match approved {
                Some(ids) if enabled => live()
                    .filter(|d| {
                        &d.device_id != me
                            && ids.contains(&d.device_id)
                            && d.kind != halterio_remote::AccountKind::Cloud
                    })
                    .map(|d| ApproverDevice {
                        device_id: d.device_id.clone(),
                        name: d.name.clone(),
                        kind: d.kind.name().to_string(),
                        platform: d.platform.clone(),
                    })
                    .collect(),
                _ => Vec::new(),
            },
            listed: if enabled {
                Vec::new()
            } else {
                live().filter(|d| &d.device_id != me).map(entry).collect()
            },
            recent: live()
                .filter(|d| {
                    &d.device_id != me
                        && d.kind != halterio_remote::AccountKind::Cloud
                        && !waiting(d)
                        && d.added_at.is_some_and(|at| at >= since)
                })
                .map(entry)
                .collect(),
            confirm,
        };
        drop(state);
        self.status.send_if_modified(|current| {
            if *current == status {
                false
            } else {
                *current = status;
                true
            }
        });
    }

    /// The body of a revocation of `device_id` by this computer: signed, for
    /// the admission the directory lists.
    pub(super) fn revocation(&self, device_id: &str) -> serde_json::Value {
        let Some(user_id) = self.user_id() else {
            return serde_json::json!({ "by": self.me.device_id });
        };
        let admission = self
            .devices()
            .iter()
            .find(|d| d.device_id == device_id)
            .map_or(1, |d| d.admission.max(1));
        let sig = sign_revocation(
            self.identity.signing(),
            &user_id,
            device_id,
            admission,
            &self.me.device_id,
        );
        serde_json::json!({ "by": self.me.device_id, "admission": admission, "sig": sig })
    }

    /// Sign-out: revoke this computer's own entry, signed, so every host
    /// drops its key at once. Best effort: the sign-in ends either way.
    pub(super) async fn sign_out_of_directory(&self) {
        let me = self.me.device_id.clone();
        if !self
            .devices()
            .iter()
            .any(|d| d.device_id == me && d.revoked_at.is_none())
        {
            return;
        }
        let Ok(bearer) = self.token.token().await else {
            return;
        };
        let path = format!("/account/devices/{}/revoke", urlencode(&me));
        match self.post(&bearer, &path, self.revocation(&me)).await {
            Ok(_) => tracing::info!("account devices: signed this computer out of the account"),
            Err(err) => {
                tracing::warn!(error = %err, "account devices: revoking this computer at sign-out failed")
            }
        }
    }

    /// Approve Cloud computer `device_id` after this computer paired it with
    /// `host_key`: the Cloud computer's entry (published by the edge from the
    /// key the box reported) must name the same key.
    pub(super) async fn approve_cloud_computer(&self, device_id: &str, host_key: &[u8; KEY_LEN]) {
        let _ = self.sync().await;
        let status = self.status.borrow().clone();
        if !status.enabled || !status.approved {
            return;
        }
        let Some(target) = self
            .devices()
            .into_iter()
            .find(|d| d.device_id == device_id && d.revoked_at.is_none())
        else {
            return;
        };
        if target.kind != AccountKind::Cloud
            || target.key() != Some(*host_key)
            || !status.pending.iter().any(|p| p.device_id == device_id)
        {
            return;
        }
        if let Err(err) = self.approve_entry(&target).await {
            tracing::warn!(device = %device_id, error = %err, "account lock: approving the Cloud computer failed");
        }
        let _ = self.sync().await;
    }

    async fn approve_entry(&self, target: &DirectoryDevice) -> Result<(), String> {
        let user_id = self.user_id().ok_or(SIGNED_OUT)?;
        let generation = self.generation();
        let approval = sign_approval(
            self.identity.signing(),
            &user_id,
            generation,
            &self.me.device_id,
            &target.chain().subject(),
        );
        self.post_approval(&target.device_id, &approval).await
    }

    fn generation(&self) -> u64 {
        self.lock_state()
            .pin
            .record
            .as_ref()
            .map_or(0, |r| r.generation)
    }

    async fn post_approval(&self, device_id: &str, approval: &Approval) -> Result<(), String> {
        let bearer = self.token.token().await.map_err(|_| SIGNED_OUT)?;
        let path = format!("/account/devices/{}/approve", urlencode(device_id));
        self.post(&bearer, &path, serde_json::json!({ "approval": approval }))
            .await
            .map(|_| ())
    }

    /// POST `body` to the edge; an error is the edge's own message.
    async fn post(
        &self,
        bearer: &str,
        path: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let response = self
            .http
            .post(format!("{}{path}", self.edge_url))
            .bearer_auth(bearer)
            .json(&body)
            .send()
            .await
            .map_err(|err| err.to_string())?;
        let status = response.status();
        let value: serde_json::Value = response.json().await.unwrap_or_default();
        if status.is_success() {
            return Ok(value);
        }
        Err(value["message"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("the server answered {}", status.as_u16())))
    }

    /// Settings → Remote access asked for `change`.
    pub(super) async fn change_lock(&self, change: LockChange) -> Result<LockChanged, String> {
        // This computer's own pin: no approved device, and no edge, needed.
        match &change {
            LockChange::ResetHere => {
                {
                    let mut state = self.lock_state();
                    state.pin.forget();
                    state.refused = None;
                    state.save(&self.data_dir);
                }
                tracing::warn!("account lock: the person reset this computer’s lock pin");
                let _ = self.sync().await;
                return Ok(LockChanged {
                    status: self.status.borrow().clone(),
                    recovery_code: None,
                });
            }
            LockChange::ConfirmLock { sig } => {
                {
                    let mut state = self.lock_state();
                    let offered = state
                        .offered
                        .clone()
                        .filter(|r| r.enabled && &r.sig == sig)
                        .ok_or("your account’s lock changed since; check it again")?;
                    state.pin.confirm(&offered);
                    state.save(&self.data_dir);
                }
                tracing::info!("account lock: the person accepted the account’s lock here");
                self.sync().await.map_err(|err| match err {
                    SyncError::SignedOut => SIGNED_OUT.to_string(),
                    SyncError::Unsupported(_) => {
                        "your Halterio server doesn’t have account lock".to_string()
                    }
                    SyncError::Failed(err) => err,
                })?;
                return Ok(LockChanged {
                    status: self.status.borrow().clone(),
                    recovery_code: None,
                });
            }
            _ => {}
        }
        let bearer = self.token.token().await.map_err(|_| SIGNED_OUT)?;
        // Work on the directory as it is now.
        match self.sync().await {
            Ok(()) => {}
            Err(SyncError::SignedOut) => return Err(SIGNED_OUT.into()),
            Err(SyncError::Unsupported(_)) => {
                return Err("your Halterio server doesn’t have account lock".into());
            }
            Err(SyncError::Failed(err)) => return Err(err),
        }
        let user_id = self.user_id().ok_or(SIGNED_OUT)?;
        let me = self.me.device_id.clone();
        let devices = self.devices();
        let status = self.status.borrow().clone();
        let (pinned, offered) = {
            let state = self.lock_state();
            (state.pin.record.clone(), state.offered.clone())
        };
        let last = |f: fn(&LockRecord) -> u64| {
            pinned
                .as_ref()
                .map(f)
                .max(offered.as_ref().map(f))
                .unwrap_or(0)
        };
        let next_seq = last(|r| r.seq) + 1;
        let need_approved = || -> Result<LockRecord, String> {
            match &pinned {
                Some(r) if r.enabled && status.approved => Ok(r.clone()),
                Some(r) if r.enabled => Err(
                    "this computer isn’t approved yet: approve it from another device first".into(),
                ),
                _ => Err("account lock is off".into()),
            }
        };
        let signing = self.identity.signing();
        let mut recovery_code = None;
        match change {
            LockChange::Approve {
                device_id,
                join_code,
            } => {
                need_approved()?;
                let target = devices
                    .iter()
                    .find(|d| d.device_id == device_id && d.revoked_at.is_none())
                    .ok_or("that device isn’t waiting any more")?;
                // MB-3: sign the keys the person compared, not whatever the
                // directory lists at the tap.
                if let Some(code) = join_code
                    && target.chain().join_code() != code
                {
                    return Err(
                        "that device’s keys changed since its code was shown. Check the code on it again"
                            .into(),
                    );
                }
                if status.pending.iter().any(|p| p.device_id == device_id) {
                    self.approve_entry(target).await?;
                }
            }
            LockChange::Deny { device_id } => {
                if status.enabled {
                    need_approved()?;
                }
                let path = format!("/account/devices/{}/revoke", urlencode(&device_id));
                self.post(&bearer, &path, self.revocation(&device_id))
                    .await?;
            }
            LockChange::Enable => {
                if status.enabled {
                    return Err("account lock is already on".into());
                }
                let generation = last(|r| r.generation) + 1;
                let code = RecoveryCode::generate().map_err(|err| err.to_string())?;
                let record = LockRecord::signed(
                    &user_id,
                    true,
                    generation,
                    next_seq,
                    &me,
                    Some(code.public_key()),
                    &me,
                    signing,
                );
                // Every device listed now stays in: this one first, as the root.
                let mut live: Vec<&DirectoryDevice> =
                    devices.iter().filter(|d| d.revoked_at.is_none()).collect();
                live.sort_by_key(|d| d.device_id != me);
                if live.first().is_none_or(|d| d.device_id != me) {
                    return Err(
                        "this computer isn’t on the account yet; try again in a moment".into(),
                    );
                }
                let approvals: Vec<serde_json::Value> = live
                    .iter()
                    .map(|d| {
                        serde_json::json!({
                            "deviceId": d.device_id,
                            "approval": sign_approval(signing, &user_id, generation, &me, &d.chain().subject()),
                        })
                    })
                    .collect();
                self.post(
                    &bearer,
                    "/account/lock",
                    serde_json::json!({ "lock": record, "approvals": approvals }),
                )
                .await?;
                recovery_code = Some(code.display());
            }
            LockChange::Disable => {
                let current = need_approved()?;
                let record = LockRecord::signed(
                    &user_id,
                    false,
                    current.generation,
                    next_seq,
                    &current.root_device_id,
                    None,
                    &me,
                    signing,
                );
                self.post(
                    &bearer,
                    "/account/lock",
                    serde_json::json!({ "lock": record }),
                )
                .await?;
            }
            LockChange::Reset => {
                let current = need_approved()?;
                let generation = current.generation.max(last(|r| r.generation)) + 1;
                let code = RecoveryCode::generate().map_err(|err| err.to_string())?;
                let record = LockRecord::signed(
                    &user_id,
                    true,
                    generation,
                    next_seq,
                    &me,
                    Some(code.public_key()),
                    &me,
                    signing,
                );
                let own = devices
                    .iter()
                    .find(|d| d.device_id == me && d.revoked_at.is_none())
                    .ok_or("this computer isn’t on the account")?;
                let approval =
                    sign_approval(signing, &user_id, generation, &me, &own.chain().subject());
                self.post(
                    &bearer,
                    "/account/lock",
                    serde_json::json!({ "lock": record, "approvals": [{ "deviceId": me, "approval": approval }] }),
                )
                .await?;
                recovery_code = Some(code.display());
            }
            LockChange::NewRecoveryCode => {
                let current = need_approved()?;
                let code = RecoveryCode::generate().map_err(|err| err.to_string())?;
                let record = LockRecord::signed(
                    &user_id,
                    true,
                    current.generation,
                    next_seq,
                    &current.root_device_id,
                    Some(code.public_key()),
                    &me,
                    signing,
                );
                self.post(
                    &bearer,
                    "/account/lock",
                    serde_json::json!({ "lock": record }),
                )
                .await?;
                recovery_code = Some(code.display());
            }
            LockChange::Recover { code } => {
                let Some(record) = pinned.filter(|r| r.enabled) else {
                    return Err("account lock is off".into());
                };
                let code = RecoveryCode::parse(&code).ok_or("that isn’t a recovery code")?;
                if record.recovery_key.as_deref() != Some(code.public_key().as_str()) {
                    return Err("that recovery code isn’t right".into());
                }
                let own = devices
                    .iter()
                    .find(|d| d.device_id == me && d.revoked_at.is_none())
                    .ok_or("this computer isn’t on the account")?;
                let approval = sign_approval(
                    &code.signing_key(),
                    &user_id,
                    record.generation,
                    RECOVERY_APPROVER,
                    &own.chain().subject(),
                );
                self.post_approval(&me, &approval).await?;
            }
            LockChange::Decline => {
                // Signed: the edge silences the prompt on this computer only
                // (F3-3).
                let sig = sign_decline(signing, &user_id, &me);
                self.post(
                    &bearer,
                    "/account/lock/decline",
                    serde_json::json!({ "deviceId": me, "sig": sig }),
                )
                .await?;
            }
            LockChange::ConfirmLock { .. } | LockChange::ResetHere => {
                unreachable!("handled above")
            }
        }
        let _ = self.sync().await;
        Ok(LockChanged {
            status: self.status.borrow().clone(),
            recovery_code,
        })
    }
}
