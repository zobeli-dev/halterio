//! Account lock (docs/design/one-connection-model.md §6, P5): a new device of
//! the account counts only once an approved device has signed its keys.
//!
//! This module is the one definition of what gets signed and how a chain of
//! approvals is checked. The edge (`edge/src/account-lock.ts`) and the web
//! app (`apps/web/src/lib/protocol/account-lock.ts`) port it, and
//! `tests/vectors/account-lock.json` pins the bytes for both.
//!
//! - **Approvals.** A directory entry carries `approvedBy = {deviceId,
//!   generation, sig}`: the approver's Ed25519 signature over
//!   [`approval_message`], which binds the account, the lock's generation,
//!   the approver, and the new device's id, kind, both keys and admission.
//!   The lock's root approves itself. `deviceId: "recovery"` means the
//!   recovery code's key signed it ([`RecoveryCode`]).
//! - **The lock record** ([`LockRecord`]) says whether the lock is on, its
//!   generation and root, the recovery code's public key, and a `seq` that
//!   only grows. An approved device signs it ([`lock_message`]), so the edge
//!   can't turn the lock off or swap the root by itself.
//! - **Hosts pin it** ([`LockPin`]): a host that saw the lock on keeps
//!   requiring approvals until it sees a newer record signed by a device it
//!   already trusted. A record the edge drops, rewinds or forges changes
//!   nothing ([`LockPin::apply`]).
//! - **Turning it on is vouched for** (EC-2): while the lock is off, a host
//!   that already knows the account takes a record that turns it on only
//!   when the signer is itself, a device it vouches for (listed when it first
//!   read the account, or trusted under an earlier lock), or the person
//!   confirmed that record on this computer ([`LockPin::confirm`]). A token
//!   holder who publishes a device and turns the lock on with itself as root
//!   is then asked about, not pinned.
//! - **Generations.** Turning the lock on, and resetting it, starts a new
//!   generation: approvals from an older one don't count, so a reset leaves
//!   only its root approved until the others are approved again.
//! - **Admissions.** A device that signed itself out (its own revocation)
//!   can sign in again with the same keys; the directory lists it with a
//!   higher `admission`, which approvals bind, so an old approval can't bring
//!   it back.
//! - **Revoked approvers.** An approval by a device that is revoked now
//!   doesn't count: its key may be in someone else's hands, and nothing dates
//!   a signature. A host re-approves the devices it trusted just before
//!   ([`LockPin::orphans`]), so signing out one phone doesn't strand the
//!   laptop it approved.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

use crate::identity::{blake2s, random_bytes};
use crate::signing::{SIGNATURE_LEN, SigningKey, verify};

/// The approver id of an approval signed with the recovery code's key.
pub const RECOVERY_APPROVER: &str = "recovery";

const APPROVAL_DOMAIN: &str = "halterio-account-approve-v1";
const LOCK_DOMAIN: &str = "halterio-account-lock-v1";
const REVOCATION_DOMAIN: &str = "halterio-account-revoke-v1";
const COSIGN_DOMAIN: &str = "halterio-account-lock-cosign-v1";
const DECLINE_DOMAIN: &str = "halterio-account-lock-decline-v1";
const JOIN_CODE_DOMAIN: &[u8] = b"halterio-join-code-v1\0";
const RECOVERY_DOMAIN: &[u8] = b"halterio-recovery-key-v1\0";

/// One approval of a directory entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    /// The approving device, or [`RECOVERY_APPROVER`].
    pub device_id: String,
    /// The lock generation it was made for.
    pub generation: u64,
    /// base64url Ed25519 signature over [`approval_message`].
    pub sig: String,
}

/// The account's lock, as an approved device signed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockRecord {
    pub enabled: bool,
    /// Starts at 1 when the lock is first turned on; turning it on again or
    /// resetting it adds one.
    pub generation: u64,
    /// Every change adds one. Hosts take only a higher one.
    pub seq: u64,
    /// The device that approved itself for this generation.
    pub root_device_id: String,
    /// base64url Ed25519 public key of the recovery code, while there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_key: Option<String>,
    /// The device that signed this record.
    pub by: String,
    /// base64url signature by `by` over [`lock_message`].
    pub sig: String,
}

