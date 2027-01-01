//! The account device directory from the phone
//! (docs/design/one-connection-model.md §3, P1).
//!
//! Signed in, the phone publishes its own entry: an id derived from its
//! Direct Link key, its X25519 key and its Ed25519 signing key, with a proof
//! signed by the signing key. Every computer of the account that has remote
//! access on mirrors it as a paired device with a phone's default scopes, so
//! the phone can resume Direct Link with it and no QR code.
//! [`crate::connect_computer`] prefers that, on the addresses the computer
//! listed, over Direct Link through the relay (`dl` frames, Noise end to end,
//! P2). A computer whose Halterio is too old for that is
//! refused, never dialed plaintext (P6): only a Cloud session's machine
//! ([`takes_plaintext`]) still gets the relay's plaintext frames.
//!
//! The capability comes from the registry row the edge serves, so the phone
//! pins it (WB-1): a computer once seen speaking `dl` keeps being dialed
//! that way, whatever a later row says, and a failed `dl` handshake or a key
//! the directory doesn't vouch for is an error, not a fallback. The app
//! keeps the pins ([`Account::dl_pins`], [`Account::add_dl_pins`]).
//!
//! A Cloud computer (kind `cloud`) mirrors the directory too
//! (crates/engine/src/cloud_computer_link.rs): the phone reaches it at its
//! public URL (the entry's address) or through the relay, with its own key
//! and a phone's scopes there, and needs no pairing. It isn't in the
//! registry, so its kind is what says it speaks `dl`: it serves nothing
//! else through the relay.
//!
//! The apps keep the signing key's 32-byte seed next to the Direct Link key
//! (Keychain / Keystore), minted the same way.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use halterio_remote::{SigningKey, directory_proof_message};
use serde::Deserialize;

use crate::account::{Account, endpoint, http, malformed, send};
use crate::{LinkError, identity, on_runtime};

/// How long dials share one read of the directory: every computer needs it at
/// the same moment when the app opens or comes back.
const SHARED_FOR: Duration = Duration::from_secs(5);

type DirectoryRead = futures::future::Shared<futures::future::BoxFuture<'static, Option<Arc<Listing>>>>;

/// The directory as dials share it.
#[derive(Default)]
pub(crate) struct DirectoryReads {
    last: Option<(SystemTime, Arc<Listing>)>,
    under_way: Option<DirectoryRead>,
}

/// How the relay reaches a computer (WB-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RelayPlan {
    /// Direct Link through the relay, with this host key.
    Dl([u8; 32]),
    /// Plaintext frames: a Cloud session's machine ([`takes_plaintext`]).
    Plain,
    /// It's too old for `dl`, or there is no key to trust for it: refuse.
    Refuse(String),
}

/// Whether `device_id` is reached with the relay's plaintext frames: only a
/// Cloud session's machine, which mirrors no directory and so can't tell
/// this phone's key. The edge made that machine and its id, so it can't pass
/// off one of the person's computers as one.
pub(crate) fn takes_plaintext(device_id: &str) -> bool {
    device_id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX)
}

/// What to say about a computer whose Halterio can't take Direct Link
/// through the relay (before 0.10).
pub(crate) const TOO_OLD: &str =
    "This computer runs an older Halterio that can’t connect securely. Update Halterio there.";

/// What to say when a computer that speaks Direct Link can't be reached
/// securely: never a plaintext fallback.
pub(crate) const NOT_SECURE: &str =
    "Halterio couldn’t check this computer’s key, so it didn’t connect. Try again in a moment.";

