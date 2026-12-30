//! Account lock from the phone (docs/design/one-connection-model.md §6, P5;
//! the rules are `halterio_remote::account_lock`).
//!
//! - **Who the phone trusts.** While the lock record is on and signed by a
//!   device the directory lists, the phone dials only computers the approval
//!   chain approves ([`trusts`]).
//! - **Its pin** (F3-4, [`PhoneLockPin`]): the phone keeps the lock record
//!   it took and the devices it saw while the lock was off, as computers do
//!   (`LockPin`). A lock turned on by a device it didn't see isn't taken: the
//!   phone keeps working as before and shows "Account lock was turned on
//!   from …" with Accept ([`Account::confirm_account_lock`]). The app stores
//!   the pin ([`Account::account_lock_pin`]).
//! - **Waiting.** A phone that signs in while the lock is on shows "Approve
//!   this sign-in on another device" with its join code ([`AccountLock`]),
//!   and a recovery code approves it ([`Account::recover_account_lock`]).
//! - **Approving.** An approved phone lists the devices waiting to join, and
//!   approves or denies them with its signing key. The apps show a card in
//!   Settings and a local notification for each new one.
//! - **On and off.** The lock is off until the person turns it on
//!   ([`Account::enable_account_lock`]): signing in is enough to join the
//!   account. An approved phone also turns it off
//!   ([`Account::disable_account_lock`]).
//! - **Sign-out** revokes the phone's own entry with its signature
//!   ([`Account::sign_out_device`]), so every computer drops its key.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use halterio_remote::SigningKey;
use halterio_remote::account_lock::{
    self as lock, ChainEntry, LockPin, LockRecord, RECOVERY_APPROVER, RecoveryCode, Refusal,
    approved_ids, sign_approval, sign_revocation,
};
use serde::{Deserialize, Serialize};

use crate::account::{Account, endpoint, http, send};
use crate::account_directory::{DirectoryEntry, Listing, LockCounters, account_device_id};
use crate::{LinkError, on_runtime};

/// A device waiting to join the account.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PendingJoin {
    pub device_id: String,
    pub name: String,
    /// `computer`, `phone`, `browser` or `cloud`.
    pub kind: String,
    pub platform: String,
    /// The code the device shows on its own screen.
    pub join_code: String,
}

/// A device signed in to the account, for Settings → Account → Devices.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryDevice {
    pub device_id: String,
    pub name: String,
    /// `computer`, `phone`, `browser` or `cloud`.
    pub kind: String,
    pub platform: String,
    /// This phone's own entry.
    pub this_device: bool,
    /// `approved` (the lock approves it), `waiting` (the lock is on and it
    /// isn't approved yet) or `open` (the lock is off: any signed-in device
    /// joins).
    pub status: String,
    /// A computer that isn't connected to the account now, as the phone last
    /// read it: off, or signed in and still to be restarted. It can't show a
    /// join request. False when the phone doesn't know.
    pub offline: bool,
}

/// What pairing says when the computer's account lock refused this phone.
pub(crate) const PAIRING_REFUSED: &str = "Account lock hasn\u{2019}t approved this phone yet. On a device you \
     already use, open Halterio and approve this phone under Account lock. If nothing is waiting there, \
     restart Halterio on it. Then pair again.";

/// The account lock as this phone sees it.
#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct AccountLock {
    /// The server has the device directory (an older one doesn't).
    pub available: bool,
    pub enabled: bool,
    /// This phone is approved (while `enabled`).
    pub approved: bool,
    /// This phone's join code, while it's listed.
    pub join_code: Option<String>,
    /// Devices waiting (filled while this phone is approved).
    pub pending: Vec<PendingJoin>,
    pub has_recovery_code: bool,
    /// Devices listed now (what turning the lock on approves).
    pub devices: u32,
    /// Every device listed now, this phone first, then approved, then waiting.
    pub device_list: Vec<DirectoryDevice>,
    /// While the lock is on: the other approved devices (not Cloud computers)
    /// that can approve one, so a waiting phone can say where to go.
    pub approvers: Vec<DirectoryDevice>,
    /// The account lists a lock turned on by a device this phone didn't see
    /// before: it waits for the person here (F3-4).
    pub confirm: Option<LockToConfirm>,
}

/// A lock this phone holds back until the person accepts it, with the card's
/// copy (the desktop's, `crates/ui/src/account_lock.rs` `confirm_copy`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LockToConfirm {
    /// The record's signature, for [`Account::confirm_account_lock`].
    pub sig: String,
    pub by_name: String,
    pub title: String,
    pub body: String,
}

/// What the phone keeps of the account lock (F3-4): its `LockPin`, for one
/// account. The app saves it as JSON ([`Account::account_lock_pin`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneLockPin {
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub pin: LockPin,
}

