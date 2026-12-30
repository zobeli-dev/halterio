//! Pairing (design §4.1–4.2): offer → handshake → host approval → credential.
//!
//! [`PairingHost`] is the host's side. It holds at most one offer at a time,
//! so a typed code needs no lookup id:
//!
//! 1. [`PairingHost::begin`] makes an offer (link + code), replacing any other.
//! 2. A client connects with a `pair` prelude. [`PairingHost::psk`] gives the
//!    PSK for its `via`, while the offer is open and unexpired. A failed
//!    handshake is reported with [`PairingHost::handshake_failed`]; too many
//!    burn the offer.
//! 3. The client's first message is a [`PairRequest`].
//!    [`PairingHost::submit`] claims the offer for that client: nobody else
//!    can use it from then on, approved or not.
//! 4. The person at the host approves, with scopes, or rejects. Either way the
//!    offer is gone and the client gets a [`PairResult`].
//!
//! [`PairingClient`] is the other side: what to send and what to keep.
//!
//! The state machine does no I/O and takes the time as an argument; the
//! listener (RC1d) drives it.

use serde::{Deserialize, Serialize};
use zeroize::Zeroize as _;

use crate::frame::{Prelude, Via};
use crate::identity::{Identity, KEY_LEN};
use crate::noise::{Handshake, pair_psk};
use crate::offer::{OFFER_TTL_SECS, Offer, PairingCode, clean_label};
use crate::policy::{Scope, Scopes};
use crate::store::{NewDevice, PairedDevice, PairedDevices};
use crate::{RemoteError, Result};

/// How long the person at the host has to answer a pairing request.
pub const APPROVAL_TIMEOUT_SECS: u64 = 2 * 60;
/// Failed handshakes an offer survives before it is cancelled.
pub const MAX_FAILED_HANDSHAKES: u32 = 10;

/// Why a pairing step was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    #[error("no pairing offer is open")]
    NoOffer,
    #[error("the pairing offer expired")]
    Expired,
    #[error("the pairing offer was already used")]
    Claimed,
    #[error("no such pairing request")]
    UnknownRequest,
    #[error("invalid pairing request: {0}")]
    InvalidRequest(&'static str),
    /// A device that typed the code is approved only once the person at the
    /// host confirmed both screens show the same host key (security review
    /// R-12). The request stays open.
    #[error("confirm that the other device shows this computer's key before approving")]
    FingerprintNotConfirmed,
    /// The account lock this host pinned doesn't approve the device's key
    /// (EC-1): it's waiting to join the account, or, on a Cloud computer,
    /// isn't an approved device of the account. The request was rejected.
    #[error("account lock hasn\u{2019}t approved this device; approve it on one of your devices first")]
    LockRefused,
}

/// The client's first message after the pairing handshake.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRequest {
    pub name: String,
    pub platform: String,
    pub app_version: String,
    /// What the client would like; the host's checkboxes start from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_scopes: Option<Scopes>,
}

/// The host's answer to a [`PairRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum PairResult {
    /// Paired. `device_id` and `host_name` are the host's: a client that typed
    /// a code learns them here.
    #[serde(rename_all = "camelCase")]
    Approved {
        device_id: String,
        host_name: String,
        granted_scopes: Scopes,
    },
    /// Hosts up to 0.14.0 never say why, and clients up to 0.14.0 skip `reason`.
    Rejected {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<RejectReason>,
    },
    /// Nobody answered in time.
    Expired,
}

/// Why a host turned a request down, when the person there didn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RejectReason {
    /// Its account lock hasn't approved the client's key. Nothing more: the
    /// client may be a stranger.
    AccountLock,
    /// One a newer host added.
    #[serde(other)]
    Unknown,
}

/// What `BeginPairing` shows: the QR link, the code, and when they expire.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferTicket {
    pub uri: String,
    pub code: String,
    pub expires_at: u64,
}

impl std::fmt::Debug for OfferTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfferTicket")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// A request waiting for the person at the host (`WatchPairingRequests`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPairing {
    pub request_id: String,
    pub via: Via,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    #[serde(skip)]
    pub client_key: [u8; KEY_LEN],
    pub client_fingerprint: String,
    /// What the approval sheet's checkboxes start with.
    pub suggested_scopes: Scopes,
    /// A typed code doesn't pin the host key, so the host must show its
    /// fingerprint and the person must check it matches the client's screen
    /// before approving (design §4.2, RC0 change 3).
    pub confirm_fingerprint: bool,
    pub expires_at: u64,
}