/// Pick the relay route for `device_id` (WB-1, P6). `advertised` is the
/// registry row's `relay-noise-v1` (`None` without a row); `pinned` says the
/// phone saw it before. `listing` is `None` when the directory couldn't be
/// read.
pub(crate) fn relay_plan(
    listing: Option<&Listing>,
    device_id: &str,
    own_id: &str,
    advertised: Option<bool>,
    pinned: bool,
) -> RelayPlan {
    let cloud = listing.is_some_and(|l| is_cloud(l, device_id));
    if !(advertised == Some(true) || pinned || cloud) {
        if takes_plaintext(device_id) {
            return RelayPlan::Plain;
        }
        if advertised == Some(false) {
            return RelayPlan::Refuse(TOO_OLD.into());
        }
    }
    match listing.and_then(|l| relay_route(l, device_id, own_id)) {
        Some(key) => RelayPlan::Dl(key),
        None => RelayPlan::Refuse(NOT_SECURE.into()),
    }
}

/// The key the directory lists for computer `device_id`, unrevoked.
pub(crate) fn listed_host_key(listing: &Listing, device_id: &str) -> Option<[u8; 32]> {
    let host = listing
        .devices
        .iter()
        .find(|d| d.device_id == device_id && d.revoked_at.is_none() && is_host(&d.kind))?;
    URL_SAFE_NO_PAD
        .decode(&host.public_key)
        .ok()?
        .try_into()
        .ok()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectoryEntry {
    pub device_id: String,
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub platform: String,
    pub public_key: String,
    #[serde(default)]
    pub signing_key: Option<String>,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub revoked_at: Option<i64>,
    /// It revoked itself with a signature (sign-out): it may sign in again.
    #[serde(default)]
    pub self_revoked: bool,
    /// How many times the id joined the account (P5).
    #[serde(default = "one")]
    pub admission: u64,
    /// Its approval, while account lock is on (P5, `account_lock.rs`).
    #[serde(default)]
    pub approved_by: Option<halterio_remote::Approval>,
    /// When it joined (epoch ms).
    #[serde(default)]
    pub added_at: Option<i64>,
}

fn one() -> u64 {
    1
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    pub user_id: String,
    pub devices: Vec<DirectoryEntry>,
    /// The lock record that counts on this phone: the directory's as read,
    /// then the phone's pin after [`crate::account_lock::pin_listing`].
    #[serde(default)]
    pub lock: Option<halterio_remote::LockRecord>,
    /// The directory's record when the phone's pin holds it back: a device
    /// the phone didn't know turned the lock on (F3-4).
    #[serde(skip)]
    pub held: Option<halterio_remote::LockRecord>,
    /// What the next lock record counts on from.
    #[serde(skip)]
    pub counters: LockCounters,
}

/// The highest `generation` and `seq` of the directory's lock record and the
/// phone's pin. They differ when the lock went off before this phone's first
/// read: the pin ignores a record that is off, but the edge counts on from it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LockCounters {
    pub generation: u64,
    pub seq: u64,
}

impl LockCounters {
    /// The edge takes no counter from here on (`MAX_COUNTER`,
    /// `edge/src/account-lock.ts`).
    const END: u64 = 1 << 40;

    /// The next record's counters; `None` when the edge would refuse them.
    pub fn next(self) -> Option<Self> {
        let next = |n: u64| n.checked_add(1).filter(|n| *n < Self::END);
        Some(Self { generation: next(self.generation)?, seq: next(self.seq)? })
    }
}

pub(crate) fn seed(bytes: &[u8]) -> Result<[u8; 32], LinkError> {
    bytes.try_into().map_err(|_| LinkError::Failed {
        message: "a signing key seed is 32 bytes".into(),
    })
}

/// The public half of a signing key seed (any 32 bytes are a seed).
#[uniffi::export]
pub fn signing_public_key(signing_seed: Vec<u8>) -> Result<Vec<u8>, LinkError> {
    Ok(SigningKey::from_seed(seed(&signing_seed)?)
        .public_key()
        .to_vec())
}

/// This phone's id in the account directory: `phone-` and its Direct Link
/// key's fingerprint, so it needs no storage of its own and changes only
/// with the key.
#[uniffi::export]
pub fn account_device_id(private_key: Vec<u8>) -> Result<String, LinkError> {
    let identity = identity(&private_key)?;
    Ok(format!("phone-{}", identity.fingerprint().replace('-', "")))
}