/// Run a directory read through the phone's pin: `listing.lock` becomes the
/// record the pin holds, and `listing.held` the directory's record when the
/// pin doesn't take it because a device the phone didn't see while the lock
/// was off turned it on. The first read of an account takes the directory's
/// record, as before.
pub(crate) fn pin_listing(state: &mut PhoneLockPin, listing: &mut Listing) {
    if state.user_id.as_deref() != Some(listing.user_id.as_str()) {
        *state = PhoneLockPin {
            user_id: Some(listing.user_id.clone()),
            pin: LockPin::default(),
        };
    }
    let entries = chain(listing);
    let offered = listing.lock.take();
    let applied = state.pin.apply(&listing.user_id, offered.as_ref(), &entries);
    let highest = |count: fn(&LockRecord) -> u64| {
        let records = [offered.as_ref(), state.pin.record.as_ref()];
        records.into_iter().flatten().map(count).max().unwrap_or(0)
    };
    listing.counters = LockCounters {
        generation: highest(|r| r.generation),
        seq: highest(|r| r.seq),
    };
    if applied.refused == Some(Refusal::Unconfirmed) {
        listing.held = offered;
    }
    listing.lock = state.pin.record.clone();
}

/// The card for a lock the phone holds back (the desktop's copy, "this
/// phone").
fn confirm_card(listing: &Listing, held: &LockRecord) -> Option<LockToConfirm> {
    let live = || listing.devices.iter().filter(|d| d.revoked_at.is_none());
    let by = live().find(|d| d.device_id == held.by)?;
    let ids = approved_ids(&listing.user_id, held, &chain(listing));
    let approves: Vec<String> = live()
        .filter(|d| ids.contains(&d.device_id))
        .map(|d| d.name.clone())
        .collect();
    let name = match by.name.trim() {
        "" => "a device".to_string(),
        name => name.to_string(),
    };
    let quoted = format!("\u{201c}{name}\u{201d}");
    let joined = match by.added_at.and_then(chrono::DateTime::from_timestamp_millis) {
        Some(at) => format!(
            " {quoted} joined your account on {}, code {}.",
            at.with_timezone(&chrono::Local).format("%B %-d, %Y"),
            by.chain().join_code()
        ),
        None => format!(" Its code is {}.", by.chain().join_code()),
    };
    let clash = live().any(|d| {
        d.device_id != by.device_id && d.name.trim().to_lowercase() == name.to_lowercase()
    });
    let clash = if clash {
        format!(
            " Another of your devices is also called {quoted}, so the name alone doesn\u{2019}t say which one this is."
        )
    } else {
        String::new()
    };
    let approves = match approves.len() {
        0 => String::new(),
        1..=4 => format!(" It approves {}.", join_names(&approves)),
        n => format!(" It approves {} and {} more.", approves[..3].join(", "), n - 3),
    };
    let kind = match by.kind.as_str() {
        "phone" => "phone",
        "browser" => "browser",
        "cloud" => "Cloud computer",
        _ => "computer",
    };
    Some(LockToConfirm {
        sig: held.sig.clone(),
        by_name: by.name.clone(),
        title: format!("Account lock was turned on from {quoted}"),
        body: format!(
            "This phone didn\u{2019}t know {quoted} ({kind}) before, so it keeps working as without the lock \
             until you accept it.{joined}{clash} Accept only if you turned it on there.{approves} If you \
             didn\u{2019}t, leave it, and remove {quoted} from your account on a device you trust."
        ),
    })
}

fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl DirectoryEntry {
    pub(crate) fn chain(&self) -> ChainEntry {
        ChainEntry {
            device_id: self.device_id.clone(),
            kind: self.kind.clone(),
            public_key: self.public_key.clone(),
            signing_key: self.signing_key.clone(),
            admission: self.admission.max(1),
            approved_by: self.approved_by.clone(),
            revoked: self.revoked_at.is_some(),
        }
    }
}

fn chain(listing: &Listing) -> Vec<ChainEntry> {
    listing.devices.iter().map(DirectoryEntry::chain).collect()
}

/// The listing's lock record, when it's on and a listed device signed it.
fn active_lock(listing: &Listing) -> Option<&LockRecord> {
    let record = listing.lock.as_ref().filter(|r| r.enabled)?;
    let signer = listing
        .devices
        .iter()
        .find(|d| d.device_id == record.by && d.revoked_at.is_none())?;
    record
        .signed_by(&listing.user_id, signer.signing_key.as_deref()?)
        .then_some(record)
}

/// Whether the phone may trust `device_id`'s listed key: always while the
/// lock is off, only with a valid approval chain while it's on.
pub(crate) fn trusts(listing: &Listing, device_id: &str) -> bool {
    match active_lock(listing) {
        None => true,
        Some(record) => approved_ids(&listing.user_id, record, &chain(listing)).contains(device_id),
    }
}

