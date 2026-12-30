//! Direct Link: account-free remote control between Halterio devices
//! ([docs/design/remote-control.md](../../../docs/design/remote-control.md)).
//!
//! So far: the device's long-term identity ([`identity`]), the Noise
//! handshakes ([`noise`]) and the wire codec ([`frame`]) from RC1a; the
//! pairing offer and code ([`offer`]), the pairing state machine ([`pairing`])
//! and the paired-device store ([`store`]) from RC1b; and the scope policy
//! ([`policy`]) with the service wrapper that enforces it ([`ScopedService`])
//! from RC1c; and from RC1d the [`Listener`], the [`RemoteHost`] that serves
//! its connections, the [`audit`] log, and a dialer ([`client`]); from RC3
//! the controller's host list ([`hosts`]) and mDNS [`discovery`]; and
//! Direct Link through the account relay ([`relay`]).
//!
//! A connection, end to end:
//!
//! 1. The client sends a text [`Prelude`] (`{"v":1,"mode":"pair","via":"qr"}`).
//!    Its exact bytes become the Noise prologue on both ends, so a tampered
//!    prelude fails the handshake.
//! 2. Binary messages carry the [`Handshake`]: `XXpsk3` to pair, `IK` to resume.
//! 3. Every later binary message is one Noise transport message, opened by a
//!    [`Session`]. Plaintext is a fragment of one ndjson RPC envelope.
//!
//! Every error is fatal for the connection: drop it, don't resynchronize.

pub mod account;
pub mod account_lock;
pub mod audit;
pub mod client;
pub mod discovery;
pub mod frame;
pub mod host;
pub mod hosts;
pub mod identity;
pub mod link;
pub mod listener;
pub mod noise;
pub mod offer;
pub mod pairing;
pub mod policy;
pub mod relay;
mod scoped;
pub mod signing;
pub mod slots;
pub mod store;

pub use account::{AccountEntry, AccountKind, AccountSync, LockGuard, Origin};
pub use account_lock::{
    Approval, ChainEntry, LockPin, LockRecord, RecoveryCode, Subject, approval_message, join_code,
    lock_message, revocation_message,
};
pub use audit::{Audit, AuditEntry, Outcome};
pub use client::DirectLink;
pub use discovery::{Advert, Advertiser, Browser, NearbyHost};
pub use frame::{Mode, Prelude, Reassembler, Via};
pub use host::{DeviceRow, HandshakeLimits, PairingView, Presence, RemoteHost};
pub use hosts::{KnownHost, PairedHosts};
pub use identity::{Identity, KEY_LEN, fingerprint};
pub use link::{FrameWire, LinkEnd};
pub use listener::{BindMode, Listener};
pub use noise::{Handshake, Session, pair_psk};
pub use offer::{Offer, PairingCode};
pub use pairing::{
    OfferTicket, PairRequest, PairResult, PairedHost, PairingClient, PairingError, PairingHost,
    PairingKey, PendingPairing, RejectReason,
};
pub use policy::{Denied, Relay, Relayed, Rule, Scope, Scopes};
pub use scoped::{Grant, ScopedService};
pub use signing::{SigningKey, directory_proof_message, seal_row, seal_row_v2, verify_row};
pub use store::{PairedDevice, PairedDevices};

/// Why a Direct Link operation failed. None of these is retryable on the same
/// connection.
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("noise: {0}")]
    Noise(#[from] snow::Error),
    #[error("invalid prelude: {0}")]
    Prelude(String),
    #[error("invalid frame: {0}")]
    Frame(&'static str),
    #[error("message exceeds {limit} bytes")]
    TooLarge { limit: usize },
    /// The host's static key isn't the one pinned from the pairing offer.
    #[error("host key does not match the pairing offer")]
    HostKeyMismatch,
    /// A malformed pairing offer or code.
    #[error("invalid pairing offer: {0}")]
    Offer(String),
    #[error(transparent)]
    Pairing(#[from] pairing::PairingError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("websocket: {0}")]
    WebSocket(String),
    #[error("connection closed")]
    Closed,
    #[error("timed out")]
    Timeout,
    /// A resume handshake from a key that isn't paired (or was revoked).
    #[error("unknown device")]
    UnknownDevice,
    /// The id is already another device's here: a paired host, or a device
    /// of the account, with another key (D-02).
    #[error("another device already uses this id")]
    IdInUse,
    /// The client is blocked for failed handshakes (a relayed client, whose
    /// address is known only once its request is read).
    #[error("too many failed handshakes")]
    Blocked,
    /// The client already holds all the connections one address may have
    /// (a forwarded client, whose address is known only once its request is
    /// read).
    #[error("too many connections from this address")]
    Busy,
}

pub type Result<T, E = RemoteError> = std::result::Result<T, E>;