/// What an approval and a join code are about: one entry's keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subject<'a> {
    pub device_id: &'a str,
    pub kind: &'a str,
    /// base64url X25519 key.
    pub public_key: &'a str,
    /// base64url Ed25519 key; a Cloud computer has none.
    pub signing_key: Option<&'a str>,
    /// 1 for a device's first time on the account.
    pub admission: u64,
}

/// The message an approval signs: a fixed domain and one field per line.
pub fn approval_message(user_id: &str, generation: u64, approver: &str, s: &Subject) -> String {
    [
        APPROVAL_DOMAIN,
        user_id,
        &generation.to_string(),
        approver,
        s.device_id,
        s.kind,
        s.public_key,
        s.signing_key.unwrap_or(""),
        &s.admission.max(1).to_string(),
    ]
    .join("\n")
}

/// The message a lock record signs (everything but `sig`).
pub fn lock_message(user_id: &str, r: &LockRecord) -> String {
    [
        LOCK_DOMAIN,
        user_id,
        &r.seq.to_string(),
        &r.generation.to_string(),
        if r.enabled { "on" } else { "off" },
        &r.root_device_id,
        r.recovery_key.as_deref().unwrap_or(""),
        &r.by,
    ]
    .join("\n")
}

/// What an older device signs to vouch for a newer one turning the lock on
/// (`cosign` at the edge): the record's fields under a domain of their own,
/// so a co-signature is never the author's signature too (F3-15).
pub fn cosign_message(user_id: &str, r: &LockRecord) -> String {
    let mut message = lock_message(user_id, r);
    message.replace_range(..LOCK_DOMAIN.len(), COSIGN_DOMAIN);
    message
}

/// What a device signs to say "not now" to the account lock prompt: the
/// edge silences the prompt on that device only (F3-3).
pub fn decline_message(user_id: &str, device_id: &str) -> String {
    [DECLINE_DOMAIN, user_id, device_id].join("\n")
}

/// `key` (device `device_id`) says not now to the lock prompt.
pub fn sign_decline(key: &SigningKey, user_id: &str, device_id: &str) -> String {
    b64(&key.sign(decline_message(user_id, device_id).as_bytes()))
}

/// The message a revocation signs: `by` (the device itself, or an approved
/// one) takes `device_id`'s admission `admission` off the account.
pub fn revocation_message(user_id: &str, device_id: &str, admission: u64, by: &str) -> String {
    [
        REVOCATION_DOMAIN,
        user_id,
        device_id,
        &admission.max(1).to_string(),
        by,
    ]
    .join("\n")
}

/// The code a joining device shows and the approving devices show next to
/// its name: `4821-0937-5512-6630`, 16 digits (53 bits) of a BLAKE2s over the
/// entry's id, kind and both keys. Swapping either key changes it, and
/// finding other keys with the same code is far out of reach while someone
/// waits.
pub fn join_code(s: &Subject) -> String {
    let digest = blake2s(&[
        JOIN_CODE_DOMAIN,
        s.device_id.as_bytes(),
        b"\n",
        s.kind.as_bytes(),
        b"\n",
        s.public_key.as_bytes(),
        b"\n",
        s.signing_key.unwrap_or("").as_bytes(),
    ]);
    let n = u64::from_be_bytes(digest[..8].try_into().expect("8 bytes")) % 10_u64.pow(16);
    let digits = format!("{n:016}");
    digits
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).expect("ascii"))
        .collect::<Vec<_>>()
        .join("-")
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// Whether `sig` (base64url) is `key`'s (base64url) signature over `message`.
pub fn verify_b64(key: &str, message: &str, sig: &str) -> bool {
    let (Some(key), Some(sig)) = (unb64(key), unb64(sig)) else {
        return false;
    };
    key.len() == 32 && sig.len() == SIGNATURE_LEN && verify(&key, message.as_bytes(), &sig)
}

/// `key` approves `s` as `approver` for `generation`.
pub fn sign_approval(
    key: &SigningKey,
    user_id: &str,
    generation: u64,
    approver: &str,
    s: &Subject,
) -> Approval {
    let sig = key.sign(approval_message(user_id, generation, approver, s).as_bytes());
    Approval {
        device_id: approver.to_string(),
        generation,
        sig: b64(&sig),
    }
}

/// `key` (device `by`) revokes `device_id`'s admission `admission`.
pub fn sign_revocation(
    key: &SigningKey,
    user_id: &str,
    device_id: &str,
    admission: u64,
    by: &str,
) -> String {
    b64(&key.sign(revocation_message(user_id, device_id, admission, by).as_bytes()))
}