/// What the phone shows of the lock for `listing`, as device `own_id`.
pub(crate) fn view(listing: &Listing, own_id: &str) -> AccountLock {
    let live = || listing.devices.iter().filter(|d| d.revoked_at.is_none());
    let own = live().find(|d| d.device_id == own_id);
    let record = active_lock(listing);
    let approved = record
        .map(|r| approved_ids(&listing.user_id, r, &chain(listing)))
        .unwrap_or_default();
    let me_approved = record.is_some() && approved.contains(own_id);
    AccountLock {
        available: true,
        enabled: record.is_some(),
        approved: me_approved,
        join_code: own.map(|d| d.chain().join_code()),
        pending: if me_approved {
            live()
                .filter(|d| d.device_id != own_id && !approved.contains(&d.device_id))
                .map(|d| PendingJoin {
                    device_id: d.device_id.clone(),
                    name: d.name.clone(),
                    kind: d.kind.clone(),
                    platform: d.platform.clone(),
                    join_code: d.chain().join_code(),
                })
                .collect()
        } else {
            Vec::new()
        },
        has_recovery_code: record.is_some_and(|r| r.recovery_key.is_some()),
        devices: live().count() as u32,
        device_list: device_list(listing, own_id, record.is_some(), &approved),
        approvers: if record.is_some() {
            device_list(listing, own_id, true, &approved)
                .into_iter()
                .filter(|d| !d.this_device && d.status == "approved" && d.kind != "cloud")
                .collect()
        } else {
            Vec::new()
        },
        confirm: listing.held.as_ref().and_then(|held| confirm_card(listing, held)),
    }
}

/// Mark the approvers that are computers the account last saw without a
/// connection; `connected` is `None` when that wasn't read lately.
fn mark_offline(lock: &mut AccountLock, connected: Option<&std::collections::HashSet<String>>) {
    let Some(connected) = connected else { return };
    for device in &mut lock.approvers {
        device.offline = device.kind == "computer" && !connected.contains(&device.device_id);
    }
}