enum OfferState {
    Open { failures: u32 },
    Claimed(PendingPairing),
}

struct ActiveOffer {
    /// Which offer this is: a handshake keyed by an older one can't claim it.
    serial: u64,
    host_device_id: String,
    host_name: String,
    qr_secret: [u8; 32],
    code: PairingCode,
    expires_at: u64,
    state: OfferState,
}

impl Drop for ActiveOffer {
    fn drop(&mut self) {
        self.qr_secret.zeroize();
    }
}

/// The PSK for one pairing handshake, and the offer it belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairingKey {
    /// Pass back to [`PairingHost::submit`].
    pub offer: u64,
    pub psk: [u8; 32],
}

impl std::fmt::Debug for PairingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingKey")
            .field("offer", &self.offer)
            .finish_non_exhaustive()
    }
}

/// The host's pairing state: at most one offer.
#[derive(Default)]
pub struct PairingHost {
    offer: Option<ActiveOffer>,
    /// The last offer's serial.
    serial: u64,
}

impl PairingHost {
    pub fn new() -> PairingHost {
        PairingHost::default()
    }

    /// Open a new offer, replacing any other (and any request waiting on it).
    pub fn begin(
        &mut self,
        identity: &Identity,
        host_device_id: &str,
        host_name: &str,
        addrs: Vec<String>,
        now: u64,
    ) -> Result<OfferTicket> {
        let qr_secret = crate::identity::random_bytes()?;
        let code = PairingCode::generate()?;
        let expires_at = now + OFFER_TTL_SECS;
        let offer = Offer {
            device_id: host_device_id.to_string(),
            name: host_name.to_string(),
            host_key: *identity.public_key(),
            secret: qr_secret,
            addrs,
            expires_at,
        };
        self.serial += 1;
        self.offer = Some(ActiveOffer {
            serial: self.serial,
            host_device_id: host_device_id.to_string(),
            host_name: host_name.to_string(),
            qr_secret,
            code,
            expires_at,
            state: OfferState::Open { failures: 0 },
        });
        Ok(OfferTicket {
            uri: offer.to_uri(),
            code: code.to_string(),
            expires_at,
        })
    }

    /// Close the offer (the dialog closed). A waiting request is dropped.
    pub fn cancel(&mut self) {
        self.offer = None;
    }

    /// Whether a client may start a pairing handshake now.
    pub fn is_open(&mut self, now: u64) -> bool {
        self.open_offer(now).is_ok()
    }

    /// The PSK for a pairing handshake by `via`.
    pub fn psk(&mut self, via: Via, now: u64) -> Result<PairingKey, PairingError> {
        let offer = self.open_offer(now)?;
        let psk = match via {
            Via::Qr => pair_psk(via, &offer.qr_secret),
            Via::Code => pair_psk(via, &offer.code.secret()),
        };
        Ok(PairingKey {
            offer: offer.serial,
            psk,
        })
    }

    /// A pairing handshake failed (wrong secret, tampered prelude, timeout).
    pub fn handshake_failed(&mut self) {
        let Some(offer) = &mut self.offer else { return };
        if let OfferState::Open { failures } = &mut offer.state {
            *failures += 1;
            if *failures >= MAX_FAILED_HANDSHAKES {
                tracing::warn!("remote: pairing offer cancelled after repeated failed handshakes");
                self.offer = None;
            }
        }
    }