impl LockRecord {
    /// A record signed by `key`, the signing key of `by`.
    #[allow(clippy::too_many_arguments)]
    pub fn signed(
        user_id: &str,
        enabled: bool,
        generation: u64,
        seq: u64,
        root_device_id: &str,
        recovery_key: Option<String>,
        by: &str,
        key: &SigningKey,
    ) -> LockRecord {
        let mut record = LockRecord {
            enabled,
            generation,
            seq,
            root_device_id: root_device_id.to_string(),
            recovery_key,
            by: by.to_string(),
            sig: String::new(),
        };
        record.sig = b64(&key.sign(lock_message(user_id, &record).as_bytes()));
        record
    }

    /// Whether `signing_key` (base64url) signed this record.
    pub fn signed_by(&self, user_id: &str, signing_key: &str) -> bool {
        verify_b64(signing_key, &lock_message(user_id, self), &self.sig)
    }
}

/// One directory entry, as the chain sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainEntry {
    pub device_id: String,
    pub kind: String,
    pub public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    #[serde(default = "one")]
    pub admission: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<Approval>,
    #[serde(default)]
    pub revoked: bool,
}

fn one() -> u64 {
    1
}

impl ChainEntry {
    pub fn subject(&self) -> Subject<'_> {
        Subject {
            device_id: &self.device_id,
            kind: &self.kind,
            public_key: &self.public_key,
            signing_key: self.signing_key.as_deref(),
            admission: self.admission,
        }
    }

    pub fn join_code(&self) -> String {
        join_code(&self.subject())
    }
}

/// The live entries `lock` approves: its root, self-approved for its
/// generation, and every entry an approved device (or the recovery key)
/// signed for that generation. Revoked entries neither count nor approve.
/// Empty when the lock is off.
pub fn approved_ids(user_id: &str, lock: &LockRecord, entries: &[ChainEntry]) -> BTreeSet<String> {
    let mut approved = BTreeSet::new();
    if !lock.enabled {
        return approved;
    }
    let live: Vec<&ChainEntry> = entries.iter().filter(|e| !e.revoked).collect();
    // An id listed twice is a broken directory: count neither.
    let mut seen = BTreeMap::<&str, usize>::new();
    for e in &live {
        *seen.entry(e.device_id.as_str()).or_default() += 1;
    }
    let live: Vec<&ChainEntry> = live
        .into_iter()
        .filter(|e| seen[e.device_id.as_str()] == 1)
        .collect();
    let valid = |e: &ChainEntry, approver_key: &str| -> bool {
        let Some(a) = &e.approved_by else {
            return false;
        };
        a.generation == lock.generation
            && verify_b64(
                approver_key,
                &approval_message(user_id, a.generation, &a.device_id, &e.subject()),
                &a.sig,
            )
    };
    let Some(root) = live.iter().find(|e| e.device_id == lock.root_device_id) else {
        return approved;
    };
    let root_ok = root
        .approved_by
        .as_ref()
        .is_some_and(|a| a.device_id == root.device_id)
        && root.signing_key.as_deref().is_some_and(|k| valid(root, k));
    if !root_ok {
        return approved;
    }
    approved.insert(root.device_id.clone());
    loop {
        let mut grew = false;
        for e in &live {
            if approved.contains(&e.device_id) {
                continue;
            }
            let Some(a) = &e.approved_by else { continue };
            let key = if a.device_id == RECOVERY_APPROVER {
                lock.recovery_key.as_deref()
            } else if approved.contains(&a.device_id) {
                live.iter()
                    .find(|x| x.device_id == a.device_id)
                    .and_then(|x| x.signing_key.as_deref())
            } else {
                None
            };
            if key.is_some_and(|k| valid(e, k)) {
                approved.insert(e.device_id.clone());
                grew = true;
            }
        }
        if !grew {
            return approved;
        }
    }
}

/// A device a host trusts while the lock is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trusted {
    pub public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    #[serde(default = "one")]
    pub admission: u64,
}