/// The entry this phone publishes, with its proof for `user_id`.
pub(crate) fn publish_body(
    user_id: &str,
    private_key: &[u8],
    signing_seed: &[u8],
    name: &str,
    platform: &str,
) -> Result<serde_json::Value, LinkError> {
    let identity = identity(private_key)?;
    let signing = SigningKey::from_seed(seed(signing_seed)?);
    let device_id = account_device_id(private_key.to_vec())?;
    let public = *identity.public_key();
    let signing_public = signing.public_key();
    let proof = signing.sign(
        directory_proof_message(user_id, &device_id, "phone", &public, &signing_public).as_bytes(),
    );
    Ok(serde_json::json!({
        "deviceId": device_id,
        "kind": "phone",
        "name": name,
        "platform": platform,
        "publicKey": URL_SAFE_NO_PAD.encode(public),
        "signingKey": URL_SAFE_NO_PAD.encode(signing_public),
        "addresses": [],
        "proof": URL_SAFE_NO_PAD.encode(proof),
    }))
}

/// Whether `listing` already has this phone as `body` would publish it.
/// Whether the phone should publish `body`: not when the directory lists it
/// as it is, and never when another device removed it. Removing is final, lock
/// on or off: it's how the person answers a stolen phone, whose keys and
/// sign-in the thief holds. After its own sign-out it may join again.
pub(crate) fn needs_publish(listing: &Listing, body: &serde_json::Value) -> bool {
    let removed_by_another = listing.devices.iter().any(|d| {
        d.device_id == body["deviceId"] && d.revoked_at.is_some() && !d.self_revoked
    });
    !removed_by_another && !listed(listing, body)
}

fn listed(listing: &Listing, body: &serde_json::Value) -> bool {
    listing.devices.iter().any(|d| {
        d.device_id == body["deviceId"]
            && d.revoked_at.is_none()
            && d.public_key == body["publicKey"]
            && d.signing_key.as_deref() == body["signingKey"].as_str()
            && d.name == body["name"]
            && d.platform == body["platform"]
    })
}

/// The kinds of host a phone dials with its own account key: computers,
/// and Cloud computers.
fn is_host(kind: &str) -> bool {
    kind == "computer" || kind == "cloud"
}

/// Whether `device_id` is a Cloud computer in the directory: it speaks only
/// `dl` through the relay, whatever the registry says (it has no row there).
pub(crate) fn is_cloud(listing: &Listing, device_id: &str) -> bool {
    listing
        .devices
        .iter()
        .any(|d| d.device_id == device_id && d.revoked_at.is_none() && d.kind == "cloud")
}

/// Where Direct Link reaches computer `device_id` with this phone's key:
/// its key and addresses, when the directory lists it with some and lists
/// this phone too (so the computer mirrored it).
pub(crate) fn direct_route(
    listing: &Listing,
    device_id: &str,
    own_id: &str,
) -> Option<([u8; 32], Vec<String>)> {
    listing
        .devices
        .iter()
        .find(|d| d.device_id == own_id && d.revoked_at.is_none())?;
    let host = listing
        .devices
        .iter()
        .find(|d| d.device_id == device_id && d.revoked_at.is_none() && is_host(&d.kind))?;
    if host.addresses.is_empty() || !crate::account_lock::trusts(listing, device_id) {
        return None;
    }
    let key: [u8; 32] = URL_SAFE_NO_PAD
        .decode(&host.public_key)
        .ok()?
        .try_into()
        .ok()?;
    Some((key, host.addresses.clone()))
}