fn device_list(
    listing: &Listing,
    own_id: &str,
    locked: bool,
    approved: &std::collections::BTreeSet<String>,
) -> Vec<DirectoryDevice> {
    let mut list: Vec<DirectoryDevice> = listing
        .devices
        .iter()
        .filter(|d| d.revoked_at.is_none())
        .map(|d| DirectoryDevice {
            device_id: d.device_id.clone(),
            name: d.name.clone(),
            kind: d.kind.clone(),
            platform: d.platform.clone(),
            this_device: d.device_id == own_id,
            status: if !locked {
                "open"
            } else if approved.contains(&d.device_id) {
                "approved"
            } else {
                "waiting"
            }
            .to_string(),
            offline: false,
        })
        .collect();
    let rank = |d: &DirectoryDevice| (!d.this_device, d.status == "waiting");
    list.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

fn signing(seed: &[u8]) -> Result<SigningKey, LinkError> {
    let seed: [u8; 32] = seed.try_into().map_err(|_| LinkError::Failed {
        message: "a signing key seed is 32 bytes".into(),
    })?;
    Ok(SigningKey::from_seed(seed))
}

fn failed(message: &str) -> LinkError {
    LinkError::Failed {
        message: message.into(),
    }
}

/// MB-3: the entry about to be approved still has the join code the person
/// compared.
pub(crate) fn check_join_code(
    target: &crate::account_directory::DirectoryEntry,
    shown: &str,
) -> Result<(), LinkError> {
    if target.chain().join_code() == shown.trim() {
        Ok(())
    } else {
        Err(failed(
            "That device’s keys changed since its code was shown. Check the code on it again.",
        ))
    }
}

/// The body of `by`'s signed revocation of `device_id`.
pub(crate) fn revocation_body(
    listing: &Listing,
    device_id: &str,
    by: &str,
    key: &SigningKey,
) -> serde_json::Value {
    let admission = listing
        .devices
        .iter()
        .find(|d| d.device_id == device_id)
        .map_or(1, |d| d.admission.max(1));
    let sig = sign_revocation(key, &listing.user_id, device_id, admission, by);
    serde_json::json!({ "by": by, "admission": admission, "sig": sig })
}

/// The record that turns the lock off, signed by `own` (an approved phone).
fn off_record(listing: &Listing, own: &str, key: &SigningKey) -> Result<LockRecord, LinkError> {
    let current = active_lock(listing).ok_or_else(|| failed("Account lock is off."))?;
    if !trusts(listing, own) {
        return Err(failed(
            "This phone isn’t approved yet. Approve it from another device first.",
        ));
    }
    Ok(LockRecord::signed(
        &listing.user_id,
        false,
        current.generation,
        current.seq + 1,
        &current.root_device_id,
        None,
        own,
        key,
    ))
}

#[uniffi::export]
impl Account {
    /// The account lock as this phone sees it. An edge without the device
    /// directory answers `available: false`.
    pub async fn account_lock(&self, private_key: Vec<u8>) -> Result<AccountLock, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            match inner.directory().await {
                Ok(listing) => {
                    let mut lock = view(&listing, &own);
                    mark_offline(&mut lock, inner.connected_computers().as_ref());
                    Ok(lock)
                }
                Err(LinkError::Refused { code, .. }) if code == "not_found" => {
                    Ok(AccountLock::default())
                }
                Err(err) => Err(err),
            }
        })
        .await
    }

    /// Approve `device_id`, waiting to join, with this phone's signing key.
    /// `join_code` is the code the person compared (MB-3): the approval is
    /// refused when the keys listed now don't give that code, so it signs
    /// what was checked, not what the directory says at the tap.
    pub async fn approve_join(
        &self,
        device_id: String,
        join_code: String,
        private_key: Vec<u8>,
        signing_seed: Vec<u8>,
    ) -> Result<AccountLock, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            let key = signing(&signing_seed)?;
            let listing = inner.directory().await?;
            let state = view(&listing, &own);
            if !state.approved {
                return Err(failed(
                    "This phone isn’t approved yet. Approve it from another device first.",
                ));
            }
            let record = active_lock(&listing).ok_or_else(|| failed("Account lock is off."))?;
            let target = listing
                .devices
                .iter()
                .find(|d| d.device_id == device_id && d.revoked_at.is_none())
                .ok_or_else(|| failed("That device isn’t waiting any more."))?;
            check_join_code(target, &join_code)?;
            let approval = sign_approval(
                &key,
                &listing.user_id,
                record.generation,
                &own,
                &target.chain().subject(),
            );
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(
                        &inner.edge_url,
                        &format!("account/devices/{device_id}/approve"),
                    ))
                    .bearer_auth(&token)
                    .json(&serde_json::json!({ "approval": approval })),
            )
            .await?;
            Ok(view(&inner.directory().await?, &own))
        })
        .await
    }

    /// Deny `device_id`: revoke it, signed by this phone.
    pub async fn deny_join(
        &self,
        device_id: String,
        private_key: Vec<u8>,
        signing_seed: Vec<u8>,
    ) -> Result<AccountLock, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            let key = signing(&signing_seed)?;
            let listing = inner.directory().await?;
            let body = revocation_body(&listing, &device_id, &own, &key);
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(
                        &inner.edge_url,
                        &format!("account/devices/{device_id}/revoke"),
                    ))
                    .bearer_auth(&token)
                    .json(&body),
            )
            .await?;
            Ok(view(&inner.directory().await?, &own))
        })
        .await
    }

    /// Approve this phone with the account's recovery code.
    pub async fn recover_account_lock(
        &self,
        code: String,
        private_key: Vec<u8>,
    ) -> Result<AccountLock, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            let code =
                RecoveryCode::parse(&code).ok_or_else(|| failed("That isn’t a recovery code."))?;
            let listing = inner.directory().await?;
            let record = active_lock(&listing).ok_or_else(|| failed("Account lock is off."))?;
            if record.recovery_key.as_deref() != Some(code.public_key().as_str()) {
                return Err(failed("That recovery code isn’t right."));
            }
            let me = listing
                .devices
                .iter()
                .find(|d| d.device_id == own && d.revoked_at.is_none())
                .ok_or_else(|| failed("This phone isn’t on the account yet."))?;
            let approval = sign_approval(
                &code.signing_key(),
                &listing.user_id,
                record.generation,
                RECOVERY_APPROVER,
                &me.chain().subject(),
            );
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(
                        &inner.edge_url,
                        &format!("account/devices/{own}/approve"),
                    ))
                    .bearer_auth(&token)
                    .json(&serde_json::json!({ "approval": approval })),
            )
            .await?;
            Ok(view(&inner.directory().await?, &own))
        })
        .await
    }

    /// Turn account lock on with this phone as its root: every device listed
    /// now stays approved. Returns the recovery code, to show once.
    pub async fn enable_account_lock(
        &self,
        private_key: Vec<u8>,
        signing_seed: Vec<u8>,
    ) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            let key = signing(&signing_seed)?;
            let listing = inner.directory().await?;
            if active_lock(&listing).is_some() {
                return Err(failed("Account lock is already on."));
            }
            let Some(LockCounters { generation, seq }) = listing.counters.next() else {
                return Err(failed("Your account’s lock can’t be read. Try again later."));
            };
            let mut live: Vec<&DirectoryEntry> =
                listing.devices.iter().filter(|d| d.revoked_at.is_none()).collect();
            live.sort_by_key(|d| d.device_id != own);
            if live.first().is_none_or(|d| d.device_id != own) {
                return Err(failed("This phone isn’t on the account yet. Try again in a moment."));
            }
            let code = RecoveryCode::generate()?;
            let record = LockRecord::signed(
                &listing.user_id,
                true,
                generation,
                seq,
                &own,
                Some(code.public_key()),
                &own,
                &key,
            );
            let approvals: Vec<serde_json::Value> = live
                .iter()
                .map(|d| {
                    serde_json::json!({
                        "deviceId": d.device_id,
                        "approval": sign_approval(&key, &listing.user_id, generation, &own, &d.chain().subject()),
                    })
                })
                .collect();
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(&inner.edge_url, "account/lock"))
                    .bearer_auth(&token)
                    .json(&serde_json::json!({ "lock": record, "approvals": approvals })),
            )
            .await?;
            // This phone signed it: its pin takes it on the next read.
            crate::account::lock(&inner.lock_pin).pin.confirm(&record);
            Ok(code.display())
        })
        .await
    }

    /// Turn account lock off (this phone must be approved): any device the
    /// person signs in on joins at once, the ones waiting now too.
    pub async fn disable_account_lock(
        &self,
        private_key: Vec<u8>,
        signing_seed: Vec<u8>,
    ) -> Result<AccountLock, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            let key = signing(&signing_seed)?;
            let record = off_record(&inner.directory().await?, &own, &key)?;
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(&inner.edge_url, "account/lock"))
                    .bearer_auth(&token)
                    .json(&serde_json::json!({ "lock": record })),
            )
            .await?;
            Ok(view(&inner.directory().await?, &own))
        })
        .await
    }

    /// Accept the lock record with signature `sig` that the account lists,
    /// turned on by a device this phone didn't see before (F3-4).
    pub async fn confirm_account_lock(
        &self,
        sig: String,
        private_key: Vec<u8>,
    ) -> Result<AccountLock, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key)?;
            let listing = inner.directory().await?;
            let held = listing
                .held
                .as_ref()
                .filter(|r| r.sig == sig)
                .ok_or_else(|| failed("Your account’s lock changed since. Check it again."))?;
            crate::account::lock(&inner.lock_pin).pin.confirm(held);
            Ok(view(&inner.directory().await?, &own))
        })
        .await
    }

    /// The phone's account lock pin as JSON, for the app to store (F3-4).
    pub fn account_lock_pin(&self) -> String {
        serde_json::to_string(&*crate::account::lock(&self.inner.lock_pin))
            .unwrap_or_default()
    }

    /// The pin the app stored earlier. Unreadable text is ignored.
    pub fn set_account_lock_pin(&self, pin: String) {
        if let Ok(pin) = serde_json::from_str::<PhoneLockPin>(&pin) {
            *crate::account::lock(&self.inner.lock_pin) = pin;
        }
    }

    /// Forget the pin (sign-out): the next sign-in reads the account afresh.
    pub fn forget_account_lock_pin(&self) {
        *crate::account::lock(&self.inner.lock_pin) = PhoneLockPin::default();
    }

    /// Sign-out, first step: revoke this phone's own directory entry with its
    /// signature, so every computer drops its key at once (E-04). Best
    /// effort; call [`Account::sign_out`] after it either way.
    pub async fn sign_out_device(&self, private_key: Vec<u8>, signing_seed: Vec<u8>) {
        let inner = self.inner.clone();
        let _ = on_runtime(async move {
            let own = account_device_id(private_key)?;
            let key = signing(&signing_seed)?;
            let listing = inner.directory().await?;
            if !listing
                .devices
                .iter()
                .any(|d| d.device_id == own && d.revoked_at.is_none())
            {
                return Ok(());
            }
            let body = revocation_body(&listing, &own, &own, &key);
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(
                        &inner.edge_url,
                        &format!("account/devices/{own}/revoke"),
                    ))
                    .bearer_auth(&token)
                    .json(&body),
            )
            .await?;
            Ok(())
        })
        .await;
    }
}