    /// A client finished the handshake keyed by `key.offer` and sent its
    /// request: claim that offer for it and wait for the person at the host.
    /// If the offer was cancelled or replaced since, it's
    /// [`PairingError::NoOffer`]: a new QR code never pairs a device that
    /// proved an old secret.
    pub fn submit(
        &mut self,
        key_offer: u64,
        via: Via,
        client_key: [u8; KEY_LEN],
        request: PairRequest,
        now: u64,
    ) -> Result<PendingPairing, PairingError> {
        let name = clean_label(&request.name, crate::store::MAX_DEVICE_NAME)
            .ok_or(PairingError::InvalidRequest("name"))?;
        let platform = clean_label(&request.platform, 32)
            .ok_or(PairingError::InvalidRequest("platform"))?
            .to_ascii_lowercase();
        let app_version = clean_label(&request.app_version, 32)
            .ok_or(PairingError::InvalidRequest("appVersion"))?;
        let offer = self.open_offer(now)?;
        if offer.serial != key_offer {
            return Err(PairingError::NoOffer);
        }
        let pending = PendingPairing {
            request_id: uuid::Uuid::new_v4().to_string(),
            via,
            suggested_scopes: suggested_scopes(request.requested_scopes, &platform),
            name,
            platform,
            app_version,
            client_key,
            client_fingerprint: crate::fingerprint(&client_key),
            confirm_fingerprint: via == Via::Code,
            expires_at: now + APPROVAL_TIMEOUT_SECS,
        };
        offer.state = OfferState::Claimed(pending.clone());
        Ok(pending)
    }

    /// The request waiting for an answer, if any.
    pub fn pending(&mut self, now: u64) -> Option<&PendingPairing> {
        self.expire(now);
        match &self.offer.as_ref()?.state {
            OfferState::Claimed(pending) => Some(pending),
            OfferState::Open { .. } => None,
        }
    }

    /// Approve the waiting request with `scopes`: store the device and burn
    /// the offer. Returns the stored device and the client's answer.
    ///
    /// A request that needs a fingerprint check (it came with the typed code)
    /// is approved only with `fingerprint_confirmed`; without it the request
    /// stays open for another try.
    pub fn approve(
        &mut self,
        request_id: &str,
        scopes: Scopes,
        fingerprint_confirmed: bool,
        store: &mut PairedDevices,
        now: u64,
    ) -> Result<(PairedDevice, PairResult)> {
        let pending = self
            .pending(now)
            .filter(|p| p.request_id == request_id)
            .ok_or(PairingError::UnknownRequest)?;
        if pending.confirm_fingerprint && !fingerprint_confirmed {
            return Err(PairingError::FingerprintNotConfirmed.into());
        }
        // Store first: if the write fails, the request is still there to retry.
        let device = store.add(
            NewDevice {
                name: pending.name.clone(),
                platform: pending.platform.clone(),
                public_key: pending.client_key,
                scopes,
            },
            now,
        )?;
        let (mut offer, _) = self.take_pending(request_id, now)?;
        let result = PairResult::Approved {
            device_id: std::mem::take(&mut offer.host_device_id),
            host_name: std::mem::take(&mut offer.host_name),
            granted_scopes: scopes,
        };
        Ok((device, result))
    }

    /// Reject the waiting request and burn the offer.
    pub fn reject(&mut self, request_id: &str, now: u64) -> Result<PairResult, PairingError> {
        self.take_pending(request_id, now)?;
        Ok(PairResult::Rejected { reason: None })
    }

    /// [`Self::reject`] for a key the account lock holds back
    /// ([`PairingError::LockRefused`]): the client is told so.
    pub fn refuse_by_lock(
        &mut self,
        request_id: &str,
        now: u64,
    ) -> Result<PairResult, PairingError> {
        self.take_pending(request_id, now)?;
        Ok(PairResult::Rejected {
            reason: Some(RejectReason::AccountLock),
        })
    }

    fn take_pending(
        &mut self,
        request_id: &str,
        now: u64,
    ) -> Result<(ActiveOffer, PendingPairing), PairingError> {
        self.expire(now);
        let matches = matches!(
            &self.offer,
            Some(ActiveOffer { state: OfferState::Claimed(p), .. }) if p.request_id == request_id
        );
        if !matches {
            return Err(PairingError::UnknownRequest);
        }
        let mut offer = self.offer.take().expect("checked above");
        let OfferState::Claimed(pending) =
            std::mem::replace(&mut offer.state, OfferState::Open { failures: 0 })
        else {
            unreachable!("checked above")
        };
        Ok((offer, pending))
    }

    fn open_offer(&mut self, now: u64) -> Result<&mut ActiveOffer, PairingError> {
        self.expire(now);
        let offer = self.offer.as_mut().ok_or(PairingError::NoOffer)?;
        match offer.state {
            OfferState::Open { .. } => Ok(offer),
            OfferState::Claimed(_) => Err(PairingError::Claimed),
        }
    }