/// The key to reach computer `device_id` with through the relay: its own,
/// when the directory lists it and this phone (so the computer mirrored the
/// phone) unrevoked.
pub(crate) fn relay_route(listing: &Listing, device_id: &str, own_id: &str) -> Option<[u8; 32]> {
    listing
        .devices
        .iter()
        .find(|d| d.device_id == own_id && d.revoked_at.is_none())?;
    let host = listing
        .devices
        .iter()
        .find(|d| d.device_id == device_id && d.revoked_at.is_none() && is_host(&d.kind))?;
    // While account lock is on, only a key the approval chain vouches for.
    if !crate::account_lock::trusts(listing, device_id) {
        return None;
    }
    URL_SAFE_NO_PAD
        .decode(&host.public_key)
        .ok()?
        .try_into()
        .ok()
}

impl crate::account::Inner {
    pub(crate) async fn directory(self: &Arc<Self>) -> Result<Listing, LinkError> {
        self.directory_as(None).await
    }

    /// The directory, read as this phone `own`: the edge then ends this
    /// sign-in when the phone is removed from the account (E-04).
    async fn directory_as(self: &Arc<Self>, own: Option<&str>) -> Result<Listing, LinkError> {
        let token = self.bearer().await?;
        let path = match own {
            Some(own) => format!("account/devices?device={own}"),
            None => "account/devices".into(),
        };
        let value = send(http().get(endpoint(&self.edge_url, &path)).bearer_auth(&token)).await?;
        let mut listing: Listing = serde_json::from_value(value).map_err(malformed)?;
        crate::account_lock::pin_listing(&mut crate::account::lock(&self.lock_pin), &mut listing);
        // Every read counts for the dials after it, so what one just changed
        // (the lock, this phone's own entry) is never dialed by an older list.
        crate::account::lock(&self.directory_reads).last =
            Some((SystemTime::now(), Arc::new(listing.clone())));
        Ok(listing)
    }

    /// The directory for a dial: one read for every computer dialed at the
    /// same time. `None` when it couldn't be read. Pairing reads it itself
    /// ([`Account::listed_key`]), always anew.
    pub(crate) fn directory_shared(self: &Arc<Self>) -> DirectoryRead {
        use futures::FutureExt as _;
        let mut reads = crate::account::lock(&self.directory_reads);
        if let Some((at, listing)) = &reads.last
            && at.elapsed().is_ok_and(|age| age < SHARED_FOR)
        {
            return futures::future::ready(Some(listing.clone())).boxed().shared();
        }
        if let Some(read) = &reads.under_way {
            return read.clone();
        }
        let inner = self.clone();
        // Its own task: the read goes on when the dial that began it ends.
        let task = crate::RUNTIME.spawn(async move {
            let read = crate::wake::until_fresh(|| inner.directory()).await;
            crate::account::lock(&inner.directory_reads).under_way = None;
            read.ok().map(Arc::new)
        });
        let read = task.map(|read| read.ok().flatten()).boxed().shared();
        reads.under_way = Some(read.clone());
        read
    }

    /// Make the last reading too old to share.
    #[cfg(test)]
    pub(crate) fn age_directory(&self) {
        if let Some((at, _)) = &mut crate::account::lock(&self.directory_reads).last {
            *at -= SHARED_FOR * 2;
        }
    }

    /// The directory as last read, however long ago.
    pub(crate) fn directory_known(&self) -> Option<Arc<Listing>> {
        crate::account::lock(&self.directory_reads)
            .last
            .as_ref()
            .map(|(_, listing)| listing.clone())
    }
}

