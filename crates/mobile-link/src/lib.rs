//! The iOS and Android apps' connection to computers
//! (docs/design/mobile-app.md §6.3).
//!
//! A thin UniFFI surface over two transports that carry the same engine RPC
//! as JSON strings:
//!
//! - **Direct Link** (`halterio-remote`'s client): the phone pairs and resumes
//!   with the same Noise code the desktop uses (security-reviewed and fuzzed
//!   in RC1). No account needed.
//! - **The account relay** ([`account`]): signed in to Halterio, the phone
//!   reaches every computer of the account through the edge, as the desktop
//!   and the web app do (`halterio_rpc::device_room`).
//!
//! Shared screen rules live here too, so both apps say the same as the
//! desktop: side chats ([`chat_families`]), the Hive ([`hive_rows`]),
//! snoozed sessions ([`snoozed_shelf`]), a session continued on another
//! computer ([`continuation_lines`]) and a Windows computer's WSL distros
//! ([`project_sections`]).
//!
//! Swift and Kotlin own everything above that: keys and tokens in the
//! Keychain or Keystore, state, and UI.
//!
//! Every async export runs on this crate's own Tokio runtime, so the app side
//! can await from any executor.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use halterio_remote::{Identity, Offer, PairRequest, PairingClient, PairingCode, client};

use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

pub mod account;
mod account_cloud;
mod account_devices;
mod account_directory;
mod account_github;
mod account_lock;
mod account_providers;
mod cloud;
mod cloud_sandbox;
mod cloud_sandbox_picture;
mod cloud_sandbox_several;
mod cloud_use;
mod continuation;
mod dial;
mod hive;
mod hive_answers;
mod hive_done;
mod hive_files;
mod hive_place;
mod hive_proposal;
mod hive_route;
mod hive_schedule;
mod hive_words;
mod relayed;
mod saved;
mod side_chats;
mod signed_rows;
mod snooze;
mod transcribe;
mod wake;
#[cfg(test)]
mod wake_tests;
pub use account::{
    Account, AccountListener, AccountOrg, AccountTokens, AccountUser, SignInRequest, SignedIn,
    begin_sign_in, create_workspace, finish_sign_in, sign_in_code,
};
pub use account_devices::AccountDevice;
pub use account_directory::{account_device_id, signing_public_key};
pub use account_lock::{AccountLock, PendingJoin, phone_join_code};
pub use account_providers::{
    AccountProviders, CloudComputerNeed, CloudConnection, CloudDisconnect, CloudMachinePlace, CloudMachineUse,
    CloudProvider, CloudProviderSignIn, CloudProviderSignInStep, cloud_billed_text, cloud_not_offered_text,
    cloud_sign_in_waiting_text, read_account_providers,
};
pub use cloud::{
    CloudComputerCandidate, CloudComputerStatus, CloudUnavailable, cloud_computer_status,
    cloud_refusal, cloud_unavailable_text, cloud_waking_text, pick_cloud_computer,
};
pub use cloud_sandbox::{
    SandboxCall, SandboxFile, SandboxHeader, SandboxHeld, SandboxLine, SandboxMatch,
    SandboxOutcome, SandboxOutcomeKind, SandboxOutputPage, SandboxPatch, SandboxPortInfo,
    SandboxRecord, SandboxRunInfo, SandboxRuns, SandboxSettings, SandboxState, SandboxTone,
    SandboxToolChip, SandboxToolInput, SandboxToolKind, SandboxWatchItem, match_sandbox_runs,
    sandbox_line, sandbox_record, sandbox_records, sandbox_runs_reply, sandbox_state_label,
    sandbox_strip_ansi, sandbox_tool,
};
pub use cloud_sandbox_picture::{
    AccountSandboxes, AgentActivity, AgentRow, CloudAgentSession, CloudSandboxPicture,
    ComputerAgents, EdgeSandbox, EdgeSandboxRun, SandboxRow, account_sandboxes,
    cloud_sandbox_picture, sandbox_row,
};
pub use cloud_sandbox_several::{
    SandboxDot, SandboxTab, match_session_sandbox_runs, sandbox_all, sandbox_detail_key,
    sandbox_label, sandbox_limit_text, sandbox_of_run, sandbox_pick, sandbox_session,
    sandbox_switcher,
};
pub use cloud_use::{
    CloudAgentUse, CloudUseChoice, CloudUsePage, CloudUseRow, CloudUseSetting,
    cloud_agent_maximum_text, cloud_first_maximum, cloud_maximum_bounds_text, cloud_use_page,
    cloud_use_with, parse_cloud_maximum, read_cloud_use,
};
pub use continuation::{
    ContinuationLines, ContinuationLink, ContinuationNode, ContinuationOpen, continuation_lines,
};
pub use hive::{
    HiveBugRow, HiveChat, HiveCrewRow, HiveDot, HiveFace, HiveFaceTones, HiveFileContent,
    HiveFileKind, HiveHome, HiveHomeFile, HiveMember, HiveMemberThread, HiveNeed, HiveTidy,
    hive_bugs, hive_face, hive_rows, hive_search_rows, hive_species, is_hive_kickoff,
    merge_hive_bugs, parse_hive_file, parse_hive_home,
};
pub use dial::{AccountRoute, PairedRoute, connect_computer};
pub use hive_done::{HiveDoneRow, hive_done, hive_done_shown};
pub use hive_files::{hive_card_note, hive_tidy_line};
pub use hive_place::{
    HiveAway, HiveLine, HiveReach, hive_away_line, hive_host_line, hive_reach_text,
};
pub use hive_proposal::{
    hive_known_parts, hive_proposal_hint, hive_proposal_title, hive_proposal_works_in,
};
pub use hive_route::{HiveHolder, hive_row_holder};
pub use hive_schedule::{
    HiveSchedule, HiveScheduleStatus, HiveTimer, hive_schedule, hive_schedule_status_line,
};
pub use hive_words::{
    handoff_display, handoff_preview, hive_action_error, hive_answer_message, hive_in_conversation,
    hive_paused_line,
};
pub use relayed::{
    ProjectRow, ProjectSection, RelayedDevice, project_sections, relayed_device_name,
    relayed_distros,
};
pub use saved::{SavedComputer, SavedSessions, SavedStream};
pub use side_chats::{ChatFamily, ChatNode, ChatStatus, SideChatRow, chat_families};
pub use signed_rows::seal_queue_command;
pub use snooze::{
    LocalTime, SessionSnooze, SnoozePreset, SnoozeWhen, next_snooze_wake_ms, sidebar_snoozes,
    snooze_activity_ms, snooze_hides, snooze_presets, snooze_wake_label, snoozed_shelf,
};
pub use transcribe::{TranscribeReadiness, transcribe_max_seconds, transcribe_sample_rate};
pub use wake::{app_returned, network_changed};

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("halterio-link")
        .enable_all()
        .build()
        .expect("tokio runtime")
});