    /// Drop an open offer past its expiry, or a request nobody answered.
    fn expire(&mut self, now: u64) {
        let expired = match &self.offer {
            Some(ActiveOffer {
                state: OfferState::Open { .. },
                expires_at,
                ..
            }) => now >= *expires_at,
            Some(ActiveOffer {
                state: OfferState::Claimed(pending),
                ..
            }) => now >= pending.expires_at,
            None => false,
        };
        if expired {
            self.offer = None;
        }
    }
}

/// A phone gets `observe + drive + review`; anything else is treated as a
/// computer and also gets `workspace` (design §5.3).
pub fn default_scopes(platform: &str) -> Scopes {
    match platform {
        "ios" | "ipados" | "android" => Scopes::phone(),
        _ => Scopes::computer(),
    }
}

/// What the approval sheet starts with: what the client asked for, or the
/// platform's defaults. `terminal`, `admin` and `cloud` are always opt-in at
/// the host (design §5.3), so a client can't ask for them to be pre-checked.
fn suggested_scopes(requested: Option<Scopes>, platform: &str) -> Scopes {
    requested
        .unwrap_or_else(|| default_scopes(platform))
        .iter()
        .filter(|scope| !matches!(scope, Scope::Terminal | Scope::Admin | Scope::Cloud))
        .collect()
}

/// How the client reaches the host it is pairing with.
#[derive(Clone, Debug)]
pub enum PairingClient {
    /// A scanned QR code or pasted link: the host key is pinned.
    Offer(Offer),
    /// A typed code. The host key is learned in the handshake, so both screens
    /// show fingerprints and the person compares them.
    Code(PairingCode),
}

/// What a client keeps once a host approved it: enough to resume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedHost {
    pub device_id: String,
    pub name: String,
    #[serde(with = "crate::store::key_b64")]
    pub host_key: [u8; KEY_LEN],
    pub addrs: Vec<String>,
    pub scopes: Scopes,
}

impl PairingClient {
    pub fn via(&self) -> Via {
        match self {
            PairingClient::Offer(_) => Via::Qr,
            PairingClient::Code(_) => Via::Code,
        }
    }

    /// The prelude to send first; its bytes are also the prologue.
    pub fn prelude(&self) -> Prelude {
        Prelude::pair(self.via())
    }

    /// Start the pairing handshake as the initiator.
    pub fn handshake(&self, identity: &Identity, now: u64) -> Result<Handshake> {
        let prologue = self.prelude().encode();
        match self {
            PairingClient::Offer(offer) => {
                if offer.is_expired(now) {
                    return Err(PairingError::Expired.into());
                }
                Handshake::pair_client(
                    identity,
                    prologue.as_bytes(),
                    &pair_psk(Via::Qr, &offer.secret),
                    Some(&offer.host_key),
                )
            }
            PairingClient::Code(code) => Handshake::pair_client(
                identity,
                prologue.as_bytes(),
                &pair_psk(Via::Code, &code.secret()),
                None,
            ),
        }
    }