/// What a host keeps of the lock between directory reads (and restarts):
/// the newest record it accepted and, while that record is on, the devices
/// it trusted after the last read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockPin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<LockRecord>,
    #[serde(default)]
    pub trusted: BTreeMap<String, Trusted>,
    /// This host has read the account's directory before (EC-2): a record
    /// that turns the lock on is no longer taken on the directory's word
    /// alone. False for a pin from before this rule; [`Self::seed`] sets it
    /// from the directory copy the host kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seeded: bool,
    /// The devices this host vouches for while the lock is off: those listed
    /// when it first read the account, and those it trusted under a lock
    /// that was turned off since. One of them (with the same keys) may turn
    /// the lock on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vouched: BTreeMap<String, Trusted>,
    /// The signature of a record that turns the lock on which the person
    /// accepted on this computer ([`Self::confirm`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<String>,
}

/// Why a host kept its pin instead of the record the directory offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Its `seq` isn't higher than the pinned one's (a rewind or a replay).
    Stale,
    /// Its signer isn't a live entry with a signing key.
    UnknownSigner,
    BadSignature,
    /// The pinned lock is on and the signer isn't a device this host trusts.
    Untrusted,
    /// It turns the lock on, but its signer isn't approved by it.
    NotInChain,
    /// It goes back to an older generation.
    OlderGeneration,
    /// It turns the lock on, signed by a device this host doesn't vouch
    /// for: the person confirms it on this computer first (EC-2).
    Unconfirmed,
}

impl Refusal {
    pub fn describe(self) -> &'static str {
        match self {
            Refusal::Stale => "it isn't newer than the one this computer has",
            Refusal::UnknownSigner => "its signer isn't on the account",
            Refusal::BadSignature => "its signature doesn't check out",
            Refusal::Untrusted => "a device this computer doesn't trust signed it",
            Refusal::NotInChain => "its signer isn't approved under it",
            Refusal::OlderGeneration => "it goes back to an older lock",
            Refusal::Unconfirmed => {
                "a device this computer doesn’t know from before turned it on; confirm it here first"
            }
        }
    }
}

/// What [`LockPin::apply`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The devices to trust now, by id. `None` while the lock is off: the
    /// directory introduces devices as in P1.
    pub approved: Option<BTreeSet<String>>,
    /// The offered record wasn't taken, and why.
    pub refused: Option<Refusal>,
    /// The pin changed (save it).
    pub changed: bool,
}

impl LockPin {
    /// Whether the pinned lock is on.
    pub fn locked(&self) -> bool {
        self.record.as_ref().is_some_and(|r| r.enabled)
    }

    /// Take `offered` if it should replace the pinned record, then work out
    /// which `entries` to trust.
    ///
    /// - With nothing pinned (a host's first read), the directory's record
    ///   is taken when it checks out: the account introduces, as without the
    ///   lock.
    /// - With a lock pinned on, a newer record counts only when a device
    ///   this host trusted signed it. A missing, older, forged or
    ///   unapproved record leaves the pin as it was, and the host keeps
    ///   checking approvals against it.
    pub fn apply(
        &mut self,
        user_id: &str,
        offered: Option<&LockRecord>,
        entries: &[ChainEntry],
    ) -> Applied {
        self.apply_as(user_id, offered, entries, None)
    }

    /// [`Self::apply`] on the host whose directory id is `local`: a record
    /// it signed itself is vouched for.
    ///
    /// While the lock is off, a host that read the account before
    /// ([`Self::seeded`]) takes a record that turns it on only from itself,
    /// from a device it vouches for, or once the person confirmed it here
    /// ([`Refusal::Unconfirmed`] until then). The first read of an account
    /// takes the directory's record as before, and vouches for the devices
    /// it lists.
    pub fn apply_as(
        &mut self,
        user_id: &str,
        offered: Option<&LockRecord>,
        entries: &[ChainEntry],
        local: Option<&str>,
    ) -> Applied {
        self.apply_vouching(user_id, offered, entries, local, &BTreeSet::new())
    }