#[uniffi::export]
impl Account {
    /// Introduce this phone to the account's computers: publish its keys to
    /// the account device directory. A no-op when it's already listed as is.
    /// An edge without the directory (404) is not an error: the phone keeps
    /// using the relay.
    pub async fn publish_device(
        &self,
        private_key: Vec<u8>,
        signing_seed: Vec<u8>,
        name: String,
        platform: String,
    ) -> Result<(), LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let own = account_device_id(private_key.clone())?;
            let listing = match inner.directory_as(Some(&own)).await {
                Ok(listing) => listing,
                Err(LinkError::Refused { code, .. }) if code == "not_found" => return Ok(()),
                Err(err) => return Err(err),
            };
            let body = publish_body(
                &listing.user_id,
                &private_key,
                &signing_seed,
                &name,
                &platform,
            )?;
            if !needs_publish(&listing, &body) {
                return Ok(());
            }
            let token = inner.bearer().await?;
            send(
                http()
                    .post(endpoint(&inner.edge_url, "account/devices"))
                    .bearer_auth(&token)
                    .json(&body),
            )
            .await?;
            Ok(())
        })
        .await
    }

    /// The key the account directory lists for computer `device_id`, or
    /// `None` when it lists none (MB-1: a new pairing may not take a listed
    /// computer's id with another key; see [`crate::pairing_conflict`]).
    pub async fn listed_key(&self, device_id: String) -> Result<Option<Vec<u8>>, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let listing = inner.directory().await?;
            Ok(listed_host_key(&listing, &device_id).map(|key| key.to_vec()))
        })
        .await
    }

    /// The computers this phone has seen speak Direct Link through the relay
    /// (WB-1), for the app to store. Never dialed plaintext again.
    pub fn dl_pins(&self) -> Vec<String> {
        crate::account::lock(&self.inner.dl_pins)
            .iter()
            .cloned()
            .collect()
    }

    /// Pins the app stored earlier (WB-1). Pins are only ever added.
    pub fn add_dl_pins(&self, device_ids: Vec<String>) {
        crate::account::lock(&self.inner.dl_pins).extend(device_ids);
    }
}

impl crate::account::Inner {
    pub(crate) fn pin_dl(&self, device_id: &str) {
        crate::account::lock(&self.dl_pins).insert(device_id.to_string());
    }