    /// Turn the host's answer into the credential to keep. `host_key` is the
    /// key the handshake authenticated; `addr` is the address that worked.
    pub fn finish(
        self,
        host_key: [u8; KEY_LEN],
        addr: &str,
        result: PairResult,
    ) -> Result<PairedHost> {
        let PairResult::Approved {
            device_id,
            host_name,
            granted_scopes,
        } = result
        else {
            return Err(match result {
                PairResult::Expired => PairingError::Expired.into(),
                PairResult::Rejected {
                    reason: Some(RejectReason::AccountLock),
                } => PairingError::LockRefused.into(),
                _ => RemoteError::Offer("the host rejected the pairing".into()),
            });
        };
        let mut addrs = vec![addr.to_string()];
        if let PairingClient::Offer(offer) = &self {
            if offer.host_key != host_key || offer.device_id != device_id {
                return Err(RemoteError::HostKeyMismatch);
            }
            addrs.extend(offer.addrs.iter().filter(|a| *a != addr).cloned());
        }
        Ok(PairedHost {
            device_id,
            name: clean_label(&host_name, crate::offer::MAX_NAME_LEN)
                .unwrap_or_else(|| "Computer".into()),
            host_key,
            addrs,
            scopes: granted_scopes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::Session;
    use crate::noise::tests::complete;

    const NOW: u64 = 1_800_000_000;

    struct Host {
        identity: Identity,
        pairing: PairingHost,
        store: PairedDevices,
        _dir: tempfile::TempDir,
    }

    fn host() -> Host {
        let dir = tempfile::tempdir().unwrap();
        Host {
            identity: Identity::generate().unwrap(),
            pairing: PairingHost::new(),
            store: PairedDevices::load(dir.path()).unwrap(),
            _dir: dir,
        }
    }

    // What 0.14.0 and older hosts and clients send and read is unchanged.
    #[test]
    fn a_refusal_says_why_and_older_clients_still_read_it() {
        let json = |result: &PairResult| serde_json::to_string(result).unwrap();
        let read = |text: &str| serde_json::from_str::<PairResult>(text).unwrap();
        let lock = PairResult::Rejected {
            reason: Some(RejectReason::AccountLock),
        };
        let plain = PairResult::Rejected { reason: None };
        assert_eq!(json(&plain), r#"{"status":"rejected"}"#);
        assert_eq!(
            json(&lock),
            r#"{"status":"rejected","reason":"accountLock"}"#
        );
        assert_eq!(read(&json(&lock)), lock);
        assert_eq!(read(r#"{"status":"rejected"}"#), plain);
        // A reason only a newer host knows is a plain refusal.
        let newer = read(r#"{"status":"rejected","reason":"moonPhase"}"#);

        /// `PairResult` as it was up to 0.14.0.
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "status", rename_all = "camelCase")]
        enum Old {
            Rejected,
            Expired,
        }
        assert_eq!(
            serde_json::from_str::<Old>(&json(&lock)).unwrap(),
            Old::Rejected
        );
        assert_eq!(
            serde_json::from_str::<Old>(&json(&PairResult::Expired)).unwrap(),
            Old::Expired
        );

        let finish = |result| {
            PairingClient::Code(PairingCode::generate().unwrap())
                .finish([1; KEY_LEN], "h:1", result)
                .unwrap_err()
        };
        assert!(matches!(
            finish(lock),
            RemoteError::Pairing(PairingError::LockRefused)
        ));
        assert!(matches!(finish(plain), RemoteError::Offer(_)));
        assert!(matches!(finish(newer), RemoteError::Offer(_)));
    }

    fn request() -> PairRequest {
        PairRequest {
            name: "Daniel's iPhone".into(),
            platform: "iOS".into(),
            app_version: "0.3.0".into(),
            requested_scopes: None,
        }
    }

    /// Run the client's handshake against the host's: (client, host) sessions.
    fn connect(
        host: &mut Host,
        client: &PairingClient,
        phone: &Identity,
        now: u64,
    ) -> Result<(Session, Session, u64)> {
        let via = client.via();
        let prologue = client.prelude().encode();
        let key = host.pairing.psk(via, now)?;
        let host_side = Handshake::pair_host(&host.identity, prologue.as_bytes(), &key.psk)?;
        let result = complete(client.handshake(phone, now)?, host_side);
        if result.is_err() {
            host.pairing.handshake_failed();
        }
        result.map(|(a, b)| (a, b, key.offer))
    }

    /// Send `request` over the session and submit it on the host.
    fn send_request(
        host: &mut Host,
        via: Via,
        (phone, desktop, offer): (&mut Session, &mut Session, u64),
        now: u64,
    ) -> Result<PendingPairing, PairingError> {
        let bytes = serde_json::to_vec(&request()).unwrap();
        let received = phone
            .seal(&bytes)
            .unwrap()
            .iter()
            .find_map(|m| desktop.open(m).unwrap())
            .unwrap();
        let request: PairRequest = serde_json::from_slice(&received).unwrap();
        host.pairing
            .submit(offer, via, *desktop.remote_static(), request, now)
    }

    #[test]
    fn pairing_by_qr_then_resuming() {
        let mut host = host();
        let ticket = host
            .pairing
            .begin(
                &host.identity,
                "host-1",
                "Studio Mac",
                vec!["192.168.1.20:28655".into()],
                NOW,
            )
            .unwrap();
        assert_eq!(ticket.expires_at, NOW + OFFER_TTL_SECS);

        let phone = Identity::generate().unwrap();
        let client = PairingClient::Offer(Offer::parse(&ticket.uri).unwrap());
        let (mut phone_session, mut desktop_session, offer) =
            connect(&mut host, &client, &phone, NOW + 1).unwrap();
        let pending = send_request(
            &mut host,
            Via::Qr,
            (&mut phone_session, &mut desktop_session, offer),
            NOW + 2,
        )
        .unwrap();
        assert_eq!(pending.platform, "ios");
        assert_eq!(pending.suggested_scopes, Scopes::phone());
        assert!(!pending.confirm_fingerprint);
        assert_eq!(pending.client_fingerprint, phone.fingerprint());
        assert_eq!(host.pairing.pending(NOW + 3), Some(&pending));

        let granted = Scopes::phone().with(Scope::Terminal);
        let (device, result) = host
            .pairing
            .approve(
                &pending.request_id,
                granted,
                false,
                &mut host.store,
                NOW + 4,
            )
            .unwrap();
        assert_eq!(device.public_key, *phone.public_key());
        assert_eq!(device.scopes, granted);

        let paired = client
            .finish(*phone_session.remote_static(), "192.168.1.20:28655", result)
            .unwrap();
        assert_eq!(paired.device_id, "host-1");
        assert_eq!(paired.name, "Studio Mac");
        assert_eq!(paired.host_key, *host.identity.public_key());
        assert_eq!(paired.scopes, granted);

        // The offer is spent.
        assert_eq!(
            host.pairing.psk(Via::Qr, NOW + 5),
            Err(PairingError::NoOffer)
        );

        // The phone resumes with IK; the host finds it in the store.
        let prologue = Prelude::resume().encode();
        let mut client =
            Handshake::resume_client(&phone, prologue.as_bytes(), &paired.host_key).unwrap();
        let mut server = Handshake::resume_host(&host.identity, prologue.as_bytes()).unwrap();
        server.read(&client.write(b"").unwrap()).unwrap();
        let key = server.remote_static().unwrap();
        assert_eq!(host.store.authorize(&key).unwrap().id, device.id);
        client.read(&server.write(b"").unwrap()).unwrap();
        assert!(client.is_finished() && server.is_finished());
    }

    #[test]
    fn pairing_by_code_asks_for_a_fingerprint_check() {
        let mut host = host();
        let ticket = host
            .pairing
            .begin(&host.identity, "host-1", "Studio Mac", vec![], NOW)
            .unwrap();
        let phone = Identity::generate().unwrap();
        let client = PairingClient::Code(PairingCode::parse(&ticket.code.to_lowercase()).unwrap());
        let (mut a, mut b, offer) = connect(&mut host, &client, &phone, NOW).unwrap();
        let pending = send_request(&mut host, Via::Code, (&mut a, &mut b, offer), NOW).unwrap();
        assert!(pending.confirm_fingerprint);
        // Security review R-12: not without the person confirming the keys
        // match, and trying doesn't burn the request.
        assert!(matches!(
            host.pairing.approve(
                &pending.request_id,
                Scopes::phone(),
                false,
                &mut host.store,
                NOW
            ),
            Err(RemoteError::Pairing(PairingError::FingerprintNotConfirmed))
        ));
        assert!(host.store.list().is_empty());
        assert_eq!(host.pairing.pending(NOW), Some(&pending));
        let (_, result) = host
            .pairing
            .approve(
                &pending.request_id,
                Scopes::phone(),
                true,
                &mut host.store,
                NOW,
            )
            .unwrap();
        let paired = client
            .finish(*a.remote_static(), "10.0.0.2:28655", result)
            .unwrap();
        assert_eq!(paired.host_key, *host.identity.public_key());
        assert_eq!(paired.addrs, ["10.0.0.2:28655"]);
    }

    #[test]
    fn an_offer_is_single_use() {
        let mut host = host();
        let ticket = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let client = PairingClient::Offer(Offer::parse(&ticket.uri).unwrap());
        let (phone, thief) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let (mut a, mut b, offer) = connect(&mut host, &client, &phone, NOW).unwrap();
        // A second holder of the QR can still handshake until the first
        // submits, but not after.
        let (mut c, mut d, _) = connect(&mut host, &client, &thief, NOW).unwrap();
        send_request(&mut host, Via::Qr, (&mut a, &mut b, offer), NOW).unwrap();
        assert_eq!(
            send_request(&mut host, Via::Qr, (&mut c, &mut d, offer), NOW),
            Err(PairingError::Claimed)
        );
        assert_eq!(host.pairing.psk(Via::Qr, NOW), Err(PairingError::Claimed));
    }

    #[test]
    fn rejecting_burns_the_offer_and_stores_nothing() {
        let mut host = host();
        let ticket = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let client = PairingClient::Offer(Offer::parse(&ticket.uri).unwrap());
        let phone = Identity::generate().unwrap();
        let (mut a, mut b, offer) = connect(&mut host, &client, &phone, NOW).unwrap();
        let pending = send_request(&mut host, Via::Qr, (&mut a, &mut b, offer), NOW).unwrap();
        assert_eq!(
            host.pairing.reject("someone-else", NOW),
            Err(PairingError::UnknownRequest)
        );
        assert_eq!(
            host.pairing.reject(&pending.request_id, NOW),
            Ok(PairResult::Rejected { reason: None })
        );
        assert!(host.store.list().is_empty());
        assert!(host.pairing.pending(NOW).is_none());
        assert!(!host.pairing.is_open(NOW));
        assert!(
            client
                .finish([0; 32], "x:1", PairResult::Rejected { reason: None })
                .is_err()
        );
    }

    #[test]
    fn offers_and_requests_expire() {
        let mut host = host();
        let ticket = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        assert!(host.pairing.is_open(ticket.expires_at - 1));
        assert_eq!(
            host.pairing.psk(Via::Qr, ticket.expires_at),
            Err(PairingError::NoOffer)
        );

        // A client with an expired link doesn't even try.
        let client = PairingClient::Offer(Offer::parse(&ticket.uri).unwrap());
        assert!(
            client
                .handshake(&Identity::generate().unwrap(), ticket.expires_at)
                .is_err()
        );

        // A claimed request outlives the offer's expiry, up to its own timeout.
        host.pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let late = NOW + OFFER_TTL_SECS - 1;
        let offer = host.pairing.psk(Via::Qr, late).unwrap().offer;
        let pending = host
            .pairing
            .submit(offer, Via::Qr, [1; 32], request(), late)
            .unwrap();
        assert!(
            host.pairing
                .pending(late + APPROVAL_TIMEOUT_SECS - 1)
                .is_some()
        );
        assert!(matches!(
            host.pairing.approve(
                &pending.request_id,
                Scopes::phone(),
                false,
                &mut host.store,
                late + APPROVAL_TIMEOUT_SECS
            ),
            Err(RemoteError::Pairing(PairingError::UnknownRequest))
        ));
        assert!(host.store.list().is_empty());
    }

    #[test]
    fn wrong_secrets_fail_and_enough_of_them_cancel_the_offer() {
        let mut host = host();
        host.pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let guess = PairingClient::Code(PairingCode::parse("0000-0000-0000").unwrap());
        let phone = Identity::generate().unwrap();
        for _ in 0..MAX_FAILED_HANDSHAKES - 1 {
            assert!(connect(&mut host, &guess, &phone, NOW).is_err());
            assert!(host.pairing.is_open(NOW));
        }
        assert!(connect(&mut host, &guess, &phone, NOW).is_err());
        assert!(!host.pairing.is_open(NOW));
    }

    #[test]
    fn a_new_offer_replaces_the_old_one() {
        let mut host = host();
        let first = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let second = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        assert_ne!(first.code, second.code);
        let stale = PairingClient::Offer(Offer::parse(&first.uri).unwrap());
        assert!(connect(&mut host, &stale, &Identity::generate().unwrap(), NOW).is_err());
        host.pairing.cancel();
        assert!(!host.pairing.is_open(NOW));
    }

    #[test]
    fn bad_requests_are_refused_without_claiming_the_offer() {
        let mut host = host();
        host.pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let offer = host.pairing.psk(Via::Qr, NOW).unwrap().offer;
        for bad in [
            PairRequest {
                name: " \n".into(),
                ..request()
            },
            PairRequest {
                platform: "x".repeat(33),
                ..request()
            },
            PairRequest {
                app_version: String::new(),
                ..request()
            },
        ] {
            assert!(matches!(
                host.pairing.submit(offer, Via::Qr, [1; 32], bad, NOW),
                Err(PairingError::InvalidRequest(_))
            ));
        }
        assert!(host.pairing.is_open(NOW));
    }

    /// Security review 2026-10-28, R-03: a handshake keyed by a cancelled
    /// or replaced offer must not claim the offer that replaced it.
    #[test]
    fn a_request_keyed_by_an_old_offer_cant_claim_a_new_one() {
        let mut host = host();
        let first = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let client = PairingClient::Offer(Offer::parse(&first.uri).unwrap());
        let phone = Identity::generate().unwrap();
        let (mut a, mut b, old) = connect(&mut host, &client, &phone, NOW).unwrap();
        // The person at the host closes the dialog and opens a new one while
        // that handshake is still in flight.
        host.pairing.cancel();
        host.pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        assert_eq!(
            send_request(&mut host, Via::Qr, (&mut a, &mut b, old), NOW),
            Err(PairingError::NoOffer)
        );
        // The new offer is still open for whoever scans it.
        assert!(host.pairing.is_open(NOW));
        assert!(host.pairing.pending(NOW).is_none());
    }

    /// Security review 2026-10-28, R-07: `terminal` and `admin` stay opt-in
    /// at the host, whatever the client asks for.
    #[test]
    fn a_client_cant_preselect_terminal_admin_or_cloud() {
        let mut host = host();
        host.pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let offer = host.pairing.psk(Via::Qr, NOW).unwrap().offer;
        let greedy = PairRequest {
            requested_scopes: Some(Scope::EVERY.into_iter().collect()),
            ..request()
        };
        let pending = host
            .pairing
            .submit(offer, Via::Qr, [1; 32], greedy, NOW)
            .unwrap();
        assert_eq!(pending.suggested_scopes, Scopes::computer());
        assert_eq!(
            suggested_scopes(Some(Scopes::NONE.with(Scope::Admin)), "ios"),
            Scopes::NONE
        );
        // The person's cloud provider bills for Cloud: they tick it, always.
        assert_eq!(
            suggested_scopes(Some(Scopes::phone().with(Scope::Cloud)), "ios"),
            Scopes::phone()
        );
        assert_eq!(suggested_scopes(None, "ios"), Scopes::phone());
    }

    #[test]
    fn a_tampered_answer_from_a_qr_host_is_refused() {
        let mut host = host();
        let ticket = host
            .pairing
            .begin(&host.identity, "host-1", "Mac", vec![], NOW)
            .unwrap();
        let client = PairingClient::Offer(Offer::parse(&ticket.uri).unwrap());
        let approved = PairResult::Approved {
            device_id: "someone-else".into(),
            host_name: "Mac".into(),
            granted_scopes: Scopes::phone(),
        };
        assert!(matches!(
            client.finish(*host.identity.public_key(), "a:1", approved),
            Err(RemoteError::HostKeyMismatch)
        ));
    }

    #[test]
    fn results_and_requests_have_a_stable_wire_shape() {
        let approved = PairResult::Approved {
            device_id: "host-1".into(),
            host_name: "Mac".into(),
            granted_scopes: Scopes::phone(),
        };
        assert_eq!(
            serde_json::to_value(&approved).unwrap(),
            serde_json::json!({
                "status": "approved",
                "deviceId": "host-1",
                "hostName": "Mac",
                "grantedScopes": ["observe", "drive", "review"],
            })
        );
        assert_eq!(
            serde_json::to_value(PairResult::Rejected { reason: None }).unwrap(),
            serde_json::json!({"status": "rejected"})
        );
        let request: PairRequest = serde_json::from_value(serde_json::json!({
            "name": "iPad",
            "platform": "ipados",
            "appVersion": "1.0",
            "requestedScopes": ["observe"],
        }))
        .unwrap();
        assert_eq!(
            request.requested_scopes,
            Some(Scopes::NONE.with(Scope::Observe))
        );
    }
}