/// The join code of a device with these keys, as an approver sees it (the
/// apps show the same code the directory entry gives).
#[uniffi::export]
pub fn phone_join_code(private_key: Vec<u8>, signing_seed: Vec<u8>) -> Result<String, LinkError> {
    let identity = crate::identity(&private_key)?;
    let key = signing(&signing_seed)?;
    let device_id = account_device_id(private_key)?;
    let public = URL_SAFE_NO_PAD.encode(identity.public_key());
    let signing_key = URL_SAFE_NO_PAD.encode(key.public_key());
    Ok(lock::join_code(&lock::Subject {
        device_id: &device_id,
        kind: "phone",
        public_key: &public,
        signing_key: Some(&signing_key),
        admission: 1,
    }))
}

#[cfg(test)]
mod tests {
    use halterio_remote::{Identity, PairingError, RemoteError};

    use super::*;

    const USER: &str = "user_1";

    struct Dev {
        entry: serde_json::Value,
        key: SigningKey,
    }

    fn dev(id: &str, kind: &str) -> Dev {
        let noise = Identity::generate().unwrap();
        let key = SigningKey::generate().unwrap();
        Dev {
            entry: serde_json::json!({
                "deviceId": id, "kind": kind, "name": id, "platform": "macos",
                "publicKey": URL_SAFE_NO_PAD.encode(noise.public_key()),
                "signingKey": URL_SAFE_NO_PAD.encode(key.public_key()),
            }),
            key,
        }
    }