    /// [`Self::apply_as`] on a Cloud computer, which has no screen to accept
    /// a lock on: it also vouches for a signer whose Direct Link key is in
    /// `controllers` (base64url), the keys paired here by code with `admin`
    /// (the computer that set it up, F3-6).
    ///
    /// An offered record that is off changes nothing while the pin isn't on
    /// (F3-3): there is nothing for it to turn off, and taking it would let
    /// one record with a huge `seq` refuse every later one.
    pub fn apply_vouching(
        &mut self,
        user_id: &str,
        offered: Option<&LockRecord>,
        entries: &[ChainEntry],
        local: Option<&str>,
        controllers: &BTreeSet<String>,
    ) -> Applied {
        let mut changed = false;
        let mut refused = None;
        let offered = offered.filter(|r| r.enabled || self.locked());
        if let Some(offered) = offered
            && self.record.as_ref() != Some(offered)
        {
            match self.check(user_id, offered, entries, local, controllers) {
                Ok(()) => {
                    self.record = Some(offered.clone());
                    self.confirmed = None;
                    changed = true;
                }
                Err(why) => refused = Some(why),
            }
        }
        if !self.seeded {
            self.seed(entries);
            changed = true;
        }
        let approved = match &self.record {
            Some(record) if record.enabled => {
                let ids = approved_ids(user_id, record, entries);
                let trusted: BTreeMap<String, Trusted> = entries
                    .iter()
                    .filter(|e| ids.contains(&e.device_id) && !e.revoked)
                    .map(|e| {
                        (
                            e.device_id.clone(),
                            Trusted {
                                public_key: e.public_key.clone(),
                                signing_key: e.signing_key.clone(),
                                admission: e.admission,
                            },
                        )
                    })
                    .collect();
                if trusted != self.trusted {
                    self.trusted = trusted;
                    changed = true;
                }
                Some(ids)
            }
            _ => {
                if !self.trusted.is_empty() {
                    // The lock went off: who it trusted may turn it on again.
                    let trusted = std::mem::take(&mut self.trusted);
                    self.vouched.extend(trusted);
                    changed = true;
                }
                None
            }
        };
        Applied {
            approved,
            refused,
            changed,
        }
    }

    fn check(
        &self,
        user_id: &str,
        offered: &LockRecord,
        entries: &[ChainEntry],
        local: Option<&str>,
        controllers: &BTreeSet<String>,
    ) -> Result<(), Refusal> {
        if let Some(pinned) = &self.record {
            if offered.seq <= pinned.seq {
                return Err(Refusal::Stale);
            }
            if pinned.enabled && offered.generation < pinned.generation {
                return Err(Refusal::OlderGeneration);
            }
        }
        let signer = entries
            .iter()
            .find(|e| e.device_id == offered.by && !e.revoked)
            .ok_or(Refusal::UnknownSigner)?;
        let key = signer
            .signing_key
            .as_deref()
            .ok_or(Refusal::UnknownSigner)?;
        if !offered.signed_by(user_id, key) {
            return Err(Refusal::BadSignature);
        }
        if self.locked() {
            // The signer must be a device this host trusted, with the keys
            // it trusted it with.
            let trusted = self.trusted.get(&offered.by).ok_or(Refusal::Untrusted)?;
            if trusted.signing_key.as_deref() != Some(key)
                || trusted.public_key != signer.public_key
            {
                return Err(Refusal::Untrusted);
            }
        }
        if offered.enabled && !approved_ids(user_id, offered, entries).contains(&offered.by) {
            return Err(Refusal::NotInChain);
        }
        if offered.enabled && !self.locked() && self.seeded {
            // Turning the lock on (EC-2): only from a device this host
            // knew before, or with the person's say-so here.
            let vouched = local == Some(offered.by.as_str())
                || self.confirmed.as_deref() == Some(offered.sig.as_str())
                || controllers.contains(&signer.public_key)
                || self.vouched.get(&offered.by).is_some_and(|v| {
                    v.signing_key.as_deref() == Some(key) && v.public_key == signer.public_key
                });
            if !vouched {
                return Err(Refusal::Unconfirmed);
            }
        }
        Ok(())
    }

    /// Vouch for the devices `entries` lists (live, with a signing key) as
    /// the ones this host knew before: its first read of the account, or,
    /// for a pin from before [`Self::seeded`], the directory copy it kept.
    /// While the lock is on this vouches for nobody new: the devices it
    /// trusts are vouched for once it goes off.
    pub fn seed(&mut self, entries: &[ChainEntry]) {
        self.seeded = true;
        if self.locked() {
            return;
        }
        for e in entries.iter().filter(|e| !e.revoked) {
            if e.signing_key.is_none() {
                continue;
            }
            self.vouched
                .entry(e.device_id.clone())
                .or_insert_with(|| Trusted {
                    public_key: e.public_key.clone(),
                    signing_key: e.signing_key.clone(),
                    admission: e.admission,
                });
        }
    }

    /// The person accepted `record` (one [`Refusal::Unconfirmed`] held back)
    /// on this computer: the next read takes it.
    pub fn confirm(&mut self, record: &LockRecord) {
        self.confirmed = Some(record.sig.clone());
    }