/// Run `future` on the link runtime and await it from the caller's executor.
/// The task runs to its end even when the caller stops waiting.
pub(crate) async fn on_runtime<T: Send + 'static>(
    future: impl std::future::Future<Output = Result<T, LinkError>> + Send + 'static,
) -> Result<T, LinkError> {
    RUNTIME
        .spawn(future)
        .await
        .map_err(|err| LinkError::Failed {
            message: err.to_string(),
        })?
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum LinkError {
    /// The host said no, or nobody answered in time.
    #[error("{message}")]
    Pairing { message: String },
    /// Nothing answered at the address (offline, wrong network, listener off).
    #[error("{message}")]
    Unreachable { message: String },
    /// The host no longer knows this device (revoked or reset).
    #[error("this computer no longer accepts this phone")]
    Revoked,
    /// An RPC error from the host (including scope denials).
    #[error("{message}")]
    Rpc { message: String },
    #[error("the connection closed")]
    Closed,
    #[error("{message}")]
    Failed { message: String },
    /// The Halterio account's sign-in ended (revoked, or signed out
    /// elsewhere): sign in again.
    #[error("Sign in to Halterio again.")]
    SignedOut,
    /// The edge refused an account request. `code` is its own
    /// (`provider_not_connected`, `computer_limit`, `not_ready`, …); `message` is a sentence to show.
    #[error("{message}")]
    Refused { code: String, message: String },
}

impl From<halterio_remote::RemoteError> for LinkError {
    fn from(err: halterio_remote::RemoteError) -> Self {
        use halterio_remote::RemoteError as E;
        match err {
            E::UnknownDevice => LinkError::Revoked,
            E::Io(_) | E::WebSocket(_) | E::Timeout => LinkError::Unreachable {
                message: err.to_string(),
            },
            E::Pairing(halterio_remote::PairingError::LockRefused) => LinkError::Pairing {
                message: account_lock::PAIRING_REFUSED.into(),
            },
            E::Pairing(_) | E::Offer(_) | E::HostKeyMismatch => LinkError::Pairing {
                message: err.to_string(),
            },
            E::Closed => LinkError::Closed,
            other => LinkError::Failed {
                message: other.to_string(),
            },
        }
    }
}

impl From<halterio_rpc::RpcError> for LinkError {
    fn from(err: halterio_rpc::RpcError) -> Self {
        match err {
            halterio_rpc::RpcError::Closed => LinkError::Closed,
            other => LinkError::Rpc {
                message: other.to_string(),
            },
        }
    }
}

// MARK: Keys and offers

// The phone mints its 32-byte private key with `SecRandomCopyBytes` and
// keeps it in the Keychain; X25519 clamps any 32 bytes into a valid key.

fn identity(private_key: &[u8]) -> Result<Identity, LinkError> {
    let key: [u8; 32] = private_key.try_into().map_err(|_| LinkError::Failed {
        message: "a private key is 32 bytes".into(),
    })?;
    Ok(Identity::from_private(key))
}

/// `halterio_remote::fingerprint`: four groups of four hex digits.
#[uniffi::export]
pub fn fingerprint(public_key: Vec<u8>) -> Result<String, LinkError> {
    let key: [u8; 32] = public_key
        .as_slice()
        .try_into()
        .map_err(|_| LinkError::Failed {
            message: "a public key is 32 bytes".into(),
        })?;
    Ok(halterio_remote::fingerprint(&key))
}

#[uniffi::export]
pub fn public_key(private_key: Vec<u8>) -> Result<Vec<u8>, LinkError> {
    Ok(identity(&private_key)?.public_key().to_vec())
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct OfferInfo {
    pub device_id: String,
    pub name: String,
    pub host_key: Vec<u8>,
    pub fingerprint: String,
    pub addresses: Vec<String>,
    pub expires_at: u64,
}

/// Parse a `halterio://pair?…` link with the host's own parser.
#[uniffi::export]
pub fn parse_offer(uri: String) -> Result<OfferInfo, LinkError> {
    let offer = Offer::parse(&uri)?;
    Ok(OfferInfo {
        device_id: offer.device_id.clone(),
        name: offer.name.clone(),
        host_key: offer.host_key.to_vec(),
        fingerprint: halterio_remote::fingerprint(&offer.host_key),
        addresses: offer.addrs.clone(),
        expires_at: offer.expires_at,
    })
}

// MARK: Pairing

/// A computer this phone is already paired with: its id and key.
#[derive(Debug, Clone, uniffi::Record)]
pub struct KnownHostKey {
    pub host_id: String,
    pub host_key: Vec<u8>,
}

/// Whether pairing computer `host_id` with `host_key` would take over a
/// computer this phone already knows under that id with another key (MB-1,
/// the desktop's D-02 rule): one it is paired with (`paired`), or one the
/// account directory lists (`listed_key`, from [`Account::listed_key`]).
/// `Some` is the sentence to show; the app keeps the old pairing and stores
/// nothing. A computer that really got a new key (it was reset) pairs again
/// once its old pairing is removed on this phone (or, for an account
/// computer, once the account lists the new key).
#[uniffi::export]
pub fn pairing_conflict(
    host_id: String,
    host_key: Vec<u8>,
    paired: Vec<KnownHostKey>,
    listed_key: Option<Vec<u8>>,
) -> Option<String> {
    if paired
        .iter()
        .any(|known| known.host_id == host_id && known.host_key != host_key)
    {
        return Some(
            "This phone is already paired with a computer under this id, with another key. \
             If that computer was reset, remove it from this phone first."
                .into(),
        );
    }
    if listed_key.is_some_and(|listed| listed != host_key) {
        return Some(
            "Your Halterio account lists a computer under this id with another key, \
             so this phone didn’t pair with it."
                .into(),
        );
    }
    None
}

/// MB-1 at dial time (review F1-14): a paired record whose key differs from
/// the key the account directory lists for that id is a pairing that took
/// over an account computer's id. The app doesn't dial it; the account's own
/// route (with the directory's key) still reaches the real computer.
#[uniffi::export]
pub fn paired_key_shadowed(paired_key: Vec<u8>, listed_key: Option<Vec<u8>>) -> bool {
    listed_key.is_some_and(|listed| listed != paired_key)
}

/// What a signed-in phone says when it couldn't read the account directory
/// while pairing (review F1-14): without it the phone can't tell a computer
/// of the account from one pretending to be it, so it doesn't pair.
#[uniffi::export]
pub fn pairing_directory_unreadable() -> String {
    "Halterio couldn’t check your account’s computers, so this phone didn’t pair. \
     Try again in a moment."
        .into()
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PairedHostRecord {
    pub host_id: String,
    pub name: String,
    pub host_key: Vec<u8>,
    pub fingerprint: String,
    /// Address candidates, the one that worked first.
    pub addresses: Vec<String>,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PairingDevice {
    pub name: String,
    pub platform: String,
    pub app_version: String,
}

/// Pair with a scanned or pasted offer: tries its addresses in order and
/// waits (up to the host's two-minute approval window) for the person at the
/// computer to approve.
#[uniffi::export]
pub async fn pair_with_offer(
    uri: String,
    private_key: Vec<u8>,
    device: PairingDevice,
) -> Result<PairedHostRecord, LinkError> {
    on_runtime(async move {
        let offer = Offer::parse(&uri)?;
        let identity = identity(&private_key)?;
        let request = pair_request(device);
        let mut last = LinkError::Unreachable {
            message: "the offer lists no address".into(),
        };
        for addr in offer.addrs.clone() {
            match client::pair(
                &addr,
                &identity,
                PairingClient::Offer(offer.clone()),
                &request,
            )
            .await
            {
                Ok(host) => return Ok(record(host)),
                Err(err) => {
                    let err = LinkError::from(err);
                    // Only an unreachable address is worth trying the next one.
                    if !matches!(err, LinkError::Unreachable { .. }) {
                        return Err(err);
                    }
                    last = err;
                }
            }
        }
        Err(last)
    })
    .await
}

/// Pair with an offer at `address` instead of the offer's own addresses: a
/// Cloud computer's offer lists its loopback listener, and the edge says
/// where it really answers (`wss://…`). The record keeps that address first.
pub(crate) async fn pair_offer_at(
    uri: &str,
    address: &str,
    private_key: &[u8],
    device: PairingDevice,
) -> Result<PairedHostRecord, LinkError> {
    let offer = Offer::parse(uri)?;
    let identity = identity(private_key)?;
    let host = client::pair(
        address,
        &identity,
        PairingClient::Offer(offer),
        &pair_request(device),
    )
    .await?;
    Ok(record(host))
}

/// Pair with a typed 12-character code at `address` (`host:port`). The host
/// asks its person to compare fingerprints before approving.
#[uniffi::export]
pub async fn pair_with_code(
    code: String,
    address: String,
    private_key: Vec<u8>,
    device: PairingDevice,
) -> Result<PairedHostRecord, LinkError> {
    on_runtime(async move {
        let code = PairingCode::parse(&code)?;
        let identity = identity(&private_key)?;
        let host = client::pair(
            &address,
            &identity,
            PairingClient::Code(code),
            &pair_request(device),
        )
        .await?;
        Ok(record(host))
    })
    .await
}

fn pair_request(device: PairingDevice) -> PairRequest {
    PairRequest {
        name: device.name,
        platform: device.platform,
        app_version: device.app_version,
        // The host suggests a phone's defaults (observe, drive, review).
        requested_scopes: None,
    }
}

fn record(host: halterio_remote::PairedHost) -> PairedHostRecord {
    let scopes = serde_json::to_value(host.scopes)
        .ok()
        .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
        .unwrap_or_default();
    PairedHostRecord {
        host_id: host.device_id,
        name: host.name,
        fingerprint: halterio_remote::fingerprint(&host.host_key),
        host_key: host.host_key.to_vec(),
        addresses: host.addrs,
        scopes,
    }
}

// MARK: Connections

/// Receives one stream's items. Called on a link thread; Swift hops to its
/// own actor.
#[uniffi::export(with_foreign)]
pub trait StreamListener: Send + Sync {
    fn on_item(&self, json: String);
    /// The stream ended: `None` when the host closed it, else why.
    fn on_end(&self, error: Option<String>);
}

/// A live stream; dropping or cancelling it unsubscribes on the host.
#[derive(uniffi::Object)]
pub struct Subscription {
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[uniffi::export]
impl Subscription {
    pub fn cancel(&self) {
        if let Some(task) = self.task.lock().expect("subscription lock").take() {
            task.abort();
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// What carries a [`Link`]; kept so the connection lives as long as it does.
enum Transport {
    /// Noise over a WebSocket to the computer itself, end to end. Held only
    /// to keep it open: dropping it ends the connection.
    Direct(#[allow(dead_code)] client::DirectLink),
    /// The account relay: TLS to the edge, which passes frames to the
    /// computer's own connection.
    Relay(halterio_rpc::device_room::DeviceLink),
}

/// A connection to one computer: a resumed Direct Link, or the account
/// relay. Both speak the engine's RPC.
#[derive(uniffi::Object)]
pub struct Link {
    client: Arc<halterio_rpc::RpcClient>,
    /// `None` once [`Link::disconnect`] let it go.
    transport: Mutex<Option<Transport>>,
    relay: bool,
    address: String,
    /// How long its first answer took.
    round_trip: Duration,
    /// It stopped answering and was let go of after a wake ([`wake`]).
    stale: AtomicBool,
    /// Uploads under way, which an answer may have to wait behind.
    uploads: wake::Uploads,
    /// The pairing was refused on the way to this link ([`dial`]).
    pairing_refused: AtomicBool,
}

/// What [`Link::closed`] says for a link that no longer answered when the app
/// came back or the network changed: dial again at once, nothing to show.
const STALE: &str = "stale";

impl Link {
    pub(crate) fn direct(link: client::DirectLink, address: String, round_trip: Duration) -> Self {
        Link {
            client: link.shared_client(),
            transport: Mutex::new(Some(Transport::Direct(link))),
            relay: false,
            address,
            round_trip,
            stale: AtomicBool::new(false),
            uploads: Default::default(),
            pairing_refused: AtomicBool::new(false),
        }
    }

    /// Share the link, and from now on check at every wake that it still
    /// answers.
    pub(crate) fn live(self) -> Arc<Self> {
        let link = Arc::new(self);
        wake::watch_link(&link);
        link
    }

    pub(crate) fn relay(
        link: halterio_rpc::device_room::DeviceLink,
        address: String,
        round_trip: Duration,
    ) -> Self {
        Link {
            client: link.client(),
            transport: Mutex::new(Some(Transport::Relay(link))),
            relay: true,
            address,
            round_trip,
            stale: AtomicBool::new(false),
            uploads: Default::default(),
            pairing_refused: AtomicBool::new(false),
        }
    }

    /// Why the connection ended, in words for a person; `None` for a clean
    /// close, and for one the app ended itself.
    fn end_reason(&self) -> Option<String> {
        match self.transport.lock().expect("transport lock").as_ref()? {
            Transport::Direct(_) => self.client.close_reason(),
            Transport::Relay(link) => link
                .closed()
                .borrow()
                .as_deref()
                .and_then(relay_end)
                .map(str::to_string),
        }
    }
}

/// A relay link's end (`halterio_rpc::device_room`), for a person.
fn relay_end(code: &str) -> Option<&'static str> {
    use halterio_rpc::device_room::{HOST_CLOSED, HOST_OFFLINE};
    match code {
        "closed" | "client dropped" => None,
        HOST_OFFLINE | HOST_CLOSED => Some("The computer went offline."),
        _ => Some("The connection dropped."),
    }
}

#[uniffi::export]
impl Link {
    pub fn address(&self) -> String {
        self.address.clone()
    }

    /// How long the computer took for its first answer, in ms.
    pub fn round_trip_ms(&self) -> u32 {
        self.round_trip.as_millis().try_into().unwrap_or(u32::MAX)
    }

    /// Whether the computer turned the phone's pairing down while this link
    /// was made another way: don't dial the pairing again.
    pub fn pairing_refused(&self) -> bool {
        self.pairing_refused.load(Ordering::Acquire)
    }

    /// Whether this goes through the account relay (not Direct Link).
    pub fn is_relay(&self) -> bool {
        self.relay
    }

    /// End the connection now. Its streams end and [`Link::closed`]
    /// resolves, even while something still holds the link: an awaiting
    /// caller the platform can't cancel keeps it alive otherwise.
    pub fn disconnect(&self) {
        // Dropping the transport stops its pump, which closes the socket.
        drop(self.transport.lock().expect("transport lock").take());
    }

    /// One request; `params` and the reply are JSON.
    pub async fn call(&self, method: String, params: String) -> Result<String, LinkError> {
        let client = self.client.clone();
        let upload = self.uploads.begin(params.len());
        on_runtime(async move {
            let _upload = upload;
            let params: serde_json::Value =
                serde_json::from_str(&params).map_err(|err| LinkError::Failed {
                    message: format!("params: {err}"),
                })?;
            let value = client.call(&method, params).await?;
            Ok(value.to_string())
        })
        .await
    }

    /// A stream; each item reaches `listener` as JSON until cancelled.
    pub async fn subscribe(
        self: Arc<Self>,
        method: String,
        params: String,
        listener: Arc<dyn StreamListener>,
    ) -> Result<Arc<Subscription>, LinkError> {
        let client = self.client.clone();
        let params: serde_json::Value =
            serde_json::from_str(&params).map_err(|err| LinkError::Failed {
                message: format!("params: {err}"),
            })?;
        let subscription =
            on_runtime(async move { Ok(client.subscribe_scoped(&method, params).await?) }).await?;
        // The stream holds the link only weakly: a link the app let go of
        // closes, which ends its streams.
        let link = Arc::downgrade(&self);
        drop(self);
        let task = RUNTIME.spawn(async move {
            let mut subscription = subscription;
            while let Some(item) = subscription.recv().await {
                listener.on_item(item.to_string());
            }
            listener.on_end(link.upgrade().and_then(|link| link.end_reason()));
        });
        Ok(Arc::new(Subscription {
            task: Mutex::new(Some(task)),
        }))
    }

    /// Resolves when the connection ends, with the reason: `closed` for a
    /// clean end, [`STALE`] for one that stopped answering.
    pub async fn closed(self: Arc<Self>) -> String {
        let client = self.client.clone();
        // Wait without holding the link, so dropping it still closes it.
        let link = Arc::downgrade(&self);
        drop(self);
        on_runtime(async move {
            client.closed().await;
            let link = link.upgrade();
            if link.as_ref().is_some_and(|link| link.stale.load(Ordering::Acquire)) {
                return Ok(STALE.into());
            }
            Ok(link
                .and_then(|link| link.end_reason())
                .unwrap_or_else(|| "closed".into()))
        })
        .await
        .unwrap_or_else(|err| err.to_string())
    }
}

#[cfg(test)]
mod pairing_tests {
    use super::*;

    fn known(id: &str, key: u8) -> KnownHostKey {
        KnownHostKey {
            host_id: id.into(),
            host_key: vec![key; 32],
        }
    }

    /// F1-14: a paired key that differs from the directory's is never dialed;
    /// an unlisted computer (paired by QR, no account) is.
    #[test]
    fn a_pairing_the_account_lists_with_another_key_is_not_dialed() {
        assert!(paired_key_shadowed(vec![1; 32], Some(vec![2; 32])));
        assert!(!paired_key_shadowed(vec![1; 32], Some(vec![1; 32])));
        assert!(!paired_key_shadowed(vec![1; 32], None));
        assert!(pairing_directory_unreadable().contains("didn’t pair"));
    }

    /// MB-1: a host may not take over an id this phone knows with another key.
    #[test]
    fn a_pairing_never_takes_over_a_known_id_with_another_key() {
        let paired = vec![known("mac", 1), known("studio", 2)];
        // A new computer, or the same one again with its own key: fine.
        assert_eq!(
            pairing_conflict("attic".into(), vec![3; 32], paired.clone(), None),
            None
        );
        assert_eq!(
            pairing_conflict("mac".into(), vec![1; 32], paired.clone(), None),
            None
        );
        // Another key under a paired id: refused.
        assert!(pairing_conflict("mac".into(), vec![9; 32], paired.clone(), None).is_some());
        // Another key than the account lists: refused, paired or not.
        assert!(
            pairing_conflict(
                "laptop".into(),
                vec![9; 32],
                paired.clone(),
                Some(vec![4; 32])
            )
            .is_some()
        );
        assert_eq!(
            pairing_conflict("laptop".into(), vec![4; 32], paired, Some(vec![4; 32])),
            None
        );
    }
}