    /// Pair's error screen says what to do about the lock; a refusal without a
    /// reason (the person's, or a computer on 0.14.0) stays the plain one.
    #[test]
    fn a_pairing_the_lock_refused_says_so() {
        let said = |err: RemoteError| crate::LinkError::from(err).to_string();
        let lock = said(PairingError::LockRefused.into());
        assert_eq!(lock, PAIRING_REFUSED);
        assert!(
            lock.contains("Account lock") && lock.contains("restart Halterio"),
            "{lock}"
        );
        let plain = said(RemoteError::Offer("the host rejected the pairing".into()));
        assert!(!plain.contains("Account lock"), "{plain}");
    }

    fn approve(by: &Dev, by_id: &str, target: &mut Dev) {
        let entry: DirectoryEntry = serde_json::from_value(target.entry.clone()).unwrap();
        let approval = sign_approval(&by.key, USER, 1, by_id, &entry.chain().subject());
        target.entry["approvedBy"] = serde_json::to_value(approval).unwrap();
    }

    fn listing(devices: &[&Dev], lock: Option<&LockRecord>) -> Listing {
        serde_json::from_value(serde_json::json!({
            "userId": USER,
            "devices": devices.iter().map(|d| d.entry.clone()).collect::<Vec<_>>(),
            "lock": lock,
        }))
        .unwrap()
    }