    /// "Reset account lock on this computer": forget the pinned record and
    /// every device this host trusted or vouched for. The host acts as with
    /// the lock off until the person confirms the record the directory
    /// lists ([`Self::confirm`]), or one this host signs itself. It needs no
    /// approved device, so it also undoes a lock pinned by mistake.
    pub fn forget(&mut self) {
        *self = LockPin {
            seeded: true,
            ..LockPin::default()
        };
    }

    /// Entries this host trusted that `approved` (the result of the last
    /// [`Self::apply`], computed before it replaced `trusted`) no longer
    /// covers only because their approver was revoked, with their keys and
    /// admission unchanged and the lock still in the same generation. An
    /// approved device re-approves these, so one device signing out doesn't
    /// strand the devices it approved. New entries a revoked key signed
    /// afterwards aren't here: this host never trusted them.
    pub fn orphans<'a>(
        previous: &LockPin,
        current: &LockRecord,
        approved: &BTreeSet<String>,
        entries: &'a [ChainEntry],
    ) -> Vec<&'a ChainEntry> {
        let Some(before) = &previous.record else {
            return Vec::new();
        };
        if !before.enabled || !current.enabled || before.generation != current.generation {
            return Vec::new();
        }
        entries
            .iter()
            .filter(|e| !e.revoked && !approved.contains(&e.device_id))
            .filter(|e| {
                previous.trusted.get(&e.device_id).is_some_and(|t| {
                    t.public_key == e.public_key
                        && t.signing_key == e.signing_key
                        && t.admission == e.admission
                })
            })
            .filter(|e| {
                e.approved_by.as_ref().is_some_and(|a| {
                    a.device_id != RECOVERY_APPROVER
                        && entries
                            .iter()
                            .any(|x| x.device_id == a.device_id && x.revoked)
                })
            })
            .collect()
    }
}

/// A recovery code: 24 characters of Crockford base32 (120 bits), shown once
/// as `K7QM-2XPA-…`. Its Ed25519 key ([`Self::signing_key`]) signs approvals
/// as [`RECOVERY_APPROVER`]; the lock record holds only the public key, so the
/// edge never sees the code, and 120 bits are far beyond guessing it from
/// that key.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryCode(String);

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RECOVERY_LEN: usize = 24;

impl RecoveryCode {
    pub fn generate() -> crate::Result<RecoveryCode> {
        let bytes: [u8; 15] = random_bytes()?;
        Ok(Self::from_bytes(&bytes))
    }

    /// The code for 15 bytes (tests and vectors).
    pub fn from_bytes(bytes: &[u8; 15]) -> RecoveryCode {
        let mut bits: u128 = 0;
        for b in bytes {
            bits = (bits << 8) | u128::from(*b);
        }
        let text = (0..RECOVERY_LEN)
            .rev()
            .map(|i| CROCKFORD[((bits >> (i * 5)) & 31) as usize] as char)
            .collect();
        RecoveryCode(text)
    }

    /// A typed or pasted code: case, whitespace (a Windows `\r\n`, a
    /// non-breaking space) and dashes (`-`, `‐`, `–`, `—`, `−`) don't matter,
    /// and `O`, `I` and `L` read as `0`, `1` and `1`.
    pub fn parse(text: &str) -> Option<RecoveryCode> {
        let mut out = String::with_capacity(RECOVERY_LEN);
        for c in text.chars() {
            if c.is_whitespace() || matches!(c, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}') {
                continue;
            }
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            if !CROCKFORD.contains(&(c as u8)) || !c.is_ascii() {
                return None;
            }
            out.push(c);
        }
        (out.len() == RECOVERY_LEN).then_some(RecoveryCode(out))
    }

    /// `XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`.
    pub fn display(&self) -> String {
        self.0
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).expect("ascii"))
            .collect::<Vec<_>>()
            .join("-")
    }

    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_seed(blake2s(&[RECOVERY_DOMAIN, self.0.as_bytes()]))
    }

    /// The public key a lock record holds, base64url.
    pub fn public_key(&self) -> String {
        b64(&self.signing_key().public_key())
    }
}

impl std::fmt::Debug for RecoveryCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryCode(…)")
    }
}

#[cfg(test)]
#[path = "account_lock_tests.rs"]
mod tests;