    pub(crate) fn is_dl_pinned(&self, device_id: &str) -> bool {
        crate::account::lock(&self.dl_pins).contains(device_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(devices: serde_json::Value) -> Listing {
        serde_json::from_value(serde_json::json!({ "userId": "u", "devices": devices })).unwrap()
    }

    #[test]
    fn the_phone_s_proof_checks_out_and_binds_the_user() {
        let key = [3u8; 32];
        let seed = [4u8; 32];
        let body = publish_body("user_1", &key, &seed, "Pixel 9", "android").unwrap();
        let b = |f: &str| URL_SAFE_NO_PAD.decode(body[f].as_str().unwrap()).unwrap();
        let message = |user: &str| {
            directory_proof_message(
                user,
                body["deviceId"].as_str().unwrap(),
                "phone",
                &b("publicKey"),
                &b("signingKey"),
            )
        };
        assert!(halterio_remote::signing::verify(
            &b("signingKey"),
            message("user_1").as_bytes(),
            &b("proof")
        ));
        assert!(!halterio_remote::signing::verify(
            &b("signingKey"),
            message("user_2").as_bytes(),
            &b("proof")
        ));
        assert_eq!(b("signingKey"), signing_public_key(seed.to_vec()).unwrap());
        assert!(body["deviceId"].as_str().unwrap().starts_with("phone-"));
        assert_eq!(body["deviceId"], account_device_id(key.to_vec()).unwrap());
    }

    #[test]
    fn an_unchanged_entry_isn_t_published_again() {
        let body = publish_body("u", &[3; 32], &[4; 32], "Pixel 9", "android").unwrap();
        let mut entry = body.clone();
        entry.as_object_mut().unwrap().remove("proof");
        assert!(listed(&listing(serde_json::json!([entry.clone()])), &body));
        entry["name"] = "Old name".into();
        assert!(!listed(&listing(serde_json::json!([entry.clone()])), &body));
        entry["name"] = "Pixel 9".into();
        entry["revokedAt"] = 1.into();
        assert!(!listed(&listing(serde_json::json!([entry])), &body));
    }

    #[test]
    fn direct_link_is_tried_only_with_both_entries_and_an_address() {
        let key = URL_SAFE_NO_PAD.encode([9u8; 32]);
        let mac = |addresses: serde_json::Value| serde_json::json!({ "deviceId": "mac", "kind": "computer", "publicKey": key, "addresses": addresses });
        let me = serde_json::json!({ "deviceId": "phone-1", "kind": "phone", "publicKey": key });
        let both = listing(serde_json::json!([
            mac(serde_json::json!(["10.0.0.2:28655"])),
            me.clone()
        ]));
        assert_eq!(
            direct_route(&both, "mac", "phone-1"),
            Some(([9; 32], vec!["10.0.0.2:28655".to_string()]))
        );
        // Not published yet: the computer doesn't know this phone's key.
        assert_eq!(direct_route(&both, "mac", "phone-2"), None);
        // Remote access off: no address.
        let off = listing(serde_json::json!([mac(serde_json::json!([])), me]));
        assert_eq!(direct_route(&off, "mac", "phone-1"), None);
    }

    /// Through the relay the computer needs no address, only both entries:
    /// remote access off still gets Direct Link (P2).
    #[test]
    fn direct_link_through_the_relay_needs_both_entries_only() {
        let key = URL_SAFE_NO_PAD.encode([9u8; 32]);
        let mac = serde_json::json!({ "deviceId": "mac", "kind": "computer", "publicKey": key, "addresses": [] });
        let me = serde_json::json!({ "deviceId": "phone-1", "kind": "phone", "publicKey": key });
        let both = listing(serde_json::json!([mac, me.clone()]));
        assert_eq!(relay_route(&both, "mac", "phone-1"), Some([9; 32]));
        assert_eq!(relay_route(&both, "mac", "phone-2"), None);
        let revoked = listing(serde_json::json!([
            { "deviceId": "mac", "kind": "computer", "publicKey": key, "revokedAt": 1 },
            me
        ]));
        assert_eq!(relay_route(&revoked, "mac", "phone-1"), None);
    }

    /// WB-1: the registry row (served by the edge) can't downgrade a computer
    /// the phone saw speak `dl`, and no computer goes plaintext for want of a
    /// key or for being old (P6).
    #[test]
    fn a_computer_never_goes_plaintext() {
        let key = URL_SAFE_NO_PAD.encode([9u8; 32]);
        let me = serde_json::json!({ "deviceId": "phone-1", "kind": "phone", "publicKey": key });
        let mac = serde_json::json!({ "deviceId": "mac", "kind": "computer", "publicKey": key });
        let both = listing(serde_json::json!([mac, me.clone()]));
        // Its row says it can't: too old, whether or not it's listed.
        for listing in [Some(&both), None] {
            assert_eq!(
                relay_plan(listing, "mac", "phone-1", Some(false), false),
                RelayPlan::Refuse(TOO_OLD.into())
            );
        }
        // No row read yet: `dl` with the listed key, or nothing.
        assert_eq!(
            relay_plan(Some(&both), "mac", "phone-1", None, false),
            RelayPlan::Dl([9; 32])
        );
        assert_eq!(
            relay_plan(None, "mac", "phone-1", None, false),
            RelayPlan::Refuse(NOT_SECURE.into())
        );
        // A Cloud session's machine has no Direct Link.
        for advertised in [Some(false), None] {
            assert_eq!(
                relay_plan(Some(&both), "cloud-1", "phone-1", advertised, false),
                RelayPlan::Plain
            );
        }
        // Advertised now, or pinned from before: `dl` with the listed key.
        assert_eq!(
            relay_plan(Some(&both), "mac", "phone-1", Some(true), false),
            RelayPlan::Dl([9; 32])
        );
        assert_eq!(
            relay_plan(Some(&both), "mac", "phone-1", Some(false), true),
            RelayPlan::Dl([9; 32])
        );
        // Pinned, but no directory, or it doesn't list the key: refused.
        assert!(matches!(
            relay_plan(None, "mac", "phone-1", Some(false), true),
            RelayPlan::Refuse(_)
        ));
        assert!(matches!(
            relay_plan(None, "mac", "phone-1", Some(true), false),
            RelayPlan::Refuse(_)
        ));
        let alone = listing(serde_json::json!([me]));
        assert!(matches!(
            relay_plan(Some(&alone), "mac", "phone-1", Some(false), true),
            RelayPlan::Refuse(_)
        ));
        assert_eq!(listed_host_key(&both, "mac"), Some([9; 32]));
        assert_eq!(listed_host_key(&alone, "mac"), None);
    }

    #[test]
    fn pins_are_kept_and_refuse_plaintext() {
        let account = Account::dev("http://127.0.0.1:9".into(), "u".into(), "o".into());
        assert!(account.dl_pins().is_empty());
        account.add_dl_pins(vec!["mac".into(), "studio".into()]);
        account.inner.pin_dl("attic");
        assert_eq!(account.dl_pins(), vec!["attic", "mac", "studio"]);
        // Pinned or not, a computer gets no plaintext.
        for id in ["mac", "never-seen"] {
            let refused = RUNTIME_FOR_TESTS.block_on(account.connect(id.into()));
            assert!(matches!(refused, Err(LinkError::Failed { message }) if message == NOT_SECURE));
        }
    }

    static RUNTIME_FOR_TESTS: std::sync::LazyLock<tokio::runtime::Runtime> =
        std::sync::LazyLock::new(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        });

    /// A Cloud computer is dialed like a computer, at its public URL first,
    /// and speaks `dl` without a registry row; a browser is never dialed.
    #[test]
    fn a_cloud_computer_is_a_host_a_browser_isn_t() {
        let key = URL_SAFE_NO_PAD.encode([9u8; 32]);
        let me = serde_json::json!({ "deviceId": "phone-1", "kind": "phone", "publicKey": key });
        let list = listing(serde_json::json!([
            { "deviceId": "box", "kind": "cloud", "publicKey": key, "addresses": ["wss://b-28655.on.boat.dev"] },
            { "deviceId": "web", "kind": "browser", "publicKey": key, "addresses": ["x:1"] },
            me
        ]));
        assert_eq!(
            direct_route(&list, "box", "phone-1"),
            Some(([9; 32], vec!["wss://b-28655.on.boat.dev".to_string()]))
        );
        assert_eq!(relay_route(&list, "box", "phone-1"), Some([9; 32]));
        assert!(is_cloud(&list, "box"));
        assert!(!is_cloud(&list, "web"));
        assert_eq!(relay_route(&list, "web", "phone-1"), None);
        assert_eq!(direct_route(&list, "web", "phone-1"), None);
    }

    /// Removing is final: a phone another device removed doesn't publish
    /// itself again at sign-in; after its own sign-out it does.
    #[test]
    fn a_removed_phone_does_not_publish_itself_again() {
        let body = serde_json::json!({
            "deviceId": "phone-1", "kind": "phone", "name": "Pixel", "platform": "android",
            "publicKey": "pk", "signingKey": "sk",
        });
        let listing = |entry: serde_json::Value| -> Listing {
            serde_json::from_value(serde_json::json!({ "userId": "u", "devices": [entry] })).unwrap()
        };
        let mut entry = body.clone();
        assert!(!needs_publish(&listing(entry.clone()), &body), "listed as it is");
        entry["revokedAt"] = 5.into();
        entry["revokedBy"] = "mac".into();
        assert!(!needs_publish(&listing(entry.clone()), &body), "removed by another device");
        entry["selfRevoked"] = true.into();
        assert!(needs_publish(&listing(entry), &body), "signed itself out");
        let other = serde_json::json!({ "deviceId": "mac", "kind": "computer", "publicKey": "x" });
        assert!(needs_publish(&listing(other), &body), "not listed yet");
    }
}