    #[test]
    fn an_approved_phone_sees_who_waits_and_trusts_approved_computers_only() {
        let mut mac = dev("mac", "computer");
        let mut phone = dev("phone-1", "phone");
        let spare = dev("spare", "computer");
        // The mac approves itself (the root) and the phone.
        let self_entry: DirectoryEntry = serde_json::from_value(mac.entry.clone()).unwrap();
        mac.entry["approvedBy"] = serde_json::to_value(sign_approval(
            &mac.key,
            USER,
            1,
            "mac",
            &self_entry.chain().subject(),
        ))
        .unwrap();
        approve(&mac, "mac", &mut phone);
        let record = LockRecord::signed(USER, true, 1, 1, "mac", None, "mac", &mac.key);
        let l = listing(&[&mac, &phone, &spare], Some(&record));
        let state = view(&l, "phone-1");
        assert!(state.enabled && state.approved);
        assert_eq!(state.pending.len(), 1);
        assert_eq!(state.pending[0].device_id, "spare");
        assert!(trusts(&l, "mac"));
        assert!(!trusts(&l, "spare"));
        // The spare computer's own view: waiting, with its code.
        let waiting = view(&l, "spare");
        assert!(waiting.enabled && !waiting.approved);
        assert!(waiting.pending.is_empty());
        assert_eq!(waiting.join_code.as_deref().unwrap().len(), 19);
        // It knows where to go: the mac and the phone, both approved.
        let mut approvers: Vec<_> = waiting
            .approvers
            .iter()
            .map(|d| d.device_id.as_str())
            .collect();
        approvers.sort();
        assert_eq!(approvers, ["mac", "phone-1"]);
        // Read as not connected, the mac can't show the request; a phone's
        // connection is never known, and an old read says nothing.
        let offline = |connected: Option<&std::collections::HashSet<String>>| {
            let mut lock = waiting.clone();
            mark_offline(&mut lock, connected);
            let mut ids: Vec<_> = lock.approvers.iter().filter(|d| d.offline).collect();
            ids.sort_by(|a, b| a.device_id.cmp(&b.device_id));
            ids.iter().map(|d| d.device_id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(offline(Some(&Default::default())), ["mac"]);
        assert!(offline(Some(&["mac".to_string()].into())).is_empty());
        assert!(offline(None).is_empty());
        // The list: this device first, then approved, then waiting.
        let list: Vec<_> = state
            .device_list
            .iter()
            .map(|d| (d.device_id.as_str(), d.status.as_str(), d.this_device))
            .collect();
        assert_eq!(
            list,
            [
                ("phone-1", "approved", true),
                ("mac", "approved", false),
                ("spare", "waiting", false)
            ]
        );

        // A record nobody listed signed is read as off: the directory introduces.
        let forged = LockRecord::signed(USER, true, 1, 1, "mac", None, "mac", &spare.key);
        let l = listing(&[&mac, &phone, &spare], Some(&forged));
        assert!(!view(&l, "phone-1").enabled);
        assert!(trusts(&l, "spare"));
    }

    #[test]
    fn a_signed_revocation_names_the_admission() {
        let phone = dev("phone-1", "phone");
        let mut entry = phone.entry.clone();
        entry["admission"] = 2.into();
        let l: Listing =
            serde_json::from_value(serde_json::json!({ "userId": USER, "devices": [entry] }))
                .unwrap();
        let body = revocation_body(&l, "phone-1", "phone-1", &phone.key);
        assert_eq!(body["admission"], 2);
        assert!(lock::verify_b64(
            &URL_SAFE_NO_PAD.encode(phone.key.public_key()),
            &lock::revocation_message(USER, "phone-1", 2, "phone-1"),
            body["sig"].as_str().unwrap(),
        ));
    }

    /// Signing in is enough while the lock is off: every listed device is
    /// trusted, and nothing waits or asks.
    #[test]
    fn without_a_lock_every_signed_in_device_is_open() {
        let mac = dev("mac", "computer");
        let phone = dev("phone-1", "phone");
        let l = listing(&[&mac, &phone], None);
        let state = view(&l, "phone-1");
        assert!(state.available && !state.enabled);
        assert!(state.pending.is_empty() && state.approvers.is_empty());
        assert_eq!(state.devices, 2);
        assert!(state.device_list.iter().all(|d| d.status == "open"));
        assert!(trusts(&l, "mac"));
    }

    /// An approved phone turns the lock off; a waiting one can't. Phones
    /// that pinned the lock take the record, and the device that waited is
    /// trusted from then on.
    #[test]
    fn an_approved_phone_turns_the_lock_off() {
        let mut mac = dev("mac", "computer");
        let mut phone = dev("phone-1", "phone");
        let spare = dev("spare", "computer");
        let own: DirectoryEntry = serde_json::from_value(mac.entry.clone()).unwrap();
        mac.entry["approvedBy"] = serde_json::to_value(sign_approval(
            &mac.key,
            USER,
            1,
            "mac",
            &own.chain().subject(),
        ))
        .unwrap();
        approve(&mac, "mac", &mut phone);
        let on = LockRecord::signed(USER, true, 1, 4, "mac", None, "mac", &mac.key);
        let mut pin = PhoneLockPin::default();
        let mut l = listing(&[&mac, &phone, &spare], Some(&on));
        pin_listing(&mut pin, &mut l);
        assert!(!trusts(&l, "spare"));

        assert!(off_record(&l, "spare", &spare.key).is_err());
        let off = off_record(&l, "phone-1", &phone.key).unwrap();
        assert!(!off.enabled);
        assert_eq!((off.generation, off.seq), (1, 5));

        let mut l = listing(&[&mac, &phone, &spare], Some(&off));
        pin_listing(&mut pin, &mut l);
        assert!(!view(&l, "phone-1").enabled);
        assert!(trusts(&l, "spare"));
        assert!(off_record(&l, "phone-1", &phone.key).is_err(), "already off");
    }

    /// A phone that first reads the account after the lock was turned off
    /// pins nothing, but turning it on counts on from the account's record:
    /// the edge refuses anything else as stale.
    #[test]
    fn turning_the_lock_on_counts_on_from_the_account_s_record() {
        let mac = dev("mac", "computer");
        let phone = dev("phone-1", "phone");
        let counters = |generation, seq| LockCounters { generation, seq };
        let mut never = listing(&[&mac, &phone], None);
        pin_listing(&mut PhoneLockPin::default(), &mut never);
        assert_eq!(never.counters, counters(0, 0));

        let off = LockRecord::signed(USER, false, 3, 6, "mac", None, "mac", &mac.key);
        let mut pin = PhoneLockPin::default();
        let mut l = listing(&[&mac, &phone], Some(&off));
        pin_listing(&mut pin, &mut l);
        assert_eq!(l.lock, None, "an off record isn't pinned");
        assert_eq!(l.counters, counters(3, 6));

        // An older record than the pinned one doesn't count back.
        pin.pin.record = Some(off);
        let older = LockRecord::signed(USER, false, 1, 2, "mac", None, "mac", &mac.key);
        let mut l = listing(&[&mac, &phone], Some(&older));
        pin_listing(&mut pin, &mut l);
        assert_eq!(l.counters, counters(3, 6));

        // Nothing is signed that the edge would refuse.
        const LAST: u64 = (1 << 40) - 1;
        assert_eq!(counters(3, 6).next(), Some(counters(4, 7)));
        assert_eq!(counters(LAST - 1, 6).next(), Some(counters(LAST, 7)));
        assert_eq!(counters(LAST, 6).next(), None);
        assert_eq!(counters(3, u64::MAX).next(), None);
    }

    /// F3-4: a lock turned on by a device the phone didn't see while the
    /// lock was off isn't taken. The phone keeps trusting the computers it
    /// knew, shows the card, and takes the lock once the person accepts it.
    #[test]
    fn a_phone_holds_back_a_lock_from_a_device_it_did_not_know() {
        let mac = dev("mac", "computer");
        let phone = dev("phone-1", "phone");
        let mut pin = PhoneLockPin::default();
        let mut first = listing(&[&mac, &phone], None);
        pin_listing(&mut pin, &mut first);
        assert!(pin.pin.seeded);

        let mut intruder = dev("intruder", "computer");
        intruder.entry["name"] = "mac".into();
        intruder.entry["addedAt"] = 1_764_892_800_000_i64.into();
        let own: DirectoryEntry = serde_json::from_value(intruder.entry.clone()).unwrap();
        intruder.entry["approvedBy"] = serde_json::to_value(sign_approval(
            &intruder.key,
            USER,
            1,
            "intruder",
            &own.chain().subject(),
        ))
        .unwrap();
        let takeover =
            LockRecord::signed(USER, true, 1, 1, "intruder", None, "intruder", &intruder.key);
        let mut l = listing(&[&mac, &phone, &intruder], Some(&takeover));
        pin_listing(&mut pin, &mut l);
        assert_eq!(l.lock, None, "not taken");
        assert!(trusts(&l, "mac"), "the phone keeps working as before");
        let state = view(&l, "phone-1");
        assert!(!state.enabled);
        let card = state.confirm.expect("the person is asked");
        assert_eq!(card.title, "Account lock was turned on from \u{201c}mac\u{201d}");
        assert!(card.body.starts_with("This phone didn\u{2019}t know"), "{}", card.body);
        assert!(card.body.contains("joined your account on"), "{}", card.body);
        assert!(card.body.contains("also called \u{201c}mac\u{201d}"), "{}", card.body);
        // The pin survives a restart of the app as JSON.
        let saved = serde_json::to_string(&pin).unwrap();
        let mut pin: PhoneLockPin = serde_json::from_str(&saved).unwrap();

        // Accepted here: the next read takes it.
        pin.pin.confirm(&takeover);
        let mut l = listing(&[&mac, &phone, &intruder], Some(&takeover));
        pin_listing(&mut pin, &mut l);
        assert_eq!(l.lock.as_ref(), Some(&takeover));
        assert!(!trusts(&l, "mac"));
        assert!(view(&l, "phone-1").confirm.is_none());

        // A device the phone saw before turns it on: taken without asking.
        let mut mac = dev("mac", "computer");
        let mut pin = PhoneLockPin::default();
        pin_listing(&mut pin, &mut listing(&[&mac, &phone], None));
        let own: DirectoryEntry = serde_json::from_value(mac.entry.clone()).unwrap();
        mac.entry["approvedBy"] = serde_json::to_value(sign_approval(
            &mac.key,
            USER,
            1,
            "mac",
            &own.chain().subject(),
        ))
        .unwrap();
        let on = LockRecord::signed(USER, true, 1, 1, "mac", None, "mac", &mac.key);
        let mut l = listing(&[&mac, &phone], Some(&on));
        pin_listing(&mut pin, &mut l);
        assert_eq!(l.lock.as_ref(), Some(&on));
        assert!(view(&l, "phone-1").confirm.is_none());
    }

    #[test]
    fn the_phone_s_join_code_is_its_entry_s() {
        let private = [3u8; 32];
        let seed = [4u8; 32];
        let body =
            crate::account_directory::publish_body(USER, &private, &seed, "Pixel", "android")
                .unwrap();
        let entry: DirectoryEntry = serde_json::from_value(body).unwrap();
        assert_eq!(
            phone_join_code(private.to_vec(), seed.to_vec()).unwrap(),
            entry.chain().join_code()
        );
    }

    /// MB-3: Approve signs only the keys whose code the person compared.
    #[test]
    fn approving_needs_the_code_that_was_shown() {
        let shown: DirectoryEntry = serde_json::from_value(dev("mac-2", "computer").entry).unwrap();
        let code = shown.chain().join_code();
        assert!(check_join_code(&shown, &code).is_ok());
        assert!(check_join_code(&shown, &format!(" {code}\n")).is_ok());
        // The edge lists other keys under the same id and name at the tap.
        let mut swapped = dev("mac-2", "computer").entry;
        swapped["name"] = "mac-2".into();
        let swapped: DirectoryEntry = serde_json::from_value(swapped).unwrap();
        let err = check_join_code(&swapped, &code).unwrap_err();
        assert!(err.to_string().contains("keys changed"), "{err}");
    }
}
