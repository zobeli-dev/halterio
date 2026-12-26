//! Device-room relay transport (ARCHITECTURE §1, feature-inventory §3.7): the byte-frame
//! codec spoken by the edge `DeviceRoom` DO, the **host relay** (this device serving its
//! full RPC surface through the relay), and the **client link** (dialing another device's
//! relay and speaking ordinary [`RpcClient`] RPC over it).
//!
//! Frame encoding (must stay byte-identical to `edge/src/device-room.ts`):
//! `uleb128(header_len) ‖ UTF-8 JSON header ‖ payload`, header `{s, k, to?, from?}`.
//! - client → DO: the DO stamps `from = connId` and forwards to the host socket;
//! - host → DO: must carry `to = connId`; the DO strips routing keys and delivers;
//! - relay control frames use kind [`RELAY_KIND`] with payload `{"error": code}` —
//!   codes `host_offline`, `host_closed`, `client_gone`, `client_closed`;
//! - nudge frames use kind [`NUDGE_KIND`] with payload `{"chatId": …}`;
//! - bot task frames use kind [`BOT_TASKS_KIND`] and carry no payload: "tasks
//!   wait for this computer", which it fetches itself over HTTPS
//!   (docs/design/halterio-bot.md §11.3);
//! - Direct Link frames use kind and stream id [`DL_KIND`]: each payload is one Direct
//!   Link WebSocket message (the prelude, a Noise handshake message, or a sealed
//!   transport message), and an empty payload closes the conn
//!   (docs/design/one-connection-model.md §5.1). The relay forwards them like any
//!   other kind; it can't read them.
//!
//! The RPC path multiplexes NOTHING new: each distinct client `connId` becomes a virtual
//! string-frame connection feeding the existing [`crate::serve_connection`] seam, so every RPC
//! handler works through the relay untouched (the port of halterio's `device-room-host.ts`).
//! A `connId` whose first frame is `dl` goes to the host's [`DlHandler`] instead (Noise
//! end to end, scopes per device); this crate only moves its bytes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::{RpcClient, RpcError, RpcService};

/// Relay-emitted control frames. MUST byte-match the DO's `RELAY_KIND` (yes, it has a
/// leading space — clients compare with equality; a mismatch makes host_offline invisible).
pub const RELAY_KIND: &str = " relay";
/// Durable command nudge frames (§7 cold-chat delivery): payload `{chatId}`.
pub const NUDGE_KIND: &str = "nudge";
/// "Bot tasks wait for this computer" (halterio-bot.md §11.3): no payload.
pub const BOT_TASKS_KIND: &str = "botTasks";
/// The RPC stream over the relay: both `s` (stream id) and `k` (kind) are `"rpc"`.
pub const RPC_KIND: &str = "rpc";
/// Direct Link over the relay: both `s` and `k` are `"dl"` (see the module docs).
pub const DL_KIND: &str = "dl";
/// What a host advertises in its device row's capabilities when it serves
/// [`DL_KIND`] conns (docs/design/one-connection-model.md §5.1).
pub use halterio_proto::capabilities::RELAY_NOISE_V1;
/// Largest `dl` payload: one Noise message (Direct Link's own limit).
pub const MAX_DL_PAYLOAD: usize = 65_535;

/// Relay error codes (payload `{"error": code}` on [`RELAY_KIND`] frames).
pub const HOST_OFFLINE: &str = "host_offline";
pub const HOST_CLOSED: &str = "host_closed";
pub const CLIENT_GONE: &str = "client_gone";
pub const CLIENT_CLOSED: &str = "client_closed";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Text `"ping"` keepalive — answered by the DO's hibernation-safe auto-response
/// pair (`edge/src/device-room.ts`) without waking it.
///
/// 10s, not 30: a laptop's uplink (corporate proxy, VPN split-tunnel extension,
/// consumer NAT) can reap an idle flow well inside a minute, and a keepalive
/// that races the reaper loses. The frame is 4 bytes and never wakes the DO, so
/// the only cost of shortening the interval is that the host stays reachable —
/// and a tight interval is what lets the silence lease below stay short.
const PING_INTERVAL: Duration = Duration::from_secs(10);
/// Silence lease: every ping elicits an auto-pong, so a healthy socket sees
/// inbound traffic at least once per `PING_INTERVAL`. No inbound frame for a
/// couple of intervals plus grace = dead socket (half-open TCP after NAT
/// timeout or sleep/wake) — drop it and reconnect instead of waiting on a TCP
/// write error. 25s tolerates one lost pong (pings at +10/+20) before ruling
/// the socket dead; the old 40s left sends wedged for most of a minute after
/// an unnoticed drop. Must stay well under the relay's own host-liveness
/// window (`HOST_LIVENESS_MS`, edge/src/device-room.ts) so a host replaces
/// its dead socket before the relay gives up on the device.
const SILENCE_LEASE: Duration = Duration::from_secs(25);
/// App-level end-to-end liveness for the CLIENT link. The transport lease
/// above proves only the client↔edge leg — the DO's auto-pong answers from
/// the edge, so a link whose edge↔host leg is dead still looks healthy and
/// retries frames into the void indefinitely (2026-08-19 incident: a peer
/// link sat dead for 6 minutes until an unrelated token refresh cycled the
/// host session). The client rides an `echo` frame on every keepalive; the
/// HOST echoes it back. Silence past this deadline on a link that HAS echoed
/// before = zombie relay path → drop and redial. Feature-detected: a link
/// that never echoed (old host) keeps the transport-lease-only behavior, and
/// inbound RPC frames count as echoes (end-to-end proof either way).
const ECHO_KIND: &str = "echo";
const ECHO_DEADLINE: Duration = Duration::from_secs(20);

// Test seam: the consts above stay the production truth; integration tests
// compress the client-link clocks so the zombie-path regression runs in
// milliseconds instead of tens of seconds. Process-wide, test-only.
static CLIENT_PING_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CLIENT_ECHO_DEADLINE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Marks the link-dial readiness probe (`ListHarnesses {readinessProbe: true}`)
/// so a host can tell it from a user's request — a Cloud device must not count
/// link (re)dials as activity that keeps it awake. Every host ignores
/// `ListHarnesses` params, so the tag is wire-compatible both ways.
pub const READINESS_PROBE_PARAM: &str = "readinessProbe";

/// Whether a served request is the relay's own liveness traffic rather than
/// something a user did: the dial readiness probe, and `EngineReady`.
/// (Echo keepalives are relay-control frames and never reach the service.)
pub fn is_liveness_probe(method: &str, params: &serde_json::Value) -> bool {
    method == crate::methods::ENGINE_READY
        || (method == crate::methods::LIST_HARNESSES
            && params.get(READINESS_PROBE_PARAM) == Some(&serde_json::Value::Bool(true)))
}

#[doc(hidden)]
pub fn set_client_liveness_for_tests(ping: Duration, echo_deadline: Duration) {
    CLIENT_PING_MS.store(ping.as_millis() as u64, Ordering::Relaxed);
    CLIENT_ECHO_DEADLINE_MS.store(echo_deadline.as_millis() as u64, Ordering::Relaxed);
}

fn client_ping_interval() -> Duration {
    match CLIENT_PING_MS.load(Ordering::Relaxed) {
        0 => PING_INTERVAL,
        ms => Duration::from_millis(ms),
    }
}

fn client_echo_deadline() -> Duration {
    match CLIENT_ECHO_DEADLINE_MS.load(Ordering::Relaxed) {
        0 => ECHO_DEADLINE,
        ms => Duration::from_millis(ms),
    }
}

// ---------------------------------------------------------------------------
// Frame codec
// ---------------------------------------------------------------------------

/// The JSON frame header. Field order matters for byte-parity with the TS encoder
/// (`JSON.stringify` of `{s, k, to?, from?}`); absent routing keys are omitted, not null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFrameHeader {
    /// Stream id, unique per (connId, logical stream).
    pub s: String,
    /// Stream kind: `"rpc"` | `"term"` | … — opaque to the relay.
    pub k: String,
    /// Routing: host → client target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Routing: client → host origin (stamped by the relay).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

impl DeviceFrameHeader {
    pub fn new(s: impl Into<String>, k: impl Into<String>) -> Self {
        Self {
            s: s.into(),
            k: k.into(),
            to: None,
            from: None,
        }
    }

    pub fn with_to(mut self, conn_id: impl Into<String>) -> Self {
        self.to = Some(conn_id.into());
        self
    }
}

/// Encode `uleb128(header_len) ‖ header JSON ‖ payload`.
pub fn encode_device_frame(
    header: &DeviceFrameHeader,
    payload: &[u8],
) -> Result<Vec<u8>, RpcError> {
    let json = serde_json::to_vec(header)
        .map_err(|e| RpcError::Transport(format!("encode frame header: {e}")))?;
    let mut out = Vec::with_capacity(json.len() + payload.len() + 5);
    let mut n = json.len();
    loop {
        let mut byte = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&json);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decode a device frame; the payload is the remainder after the JSON header.
pub fn decode_device_frame(bytes: &[u8]) -> Result<(DeviceFrameHeader, Vec<u8>), RpcError> {
    let bad = |m: &str| RpcError::Transport(format!("device frame: {m}"));
    let mut offset = 0usize;
    let mut len: usize = 0;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(offset).ok_or_else(|| bad("truncated uleb128"))?;
        offset += 1;
        if shift >= 32 {
            return Err(bad("uleb128 overflow"));
        }
        len |= ((byte & 0x7f) as usize) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    let header_end = offset
        .checked_add(len)
        .ok_or_else(|| bad("header length overflow"))?;
    let header_bytes = bytes
        .get(offset..header_end)
        .ok_or_else(|| bad("truncated header"))?;
    let header: DeviceFrameHeader =
        serde_json::from_slice(header_bytes).map_err(|e| bad(&format!("bad header JSON: {e}")))?;
    Ok((header, bytes[header_end..].to_vec()))
}

/// Extract the error code from a relay control payload (`{"error": code}`).
pub fn relay_error_code(payload: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct RelayError {
        error: String,
    }
    serde_json::from_slice::<RelayError>(payload)
        .ok()
        .map(|e| e.error)
}

/// Build the device-room WebSocket URL from the http(s) edge base URL.
pub fn device_room_ws_url(
    edge_url: &str,
    device_id: &str,
    role: &str,
    conn_id: Option<&str>,
    token: &str,
) -> String {
    let ws_base = edge_url.replacen("http", "ws", 1);
    let ws_base = ws_base.trim_end_matches('/');
    let conn = conn_id.map(|c| format!("&connId={c}")).unwrap_or_default();
    format!("{ws_base}/device/{device_id}/ws?role={role}{conn}&token={token}")
}

// ---------------------------------------------------------------------------
// Token source — the auth seam
// ---------------------------------------------------------------------------

/// A temporarily unreachable token service does not revoke an existing session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("signed out")]
    SignedOut,
    #[error("access token temporarily unavailable: {0}")]
    TemporarilyUnavailable(String),
}

impl From<TokenError> for halterio_sync::SyncError {
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::SignedOut => Self::Auth("signed out".into()),
            TokenError::TemporarilyUnavailable(reason) => Self::TemporarilyUnavailable(reason),
        }
    }
}

/// Fresh-bearer provider, consulted on every dial. Only `SignedOut` may tear
/// down authenticated sockets; temporary failures keep their supervisors alive.
#[async_trait]
pub trait TokenSource: Send + Sync + 'static {
    async fn token(&self) -> Result<String, TokenError>;

    /// Changes whenever credentials become available or are replaced. Long-lived
    /// supervisors use this to retry immediately instead of waiting for backoff.
    fn subscribe(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
}

async fn token_changed(changes: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    match changes {
        Some(changes) => {
            let _ = changes.changed().await;
        }
        None => std::future::pending::<()>().await,
    }
}

/// A fixed token (dev mode / tests).
pub struct StaticToken(pub String);

#[async_trait]
impl TokenSource for StaticToken {
    async fn token(&self) -> Result<String, TokenError> {
        Ok(self.0.clone())
    }
}

// ---------------------------------------------------------------------------
// Direct Link frames — the seams `halterio-remote` plugs Noise into
// ---------------------------------------------------------------------------

/// One relayed Direct Link conn as either end sees it: the payloads of its
/// [`DL_KIND`] frames, each one Direct Link WebSocket message. The relay
/// framing (`to`/`from`, the empty close frame) stays here; closing
/// `outbound` closes the conn, and `inbound` ends when the other end, the
/// relay, or the socket goes away.
pub struct DlFrames {
    pub outbound: mpsc::Sender<Vec<u8>>,
    pub inbound: mpsc::Receiver<Vec<u8>>,
}

impl DlFrames {
    /// Two ends joined to each other, as the relay would join them: what one
    /// sends the other receives. For tests and in-process rigs.
    pub fn pipe() -> (DlFrames, DlFrames) {
        let (a_tx, a_rx) = mpsc::channel(64);
        let (b_tx, b_rx) = mpsc::channel(64);
        (
            DlFrames {
                outbound: a_tx,
                inbound: b_rx,
            },
            DlFrames {
                outbound: b_tx,
                inbound: a_rx,
            },
        )
    }
}

/// The host's handler for a client conn whose first frame is [`DL_KIND`]:
/// called once per conn with its id and frames. It must not block; it
/// spawns the session (the engine's `RemoteHost::serve_frames`).
pub type DlHandler = Arc<dyn Fn(String, DlFrames) + Send + Sync>;

/// A Noise session a [`DlDialer`] opened over a conn's frames: the
/// [`RpcClient`] that calls through it, and how it ends.
pub struct DlSession {
    pub client: Arc<RpcClient>,
    /// Resolves with the reason once the session ended.
    pub ended: tokio::sync::oneshot::Receiver<String>,
    /// Held for as long as the link lives (the session's task, say).
    pub guard: Box<dyn Send + Sync>,
}

/// The client side of [`DL_KIND`]: which devices to reach that way, and the
/// handshake. `halterio-remote` implements it (`relay::RelayDialer`); this
/// crate can't depend on it.
#[async_trait]
pub trait DlDialer: Send + Sync + 'static {
    /// Whether to speak Direct Link to `device_id` through the relay: it
    /// advertises [`RELAY_NOISE_V1`] and its key is known.
    fn speaks_dl(&self, device_id: &str) -> bool;

    /// Whether `device_id` must be reached with Direct Link only: a failed
    /// handshake or a missing key is an error, never a reason to send
    /// plaintext the edge could read (security audit 2026-12-05, RC-6; P6).
    fn requires_dl(&self, _device_id: &str) -> bool {
        false
    }

    /// Whether `device_id` can't be reached because its Halterio is too old
    /// for Direct Link through the relay.
    fn too_old(&self, _device_id: &str) -> bool {
        false
    }

    /// Run the handshake with `device_id` over `frames`.
    async fn open(&self, device_id: &str, frames: DlFrames) -> Result<DlSession, RpcError>;
}

// ---------------------------------------------------------------------------
// Host relay
// ---------------------------------------------------------------------------

/// Called with the chat id of every nudge frame ("this chat's doc has pending commands —
/// open it and drain"); the engine warms/opens the chat doc.
pub type NudgeHandler = Arc<dyn Fn(String) -> bool + Send + Sync>;

/// Called when bot tasks may wait for this computer: each time the host
/// session connects, and on every [`BOT_TASKS_KIND`] frame. It must not
/// block (the engine spawns its fetch).
pub type BotTasksHandler = Arc<dyn Fn() + Send + Sync>;

pub struct HostRelayConfig {
    /// Edge base URL (`http(s)://…`; rewritten to `ws(s)` for the socket).
    pub edge_url: String,
    pub device_id: String,
    pub token: Arc<dyn TokenSource>,
    /// Reconnect delay after a session ends (a small jitter is added).
    pub retry: Duration,
    /// Who serves [`DL_KIND`] conns. Without one, each is closed at its
    /// first frame (the client then falls back to [`RPC_KIND`]).
    pub dl: Option<DlHandler>,
    /// Who checks for bot tasks ([`BotTasksHandler`]). Without one, the
    /// frames are dropped.
    pub bot_tasks: Option<BotTasksHandler>,
}

impl HostRelayConfig {
    pub fn new(
        edge_url: impl Into<String>,
        device_id: impl Into<String>,
        token: Arc<dyn TokenSource>,
    ) -> Self {
        Self {
            edge_url: edge_url.into(),
            device_id: device_id.into(),
            token,
            retry: Duration::from_secs(5),
            dl: None,
            bot_tasks: None,
        }
    }
}

/// The host end of the relay: one outbound WebSocket to our own DeviceRoom DO, serving
/// `service` to every client conn through virtual string-frame connections. Immortal
/// supervisor: quiet while signed out, reconnects with backoff when the socket drops
/// (including the 4409 "superseded by new host connection" close — the newest host wins,
/// so the superseded process backs off and retries, mirroring halterio's DeviceRoomHost).
pub struct HostRelay {
    task: tokio::task::JoinHandle<()>,
}

impl HostRelay {
    pub fn spawn(
        config: HostRelayConfig,
        service: Arc<dyn RpcService>,
        on_nudge: NudgeHandler,
    ) -> Self {
        let task = tokio::spawn(async move {
            let mut wake = halterio_sync::wake::subscribe();
            let mut online = halterio_sync::wake::subscribe_online();
            let mut token_changes = config.token.subscribe();
            // Fast-rejoin bookkeeping: the edge DO periodically ends healthy
            // host sessions (hibernation/deploys). Every second the host is
            // away, client dials bounce with "readiness check failed" (user
            // report) — so a session that ENDED CLEANLY after a healthy
            // stretch rejoins near-instantly, and only rapid consecutive
            // failures walk the backoff.
            let mut delay = HOST_REJOIN_MIN;
            loop {
                match config.token.token().await {
                    Ok(token) => {
                        let url = device_room_ws_url(
                            &config.edge_url,
                            &config.device_id,
                            "host",
                            None,
                            &token,
                        );
                        let url = format!("{url}&nudgeAck=1");
                        let started = tokio::time::Instant::now();
                        let outcome = {
                            let session = host_session(
                                &url,
                                &service,
                                &on_nudge,
                                config.dl.as_ref(),
                                config.bot_tasks.as_ref(),
                            );
                            tokio::pin!(session);
                            loop {
                                tokio::select! {
                                    outcome = &mut session => break outcome,
                                    _ = token_changed(&mut token_changes) => {
                                        // Token rotations keep a healthy socket alive. Sign-out is
                                        // different: dropping the session closes the authenticated
                                        // socket and every virtual RPC connection immediately.
                                        if matches!(config.token.token().await, Err(TokenError::SignedOut)) {
                                            tracing::info!(
                                                "device-room: credentials removed; closing host session"
                                            );
                                            break Ok(());
                                        }
                                    }
                                }
                            }
                        };
                        let healthy = started.elapsed() >= HOST_HEALTHY_SESSION;
                        match outcome {
                            Ok(()) => {
                                tracing::info!("device-room: host session ended; reconnecting");
                                delay = HOST_REJOIN_MIN;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "device-room: host session failed");
                                delay = if healthy {
                                    HOST_REJOIN_MIN
                                } else {
                                    (delay * 2).min(config.retry)
                                };
                            }
                        }
                    }
                    Err(TokenError::SignedOut) => {
                        delay = config.retry;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "device-room: token unavailable; retrying");
                        delay = (delay * 2).min(config.retry);
                    }
                }
                // Drain stale events (our own dial success notifies too) so
                // only wakes/successes DURING this wait cut it short.
                while online.try_recv().is_ok() {}
                tokio::select! {
                    _ = tokio::time::sleep(delay + jitter()) => {}
                    // Wake = redial NOW (the old socket died with the suspend).
                    _ = wake.recv() => { delay = HOST_REJOIN_MIN; }
                    // A sibling dial succeeded = the network is back.
                    _ = online.recv() => { delay = HOST_REJOIN_MIN; }
                    _ = token_changed(&mut token_changes) => { delay = HOST_REJOIN_MIN; }
                }
            }
        });
        Self { task }
    }
}

impl Drop for HostRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Floor for host-relay rejoins after a clean/healthy session end — the DO
/// evicting an idle host must not leave a multi-second unreachable window.
const HOST_REJOIN_MIN: Duration = Duration::from_millis(250);
/// In-call dial retries (see [`LinkCache::client`]): total attempts, and the
/// spacing multiplier between them (1.5s, then 3s — ~4.5s of cover, several
/// times the host's post-eviction rejoin window).
const DIAL_ATTEMPTS: u32 = 3;
const DIAL_RETRY_SPACING: Duration = Duration::from_millis(1500);
/// A session that lasted at least this long counts as healthy: its end is the
/// DO's lifecycle, not our failure, so the rejoin does not escalate.
const HOST_HEALTHY_SESSION: Duration = Duration::from_secs(30);

fn jitter() -> Duration {
    // Cheap decorrelation without a rand dependency.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    Duration::from_millis(u64::from(nanos) % 2_000)
}

/// One per-client virtual connection: `in_tx` feeds the ndjson dispatch loop
/// ([`crate::serve_connection`]); its replies are pumped back as `{to: connId}` frames.
///
/// Teardown is by channel closure, NOT task abort: dropping `in_tx` ends the dispatch
/// loop, which aborts its in-flight request tasks (streams included); their reply senders
/// drop and the pump task drains out. Aborting the dispatch loop directly would strand
/// the request tasks it spawned.
struct VirtualConn {
    in_tx: mpsc::Sender<String>,
}

/// A client conn on the host: plaintext RPC, or Direct Link frames. Its
/// first frame decides, and frames of the other kind are dropped.
enum HostConn {
    Rpc(VirtualConn),
    Dl(mpsc::Sender<Vec<u8>>),
}

/// The host's end of one `dl` conn: hand its frames to `handler` and wrap
/// what comes back as `{to: connId}` frames. When the handler's side lets
/// go, the client gets the empty frame that closes the conn.
fn make_dl_conn(
    handler: &DlHandler,
    conn_id: String,
    host_out: mpsc::Sender<Vec<u8>>,
) -> mpsc::Sender<Vec<u8>> {
    let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>(64);
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    handler(
        conn_id.clone(),
        DlFrames {
            outbound: out_tx,
            inbound: in_rx,
        },
    );
    tokio::spawn(async move {
        while let Some(payload) = out_rx.recv().await {
            if payload.is_empty() {
                break;
            }
            if send_dl(&host_out, &conn_id, &payload).await.is_err() {
                return; // relay socket gone
            }
        }
        let _ = send_dl(&host_out, &conn_id, &[]).await;
    });
    in_tx
}

async fn send_dl(out: &mpsc::Sender<Vec<u8>>, conn_id: &str, payload: &[u8]) -> Result<(), ()> {
    let header = DeviceFrameHeader::new(DL_KIND, DL_KIND).with_to(conn_id);
    match encode_device_frame(&header, payload) {
        Ok(frame) => out.send(frame).await.map_err(|_| ()),
        Err(err) => {
            tracing::error!(error = %err, "device-room: frame encode failed");
            Ok(())
        }
    }
}

fn make_virtual_conn(
    service: Arc<dyn RpcService>,
    conn_id: String,
    host_out: mpsc::Sender<Vec<u8>>,
) -> VirtualConn {
    let (in_tx, in_rx) = mpsc::channel::<String>(256);
    let (srv_out_tx, mut srv_out_rx) = mpsc::channel::<String>(256);
    // Halterio: calls through the relay come from another device.
    tokio::spawn(crate::serve_connection_as(
        crate::Caller::Peer,
        service,
        srv_out_tx,
        in_rx,
    ));
    tokio::spawn(async move {
        while let Some(text) = srv_out_rx.recv().await {
            let header = DeviceFrameHeader::new(RPC_KIND, RPC_KIND).with_to(conn_id.clone());
            match encode_device_frame(&header, text.as_bytes()) {
                Ok(frame) => {
                    if host_out.send(frame).await.is_err() {
                        break; // relay socket gone
                    }
                }
                Err(err) => tracing::error!(error = %err, "device-room: frame encode failed"),
            }
        }
    });
    VirtualConn { in_tx }
}

/// One relay session: connect as host, serve RPC per client conn, until the socket drops.
async fn host_session(
    url: &str,
    service: &Arc<dyn RpcService>,
    on_nudge: &NudgeHandler,
    dl: Option<&DlHandler>,
    bot_tasks: Option<&BotTasksHandler>,
) -> Result<(), RpcError> {
    let ws = halterio_sync::dial::connect_ws(url)
        .await
        .map_err(|e| RpcError::Transport(format!("device room unreachable: {e}")))?;
    tracing::info!("device-room: host connected");
    // A task may have come while this computer was away (§11.3).
    if let Some(check) = bot_tasks {
        check();
    }
    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>(256);
    let (in_tx, mut in_rx) = mpsc::channel::<Vec<u8>>(1);
    let transport = halterio_sync::socket::pump_with_timing(
        ws,
        out_rx,
        in_tx,
        WsMessage::Binary,
        binary_frame,
        PING_INTERVAL,
        SILENCE_LEASE,
    );
    let mut conns: HashMap<String, HostConn> = HashMap::new();
    let dispatch = async {
        while let Some(bytes) = in_rx.recv().await {
            handle_host_frame(
                &bytes, &mut conns, service, &out_tx, on_nudge, dl, bot_tasks,
            )
            .await;
        }
    };
    // Poll the transport even when a virtual RPC connection is backpressured.
    // Ending either side drops the socket and all per-client dispatch inputs.
    tokio::select! {
        _ = transport => {},
        _ = dispatch => {},
    }
    Ok(())
}

fn binary_frame(frame: WsMessage) -> Option<Vec<u8>> {
    match frame {
        WsMessage::Binary(bytes) => Some(bytes),
        _ => None,
    }
}

async fn handle_host_frame(
    bytes: &[u8],
    conns: &mut HashMap<String, HostConn>,
    service: &Arc<dyn RpcService>,
    out_tx: &mpsc::Sender<Vec<u8>>,
    on_nudge: &NudgeHandler,
    dl: Option<&DlHandler>,
    bot_tasks: Option<&BotTasksHandler>,
) {
    let (header, payload) = match decode_device_frame(bytes) {
        Ok(frame) => frame,
        Err(err) => {
            tracing::warn!(error = %err, "device-room: malformed frame — skipping");
            return;
        }
    };
    if header.k == RELAY_KIND {
        // Relay control: a client went away (`client_closed` carries `from`; a bounced
        // `client_gone` carries `to`) — tear down that conn's RPC server.
        let code = relay_error_code(&payload).unwrap_or_default();
        if let Some(conn_id) = header.from.as_deref().or(header.to.as_deref()) {
            tracing::debug!(conn = %conn_id, %code, "device-room: client conn torn down");
            conns.remove(conn_id);
        }
        return;
    }
    if header.k == ECHO_KIND {
        // App-level liveness: echo straight back to the sender — the
        // client's proof the edge↔host leg is alive (auto-pongs only prove
        // its client↔edge leg).
        if let Some(from) = header.from {
            let reply = DeviceFrameHeader::new(ECHO_KIND, ECHO_KIND).with_to(from);
            match encode_device_frame(&reply, &payload) {
                Ok(frame) => {
                    let _ = out_tx.send(frame).await;
                }
                Err(err) => tracing::error!(error = %err, "device-room: echo encode failed"),
            }
        }
        return;
    }
    if header.k == NUDGE_KIND && header.from.is_none() {
        #[derive(Deserialize, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Nudge {
            chat_id: String,
            #[serde(default)]
            token: Option<String>,
        }
        match serde_json::from_slice::<Nudge>(&payload) {
            Ok(nudge) => {
                // Acknowledge local durable admission, never mere receipt or
                // successful socket send. Old edges omit token and need no ACK.
                if on_nudge(nudge.chat_id.clone()) && nudge.token.is_some() {
                    if let Ok(frame) = encode_device_frame(
                        &DeviceFrameHeader::new(&nudge.chat_id, "nudgeAck"),
                        &payload,
                    ) {
                        let _ = out_tx.send(frame).await;
                    }
                }
            }
            Err(_) => tracing::warn!("device-room: malformed nudge — ignoring"),
        }
        return;
    }
    // From the edge only (a client's frame carries `from`).
    if header.k == BOT_TASKS_KIND && header.from.is_none() {
        if let Some(check) = bot_tasks {
            check();
        }
        return;
    }
    if header.k == DL_KIND {
        if let Some(from) = header.from {
            handle_dl_frame(from, payload, conns, out_tx, dl).await;
        }
        return;
    }
    if header.k != RPC_KIND {
        return; // future stream kinds (term, tunnel)
    }
    let Some(from) = header.from else {
        return;
    };
    let conn = conns
        .entry(from.clone())
        .or_insert_with(|| HostConn::Rpc(make_virtual_conn(service.clone(), from, out_tx.clone())));
    let HostConn::Rpc(conn) = conn else {
        return; // a Direct Link conn doesn't also speak plaintext
    };
    let text = String::from_utf8_lossy(&payload).into_owned();
    if conn.in_tx.send(text).await.is_err() {
        tracing::warn!("device-room: virtual conn dispatch loop gone");
    }
}

/// One `dl` frame from client conn `from`. Its first opens the conn (or,
/// with no handler, is answered with the closing empty frame); an empty one
/// closes it.
async fn handle_dl_frame(
    from: String,
    payload: Vec<u8>,
    conns: &mut HashMap<String, HostConn>,
    out_tx: &mpsc::Sender<Vec<u8>>,
    dl: Option<&DlHandler>,
) {
    if payload.is_empty() {
        if matches!(conns.get(&from), Some(HostConn::Dl(_))) {
            conns.remove(&from);
        }
        return;
    }
    let sender = match conns.get(&from) {
        Some(HostConn::Dl(sender)) => sender.clone(),
        Some(HostConn::Rpc(_)) => return,
        None => {
            let Some(handler) = dl.filter(|_| payload.len() <= MAX_DL_PAYLOAD) else {
                let _ = send_dl(out_tx, &from, &[]).await;
                return;
            };
            let sender = make_dl_conn(handler, from.clone(), out_tx.clone());
            conns.insert(from.clone(), HostConn::Dl(sender.clone()));
            sender
        }
    };
    if payload.len() > MAX_DL_PAYLOAD || sender.send(payload).await.is_err() {
        // Too large for a Noise message, or its session is over.
        conns.remove(&from);
        let _ = send_dl(out_tx, &from, &[]).await;
    }
}

// ---------------------------------------------------------------------------
// Client link
// ---------------------------------------------------------------------------

/// The client end: one WebSocket to a peer device's relay carrying a single RPC stream,
/// exposed as an ordinary [`RpcClient`]. `host_offline` / `host_closed` relay frames (and
/// socket drops) mark the link down — in-flight calls fail with [`RpcError::Closed`] and
/// [`LinkCache`] evicts the entry so the next call re-dials.
pub struct DeviceLink {
    client: Arc<RpcClient>,
    closed_rx: watch::Receiver<Option<String>>,
    pump: tokio::task::JoinHandle<()>,
    /// Direct Link over the relay: the Noise session, and the task that
    /// reports its end.
    secure: Option<(Box<dyn Send + Sync>, tokio::task::JoinHandle<()>)>,
}

/// The reason a `dl` link gives when the host closed the conn (the empty
/// frame): it refused the handshake, or ended the session.
pub const DL_CLOSED: &str = "dl_closed";

impl DeviceLink {
    pub async fn connect(url: &str) -> Result<Self, RpcError> {
        let ws = halterio_sync::dial::connect_ws(url)
            .await
            .map_err(|e| RpcError::Transport(format!("device room unreachable: {e}")))?;
        Ok(Self::from_socket(ws))
    }

    /// Dial `device_id`'s relay at `url` and speak Direct Link through it
    /// ([`DL_KIND`]): `dialer` runs the Noise handshake, and every call is
    /// sealed end to end. A host that is offline fails with its relay code
    /// ([`HOST_OFFLINE`]); one that closes the conn, with [`DL_CLOSED`].
    pub async fn connect_dl(
        url: &str,
        device_id: &str,
        dialer: &dyn DlDialer,
    ) -> Result<Self, RpcError> {
        let ws = halterio_sync::dial::connect_ws(url)
            .await
            .map_err(|e| RpcError::Transport(format!("device room unreachable: {e}")))?;
        Self::from_socket_dl(ws, device_id, dialer).await
    }

    async fn from_socket_dl<S>(
        ws: halterio_sync::socket::Connection<S>,
        device_id: &str,
        dialer: &dyn DlDialer,
    ) -> Result<Self, RpcError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (wire_tx, wire_rx) = mpsc::channel::<Vec<u8>>(1);
        let (wire_in, mut wire_out) = mpsc::channel::<Vec<u8>>(1);
        let (dl_out_tx, mut dl_out_rx) = mpsc::channel::<Vec<u8>>(64);
        let (dl_in_tx, dl_in_rx) = mpsc::channel::<Vec<u8>>(64);
        let (closed_tx, closed_rx) = watch::channel::<Option<String>>(None);
        let closed_tx = Arc::new(closed_tx);
        let pump_closed = closed_tx.clone();
        let pump = tokio::spawn(async move {
            let transport = halterio_sync::socket::pump_with_timing(
                ws,
                wire_rx,
                wire_in,
                WsMessage::Binary,
                binary_frame,
                client_ping_interval(),
                SILENCE_LEASE,
            );
            // Liveness end to end is the Noise session's own keepalive.
            let protocol = async {
                loop {
                    tokio::select! {
                        payload = dl_out_rx.recv() => match payload {
                            Some(payload) => {
                                let header = DeviceFrameHeader::new(DL_KIND, DL_KIND);
                                let Ok(frame) = encode_device_frame(&header, &payload) else {
                                    continue;
                                };
                                if wire_tx.send(frame).await.is_err() {
                                    break "connection lost".to_string();
                                }
                            }
                            None => {
                                // Tell the host before the socket goes.
                                if let Ok(frame) = encode_device_frame(
                                    &DeviceFrameHeader::new(DL_KIND, DL_KIND),
                                    &[],
                                ) {
                                    let _ = wire_tx.send(frame).await;
                                }
                                break "closed".to_string();
                            }
                        },
                        message = wire_out.recv() => match message {
                            Some(bytes) => match decode_device_frame(&bytes) {
                                Ok((header, payload)) if header.k == RELAY_KIND => {
                                    let code = relay_error_code(&payload)
                                        .unwrap_or_else(|| "relay error".into());
                                    tracing::info!(%code, "device-room: link down");
                                    break code;
                                }
                                Ok((header, payload)) if header.k == DL_KIND => {
                                    if payload.is_empty() {
                                        break DL_CLOSED.to_string();
                                    }
                                    if dl_in_tx.send(payload).await.is_err() {
                                        break "closed".to_string();
                                    }
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    tracing::warn!(error = %err, "device-room: malformed frame");
                                }
                            },
                            None => break "connection lost".to_string(),
                        },
                    }
                }
            };
            let reason = tokio::select! {
                _ = transport => "connection lost".to_string(),
                reason = protocol => reason,
            };
            pump_closed.send_if_modified(|closed| {
                closed.get_or_insert(reason);
                true
            });
        });
        let frames = DlFrames {
            outbound: dl_out_tx,
            inbound: dl_in_rx,
        };
        let session = match dialer.open(device_id, frames).await {
            Ok(session) => session,
            Err(err) => {
                // Say why the relay ended it, when it did (offline, closed):
                // the pump records it just after the handshake saw the end.
                let mut watch = closed_rx.clone();
                let _ = tokio::time::timeout(
                    Duration::from_millis(200),
                    watch.wait_for(Option::is_some),
                )
                .await;
                let reason = closed_rx.borrow().clone();
                pump.abort();
                return Err(match reason {
                    Some(code) if code != "closed" => RpcError::Transport(code),
                    _ => err,
                });
            }
        };
        let DlSession {
            client,
            ended,
            guard,
        } = session;
        let watcher = tokio::spawn(async move {
            let reason = ended.await.unwrap_or_else(|_| "closed".to_string());
            closed_tx.send_if_modified(|closed| {
                closed.get_or_insert(reason);
                true
            });
        });
        Ok(Self {
            client,
            closed_rx,
            pump,
            secure: Some((guard, watcher)),
        })
    }

    /// Whether calls on this link are sealed end to end ([`DL_KIND`]).
    pub fn is_end_to_end(&self) -> bool {
        self.secure.is_some()
    }

    fn from_socket<S>(ws: halterio_sync::socket::Connection<S>) -> Self
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (wire_tx, wire_rx) = mpsc::channel::<Vec<u8>>(1);
        let (wire_in, mut wire_out) = mpsc::channel::<Vec<u8>>(1);
        let (out_tx, mut out_rx) = mpsc::channel::<String>(256);
        let (in_tx, in_rx) = mpsc::channel::<String>(256);
        let (closed_tx, closed_rx) = watch::channel::<Option<String>>(None);

        let pump = tokio::spawn(async move {
            let transport = halterio_sync::socket::pump_with_timing(
                ws,
                wire_rx,
                wire_in,
                WsMessage::Binary,
                binary_frame,
                client_ping_interval(),
                SILENCE_LEASE,
            );
            let protocol = async {
                let mut ping = tokio::time::interval(client_ping_interval());
                ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                ping.tick().await; // consume the immediate first tick
                // End-to-end liveness (see ECHO_DEADLINE): armed only once the
                // host has echoed at least once, so old hosts keep working.
                let mut last_echo = tokio::time::Instant::now();
                let mut echo_seen = false;
                let echo_frame =
                    encode_device_frame(&DeviceFrameHeader::new(ECHO_KIND, ECHO_KIND), &[])
                        .unwrap_or_default();
                // First echo right away: fast feature detection + instant proof
                // the host leg is alive (the dial's readiness probe proves it
                // too; this seeds the ongoing cadence).
                if !echo_frame.is_empty() {
                    let _ = wire_tx.send(echo_frame.clone()).await;
                }
                loop {
                    tokio::select! {
                        frame = out_rx.recv() => match frame {
                            Some(text) => {
                                let header = DeviceFrameHeader::new(RPC_KIND, RPC_KIND);
                                let encoded = match encode_device_frame(&header, text.as_bytes()) {
                                    Ok(bytes) => bytes,
                                    Err(err) => {
                                        tracing::error!(error = %err, "device-room: frame encode failed");
                                        continue;
                                    }
                                };
                                if wire_tx.send(encoded).await.is_err() {
                                    break "connection lost".to_string();
                                }
                            }
                            None => {
                                break "closed".to_string();
                            }
                        },
                        message = wire_out.recv() => match message {
                            Some(bytes) => {
                                match decode_device_frame(&bytes) {
                                    Ok((header, payload)) if header.k == RELAY_KIND => {
                                        // host_offline / host_closed: surface as link-down.
                                        let code = relay_error_code(&payload)
                                            .unwrap_or_else(|| "relay error".into());
                                        tracing::info!(%code, "device-room: link down");
                                        break code;
                                    }
                                    Ok((header, payload)) if header.k == RPC_KIND => {
                                        // An RPC frame from the host proves the
                                        // whole path just as well as an echo.
                                        last_echo = tokio::time::Instant::now();
                                        let text = String::from_utf8_lossy(&payload).into_owned();
                                        if in_tx.send(text).await.is_err() {
                                            break "client dropped".to_string();
                                        }
                                    }
                                    Ok((header, _)) if header.k == ECHO_KIND => {
                                        last_echo = tokio::time::Instant::now();
                                        echo_seen = true;
                                    }
                                    Ok(_) => {}
                                    Err(err) => {
                                        tracing::warn!(error = %err, "device-room: malformed frame");
                                    }
                                }
                            }
                            None => {
                                break "connection lost".to_string();
                            }
                        },
                        _ = ping.tick() => {
                            if !echo_frame.is_empty()
                                && wire_tx.send(echo_frame.clone()).await.is_err()
                            {
                                break "connection lost".to_string();
                            }
                        }
                        _ = tokio::time::sleep_until(last_echo + client_echo_deadline()), if echo_seen => {
                            tracing::warn!("device-room: host echo silent past deadline; link suspect");
                            break "host echo silent".to_string();
                        }
                    }
                }
            };
            let reason = tokio::select! {
                _ = transport => "connection lost".to_string(),
                reason = protocol => reason,
            };
            // Dropping in_tx ends the RpcClient reader → pending calls fail Closed.
            let _ = closed_tx.send(Some(reason));
        });

        Self {
            client: Arc::new(RpcClient::new(out_tx, in_rx)),
            closed_rx,
            pump,
            secure: None,
        }
    }

    pub fn client(&self) -> Arc<RpcClient> {
        self.client.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.closed_rx.borrow().is_some()
    }

    /// Watch that resolves to `Some(reason)` when the link drops.
    pub fn closed(&self) -> watch::Receiver<Option<String>> {
        self.closed_rx.clone()
    }
}

impl Drop for DeviceLink {
    fn drop(&mut self) {
        self.pump.abort();
        if let Some((_, watcher)) = &self.secure {
            watcher.abort();
        }
    }
}

// ---------------------------------------------------------------------------
// Link cache
// ---------------------------------------------------------------------------

/// A dial-gate verdict on a peer device from the workspace layer (registry
/// presence). Only a definitive `Dark` parks dials; every ambiguous state
/// stays `Unknown` so a dead registry room (rows down, relay fine — the
/// 2026-08-18 03:45 incident shape) never blocks the relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerLiveness {
    Live,
    Dark,
    Unknown,
}

pub type PeerLivenessProbe = Arc<dyn Fn(&str) -> PeerLiveness + Send + Sync>;

pub struct LinkCacheConfig {
    pub edge_url: String,
    pub token: Arc<dyn TokenSource>,
    /// Exponential dial cooldown after failures (base, cap) — a dead peer must not be
    /// redialed at full cadence; callers fail fast in between (halterio peers.ts behavior).
    pub cooldown_base: Duration,
    pub cooldown_max: Duration,
    /// Readiness probe budget: the relay accepts client joins even when the host is
    /// offline, so a `ListHarnesses` round-trip proves the path before caching.
    pub probe_timeout: Duration,
    /// Optional dial gate: a `Dark` verdict fails the call fast with NO dial.
    /// Without it, retrying callers hot-dialed devices that had been offline
    /// for days in 3-dial bursts every ~60s for the life of the app. Un-park
    /// is presence-driven: the workspace's peer-alive hook fires the moment
    /// heartbeats return, and the next call passes the gate.
    pub liveness: Option<PeerLivenessProbe>,
    /// Direct Link through the relay ([`DL_KIND`]): devices it
    /// [speaks to](DlDialer::speaks_dl) are dialed that way. Plaintext
    /// [`RPC_KIND`] frames are left for the ones that don't
    /// [require it](DlDialer::requires_dl) (P6 of
    /// docs/design/one-connection-model.md), and for a cache without a dialer.
    pub dl: Option<Arc<dyn DlDialer>>,
}

impl LinkCacheConfig {
    pub fn new(edge_url: impl Into<String>, token: Arc<dyn TokenSource>) -> Self {
        // Interactive remote control (remote folders, terminals, accounts) rides
        // this cache: one blip must cost seconds, not minutes. The old halterio
        // 15s→5min curve punished a single failed dial with a 5-minute refusal;
        // here the first failure backs off 5s and even a dead peer is re-probed
        // within a minute. A generous probe budget keeps a slow-waking laptop
        // (radio up, engine still thawing) from counting as a failure.
        Self {
            edge_url: edge_url.into(),
            token,
            cooldown_base: Duration::from_secs(5),
            cooldown_max: Duration::from_secs(60),
            probe_timeout: Duration::from_secs(10),
            liveness: None,
            dl: None,
        }
    }
}

/// Consecutive failures older than this decay to zero — a blip an hour ago must
/// not escalate today's first retry up the backoff curve.
const FAILURE_DECAY: Duration = Duration::from_secs(600);

#[derive(Default)]
struct DialState {
    failures: u32,
    last_failure: Option<Instant>,
    cooldown_until: Option<Instant>,
}

/// Lazily-dialed, cached peer links keyed by device id — the Rust twin of halterio's
/// `Peers`. Cache hits never wait behind an in-flight dial; dials to the same device are
/// serialized per device (a global lock would head-of-line-block healthy peers); links
/// self-evict when the transport drops; a failed RPC should call [`LinkCache::invalidate`]
/// so the next call re-dials.
pub struct LinkCache {
    config: LinkCacheConfig,
    revoked: AtomicBool,
    links: Mutex<HashMap<String, Arc<DeviceLink>>>,
    dial_state: Mutex<HashMap<String, DialState>>,
    dial_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl LinkCache {
    pub fn new(config: LinkCacheConfig) -> Arc<Self> {
        let cache = Arc::new(Self {
            config,
            revoked: AtomicBool::new(false),
            links: Mutex::new(HashMap::new()),
            dial_state: Mutex::new(HashMap::new()),
            dial_locks: Mutex::new(HashMap::new()),
        });
        // Wake = every cached link is half-open and every cooldown is moot
        // (the failures belonged to the pre-suspend network). Drop them so the
        // next call redials immediately with fresh credentials. An online
        // event (network path back / sibling dial success) likewise voids the
        // cooldowns — those failures belonged to the dead network — but keeps
        // live links, which a mere network *recovery* has not invalidated.
        // Skipped outside a runtime (sync unit tests).
        if tokio::runtime::Handle::try_current().is_ok() {
            let weak = Arc::downgrade(&cache);
            tokio::spawn(async move {
                let mut wake = halterio_sync::wake::subscribe();
                let mut online = halterio_sync::wake::subscribe_online();
                let mut token_changes = weak
                    .upgrade()
                    .and_then(|cache| cache.config.token.subscribe());
                loop {
                    tokio::select! {
                        result = wake.recv() => {
                            if result.is_err() { return; }
                            let Some(cache) = weak.upgrade() else { return };
                            lock(&cache.links).clear();
                            lock(&cache.dial_state).clear();
                            tracing::info!("peer: links + cooldowns cleared after wake");
                        }
                        result = online.recv() => {
                            if result.is_err() { return; }
                            let Some(cache) = weak.upgrade() else { return };
                            lock(&cache.dial_state).clear();
                        }
                        _ = token_changed(&mut token_changes) => {
                            let Some(cache) = weak.upgrade() else { return };
                            let signed_out = match cache.config.token.token().await {
                                Ok(_) => false,
                                Err(TokenError::SignedOut) => true,
                                Err(TokenError::TemporarilyUnavailable(_)) => continue,
                            };
                            if signed_out {
                                // Cached clients were authenticated when their sockets
                                // opened. Revocation must close them even though the
                                // server has not independently reaped those sockets yet.
                                cache.revoked.store(true, Ordering::Release);
                                lock(&cache.links).clear();
                            } else {
                                cache.revoked.store(false, Ordering::Release);
                            }
                            lock(&cache.dial_state).clear();
                            if signed_out {
                                tracing::info!("peer: credentials removed; links closed");
                            } else {
                                tracing::info!("peer: dial cooldowns cleared after token refresh");
                            }
                        }
                    }
                }
            });
        }
        cache
    }

    /// A live `RpcClient` to `device_id`'s engine (dialed + cached on first use).
    /// Transient dial failures retry in place a couple of times before
    /// surfacing: the host relay's DO periodically ends its session and
    /// rejoins within ~a second, and a user-facing call landing in that
    /// window should ride over it, not error (user report: refs/folders
    /// "unstable" vs the old app).
    pub async fn client(self: &Arc<Self>, device_id: &str) -> Result<Arc<RpcClient>, RpcError> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(RpcError::Transport("not signed in".into()));
        }
        // Fast path outside any lock.
        if let Some(link) = self.cached(device_id) {
            return Ok(link.client());
        }
        // No key for a device that takes nothing else: no dial can help, so
        // no retries and no cooldown either.
        if let Some(err) = self.unsealable(device_id) {
            return Err(err);
        }
        // Registry-dark gate: a device with no recent presence is not worth a
        // dial (let alone the 3-attempt sequence) — fail fast with zero
        // network traffic. A live cached link above always wins over the
        // verdict; ambiguity (registry down, unknown device) never parks.
        if let Some(probe) = &self.config.liveness
            && probe(device_id) == PeerLiveness::Dark
        {
            return Err(RpcError::Transport(format!(
                "peer {device_id}: device is offline (no recent presence)"
            )));
        }
        let dial_lock = {
            let mut locks = lock(&self.dial_locks);
            // The map only ever grew (one entry per peer ever dialed); prune
            // idle locks once it's clearly beyond any real org's device count.
            if locks.len() > 64 {
                locks.retain(|_, l| Arc::strong_count(l) > 1);
            }
            locks.entry(device_id.to_string()).or_default().clone()
        };
        let _guard = dial_lock.lock().await;
        // Re-check under the per-device lock: a concurrent dial may have won.
        if let Some(link) = self.cached(device_id) {
            return Ok(link.client());
        }
        if let Some(message) = self.cooling(device_id) {
            return Err(RpcError::Transport(message));
        }
        let mut last_err = None;
        for attempt in 0..DIAL_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(DIAL_RETRY_SPACING * attempt).await;
            }
            match self.dial(device_id).await {
                Ok(link) => {
                    lock(&self.dial_state).remove(device_id);
                    let mut links = lock(&self.links);
                    if self.revoked.load(Ordering::Acquire) {
                        return Err(RpcError::Transport("not signed in".into()));
                    }
                    links.insert(device_id.to_string(), link.clone());
                    drop(links);
                    self.spawn_evictor(device_id.to_string(), &link);
                    tracing::info!(device = %device_id, "peer: connected via device room");
                    return Ok(link.client());
                }
                Err(err) => {
                    tracing::debug!(device = %device_id, attempt, error = %err, "peer: dial attempt failed");
                    last_err = Some(err);
                }
            }
        }
        // Only the exhausted sequence counts as ONE failure on the cooldown
        // curve — the in-call retries must not escalate it by themselves.
        self.note_failure(device_id);
        Err(last_err.unwrap_or(RpcError::Closed))
    }

    /// Drop a cached link after a failed RPC so the next call re-dials.
    pub fn invalidate(&self, device_id: &str) {
        lock(&self.links).remove(device_id);
    }

    /// Close every authenticated peer socket. Future dials still consult the
    /// live token provider and therefore remain disabled while signed out.
    pub fn disconnect_all(&self) {
        self.revoked.store(true, Ordering::Release);
        lock(&self.links).clear();
        lock(&self.dial_state).clear();
    }

    /// Data-driven cooldown reset: called when out-of-band evidence says the
    /// peer is alive again (fresh workspace presence heartbeat). The next call
    /// dials immediately instead of waiting out the backoff window.
    pub fn reset_cooldown(&self, device_id: &str) {
        if lock(&self.dial_state).remove(device_id).is_some() {
            tracing::info!(device = %device_id, "peer: cooldown cleared (peer is alive)");
        }
    }

    /// Clear every peer's cooldown: the account directory changed who may
    /// connect (a device was approved), so a refusal from a minute ago says
    /// nothing about now.
    pub fn reset_all_cooldowns(&self) {
        let mut state = lock(&self.dial_state);
        if !state.is_empty() {
            tracing::info!(peers = state.len(), "peer: cooldowns cleared (account devices changed)");
            state.clear();
        }
    }

    fn cached(&self, device_id: &str) -> Option<Arc<DeviceLink>> {
        let mut links = lock(&self.links);
        // A plaintext link goes as soon as the device takes only Direct Link
        // ("Allow older Halterio apps" was turned off).
        let usable = |link: &DeviceLink| {
            link.is_end_to_end()
                || !self
                    .config
                    .dl
                    .as_ref()
                    .is_some_and(|d| d.requires_dl(device_id))
        };
        match links.get(device_id) {
            Some(link) if !link.is_closed() && usable(link) => Some(link.clone()),
            Some(_) => {
                links.remove(device_id);
                None
            }
            None => None,
        }
    }

    fn cooling(&self, device_id: &str) -> Option<String> {
        let state = lock(&self.dial_state);
        let entry = state.get(device_id)?;
        let until = entry.cooldown_until?;
        let now = Instant::now();
        if now >= until {
            return None;
        }
        Some(format!(
            "peer {device_id}: unreachable (backing off after {} failed dials; retrying in ~{}s)",
            entry.failures,
            (until - now).as_secs().max(1)
        ))
    }

    fn note_failure(&self, device_id: &str) {
        let mut state = lock(&self.dial_state);
        let entry = state.entry(device_id.to_string()).or_default();
        // Stale streaks restart the curve rather than escalating it.
        if entry
            .last_failure
            .is_some_and(|at| at.elapsed() > FAILURE_DECAY)
        {
            entry.failures = 0;
        }
        entry.last_failure = Some(Instant::now());
        entry.failures += 1;
        let backoff = self
            .config
            .cooldown_base
            .saturating_mul(1u32 << (entry.failures - 1).min(16))
            .min(self.config.cooldown_max);
        entry.cooldown_until = Some(Instant::now() + backoff);
    }

    /// Why `device_id` can't be dialed at all: it takes only Direct Link, and
    /// there is no key to speak it with. Its key and its `relay-noise-v1`
    /// both come from the edge, so their absence is no reason to drop the
    /// encryption.
    fn unsealable(&self, device_id: &str) -> Option<RpcError> {
        let dialer = self.config.dl.as_ref()?;
        if dialer.speaks_dl(device_id) || !dialer.requires_dl(device_id) {
            return None;
        }
        Some(if dialer.too_old(device_id) {
            RpcError::Transport(format!(
                "peer {device_id}: the host does not support encrypted connections through the \
                 relay; update Halterio there"
            ))
        } else {
            no_plaintext(device_id, "its Direct Link key isn’t listed")
        })
    }

    async fn dial(&self, device_id: &str) -> Result<Arc<DeviceLink>, RpcError> {
        // Fresh token on every attempt — an expired one is never reused.
        let token = self
            .config
            .token
            .token()
            .await
            .map_err(|e| RpcError::Transport(e.to_string()))?;
        let url = || {
            let conn_id = uuid::Uuid::new_v4().to_string();
            device_room_ws_url(
                &self.config.edge_url,
                device_id,
                "client",
                Some(&conn_id),
                &token,
            )
        };
        // Bounded connect: `DeviceLink::connect` was the one unbounded await
        // under `forward()` — a wedged edge socket hung callers indefinitely
        // and only the UI's own per-call timers saved them (silently).
        const DIAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
        let timed_out = || RpcError::Transport(format!("peer {device_id}: connect timed out"));
        let mut secured = None;
        // `speaks_dl` is what pins a device, so the pin is read after it: the
        // first dial after a device starts speaking Direct Link is already
        // pinned (review F1-10).
        let speaks = self
            .config
            .dl
            .as_ref()
            .filter(|d| d.speaks_dl(device_id));
        let required = self
            .config
            .dl
            .as_ref()
            .is_some_and(|d| d.requires_dl(device_id));
        if let Some(dialer) = speaks {
            tracing::info!(device = %device_id, "peer: dialing Direct Link via device room");
            let dialed = tokio::time::timeout(
                DIAL_CONNECT_TIMEOUT,
                DeviceLink::connect_dl(&url(), device_id, dialer.as_ref()),
            )
            .await
            .map_err(|_| timed_out())
            .and_then(|link| link);
            match dialed {
                Ok(link) => secured = Some(link),
                // Nobody there: plaintext wouldn't reach it either.
                Err(RpcError::Transport(code)) if code == HOST_OFFLINE || code == HOST_CLOSED => {
                    return Err(RpcError::Transport(format!("peer {device_id}: {code}")));
                }
                Err(err) if required => {
                    tracing::warn!(device = %device_id, error = %err,
                        "peer: Direct Link through the relay failed; not falling back");
                    return Err(no_plaintext(device_id, &err.to_string()));
                }
                Err(err) => tracing::warn!(
                    device = %device_id,
                    error = %err,
                    "peer: Direct Link through the relay failed; using plaintext"
                ),
            }
        } else if let Some(err) = self.unsealable(device_id) {
            return Err(err);
        }
        let link = match secured {
            Some(link) => link,
            None => {
                tracing::info!(device = %device_id, "peer: dialing via device room");
                tokio::time::timeout(DIAL_CONNECT_TIMEOUT, DeviceLink::connect(&url()))
                    .await
                    .map_err(|_| timed_out())??
            }
        };
        let link = Arc::new(link);
        // Readiness probe: prove the host answers before caching (an offline host bounces
        // host_offline, which closes the link and fails this call fast).
        let client = link.client();
        let probe = client.call(
            crate::methods::LIST_HARNESSES,
            serde_json::json!({ READINESS_PROBE_PARAM: true }),
        );
        tokio::time::timeout(self.config.probe_timeout, probe)
            .await
            .map_err(|_| {
                RpcError::Transport(format!("peer {device_id}: readiness check timed out"))
            })?
            .map_err(|e| {
                RpcError::Transport(format!("peer {device_id}: readiness check failed: {e}"))
            })?;
        Ok(link)
    }

    fn spawn_evictor(self: &Arc<Self>, device_id: String, link: &Arc<DeviceLink>) {
        let mut closed = link.closed();
        let cache = Arc::downgrade(self);
        let link_ptr = Arc::as_ptr(link) as usize;
        tokio::spawn(async move {
            loop {
                if closed.borrow().is_some() {
                    break;
                }
                if closed.changed().await.is_err() {
                    break;
                }
            }
            let Some(cache) = cache.upgrade() else { return };
            let mut links = lock(&cache.links);
            // Evict only if this exact link is still the cached one.
            if links
                .get(&device_id)
                .is_some_and(|l| Arc::as_ptr(l) as usize == link_ptr)
            {
                tracing::info!(device = %device_id, "peer: link dropped — evicting");
                links.remove(&device_id);
            }
        });
    }
}

fn no_plaintext(device_id: &str, why: &str) -> RpcError {
    RpcError::Transport(format!(
        "peer {device_id}: couldn’t open an encrypted connection through the relay ({why}); \
         this computer doesn’t fall back to plaintext"
    ))
}

// ---------------------------------------------------------------------------
// Codec tests — vectors ported from edge/src/device-frame.test.ts
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[tokio::test(start_paused = true)]
    async fn blocked_relay_upload_closes_link_and_fails_pending_rpc() {
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
        let (client, _peer) = tokio::io::duplex(64);
        let (client, progress) = halterio_sync::socket::ProgressIo::new(client);
        let socket = halterio_sync::socket::Connection {
            socket: WebSocketStream::from_raw_socket(client, Role::Client, None).await,
            progress,
        };
        let link = DeviceLink::from_socket(socket);
        let client = link.client();
        let request = client.call(
            "test.upload",
            serde_json::json!({"bytes": "x".repeat(4096)}),
        );
        let result = tokio::time::timeout(SILENCE_LEASE + Duration::from_secs(1), request)
            .await
            .expect("blocked upload stranded the RPC");
        assert!(matches!(result, Err(RpcError::Closed)));
        assert!(link.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_link_releases_a_blocked_transport() {
        use tokio::io::AsyncReadExt;
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
        let (client, mut peer) = tokio::io::duplex(8);
        let (client, progress) = halterio_sync::socket::ProgressIo::new(client);
        let socket = halterio_sync::socket::Connection {
            socket: WebSocketStream::from_raw_socket(client, Role::Client, None).await,
            progress,
        };
        let link = DeviceLink::from_socket(socket);
        tokio::task::yield_now().await; // initial echo fills the uplink
        drop(link);
        let mut received = Vec::new();
        tokio::time::timeout(Duration::from_secs(1), peer.read_to_end(&mut received))
            .await
            .expect("dropping the link leaked the socket")
            .unwrap();
        assert!(!received.is_empty());
    }

    use super::*;

    fn header(s: &str, k: &str) -> DeviceFrameHeader {
        DeviceFrameHeader::new(s, k)
    }

    #[test]
    fn round_trips_header_and_payload() {
        // device-frame.test.ts: "round-trips header + payload"
        let payload = [1u8, 2, 3, 250, 255];
        let h = header("term-42", "term").with_to("conn-9");
        let frame = encode_device_frame(&h, &payload).expect("encode");
        let (decoded, out) = decode_device_frame(&frame).expect("decode");
        assert_eq!(decoded, h);
        assert_eq!(out, payload);
    }

    #[test]
    fn handles_empty_payloads_and_long_headers() {
        // device-frame.test.ts: "handles empty payloads and long headers" — the 200-char
        // stream id forces a multi-byte uleb128 length prefix.
        let mut h = header(&"x".repeat(200), "rpc");
        h.from = Some("conn-1".into());
        let frame = encode_device_frame(&h, &[]).expect("encode");
        let json_len = serde_json::to_vec(&h).expect("json").len();
        assert!(json_len > 0x7f, "vector must exercise multi-byte uleb128");
        assert_eq!(frame[0], (json_len & 0x7f) as u8 | 0x80);
        assert_eq!(frame[1], (json_len >> 7) as u8);
        let (decoded, out) = decode_device_frame(&frame).expect("decode");
        assert_eq!(decoded, h);
        assert!(out.is_empty());
    }

    #[test]
    fn byte_parity_with_ts_encoder() {
        // Byte-exact fixture computed from the TS encoder (uleb128 ‖ JSON.stringify
        // key order s,k,to,from ‖ payload).
        let frame = encode_device_frame(&header("a", "rpc"), &[1, 2]).expect("encode");
        let expected_json = br#"{"s":"a","k":"rpc"}"#;
        assert_eq!(frame[0] as usize, expected_json.len());
        assert_eq!(&frame[1..1 + expected_json.len()], expected_json);
        assert_eq!(&frame[1 + expected_json.len()..], &[1, 2]);

        let routed =
            encode_device_frame(&header("s1", "term").with_to("c9"), b"x").expect("encode");
        let expected = br#"{"s":"s1","k":"term","to":"c9"}"#;
        assert_eq!(routed[0] as usize, expected.len());
        assert_eq!(&routed[1..1 + expected.len()], expected);
    }

    #[test]
    fn decodes_relay_control_payloads() {
        let payload = br#"{"error":"host_offline"}"#;
        assert_eq!(relay_error_code(payload).as_deref(), Some(HOST_OFFLINE));
        assert_eq!(relay_error_code(b"not json"), None);
    }

    #[test]
    fn rejects_malformed_frames() {
        assert!(decode_device_frame(&[]).is_err()); // empty: truncated uleb128
        assert!(decode_device_frame(&[0x85]).is_err()); // continuation bit, no next byte
        assert!(decode_device_frame(&[10, b'{']).is_err()); // truncated header
        let mut minimal = vec![15u8];
        minimal.extend_from_slice(br#"{"s":"a","k":"b"}"#[..15].as_ref()); // wrong len: truncated JSON
        assert!(decode_device_frame(&minimal).is_err());
        let mut valid = vec![17u8];
        valid.extend_from_slice(br#"{"s":"a","k":"b"}"#);
        valid.push(9); // trailing payload byte
        let (h, p) = decode_device_frame(&valid).expect("valid minimal frame");
        assert_eq!((h.s.as_str(), h.k.as_str()), ("a", "b"));
        assert_eq!(p, vec![9]);
        assert!(decode_device_frame(&[0xff, 0xff, 0xff, 0xff, 0xff, 0x01]).is_err()); // overflow
    }

    struct Null;
    #[async_trait]
    impl RpcService for Null {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<crate::RpcReply, RpcError> {
            Ok(crate::RpcReply::Value(serde_json::Value::Null))
        }
    }

    fn noop_nudge() -> NudgeHandler {
        Arc::new(|_| true)
    }

    fn client_frame(kind: &str, from: &str, payload: &[u8]) -> Vec<u8> {
        let mut header = DeviceFrameHeader::new(kind, kind);
        header.from = Some(from.into());
        encode_device_frame(&header, payload).unwrap()
    }

    /// A conn speaks the kind of its first frame: `dl` goes to the handler
    /// (once per conn, and never to the plaintext service), `rpc` to the
    /// service, and frames of the other kind are dropped. Without a handler
    /// a `dl` conn is closed with an empty frame.
    #[tokio::test]
    async fn a_conn_speaks_the_kind_of_its_first_frame() {
        let opened: Arc<Mutex<Vec<(String, DlFrames)>>> = Arc::default();
        let keep = opened.clone();
        let handler: DlHandler = Arc::new(move |conn, frames| lock(&keep).push((conn, frames)));
        let service: Arc<dyn RpcService> = Arc::new(Null);
        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
        let mut conns = HashMap::new();
        let route =
            async |bytes: Vec<u8>, conns: &mut HashMap<String, HostConn>, dl: Option<DlHandler>| {
                handle_host_frame(
                    &bytes,
                    conns,
                    &service,
                    &out_tx,
                    &noop_nudge(),
                    dl.as_ref(),
                    None,
                )
                .await
            };
        route(
            client_frame(DL_KIND, "a", b"prelude"),
            &mut conns,
            Some(handler.clone()),
        )
        .await;
        route(
            client_frame(DL_KIND, "a", b"msg1"),
            &mut conns,
            Some(handler.clone()),
        )
        .await;
        route(
            client_frame(RPC_KIND, "a", br#"{"id":1,"method":"X"}"#),
            &mut conns,
            Some(handler.clone()),
        )
        .await;
        {
            let mut opened = lock(&opened);
            assert_eq!(opened.len(), 1);
            let (conn, frames) = &mut opened[0];
            assert_eq!(conn, "a");
            assert_eq!(frames.inbound.try_recv().unwrap(), b"prelude");
            assert_eq!(frames.inbound.try_recv().unwrap(), b"msg1");
            assert!(
                frames.inbound.try_recv().is_err(),
                "the rpc frame was dropped"
            );
            // The handler's answer goes back to `a` as a dl frame.
            frames.outbound.try_send(b"reply".to_vec()).unwrap();
        }
        let (header, payload) = decode_device_frame(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            (header.k.as_str(), header.to.as_deref()),
            (DL_KIND, Some("a"))
        );
        assert_eq!(payload, b"reply");

        // A plaintext conn ignores dl frames.
        route(
            client_frame(RPC_KIND, "b", br#"{"id":1,"method":"X"}"#),
            &mut conns,
            Some(handler.clone()),
        )
        .await;
        route(
            client_frame(DL_KIND, "b", b"prelude"),
            &mut conns,
            Some(handler.clone()),
        )
        .await;
        assert_eq!(lock(&opened).len(), 1);
        let (header, _) = decode_device_frame(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            (header.k.as_str(), header.to.as_deref()),
            (RPC_KIND, Some("b"))
        );

        // The handler lets go of `a`: the client gets the closing empty frame.
        lock(&opened).clear();
        let (header, payload) = decode_device_frame(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            (header.k.as_str(), header.to.as_deref()),
            (DL_KIND, Some("a"))
        );
        assert!(payload.is_empty());

        // No handler: closed at the first frame, never opened.
        route(client_frame(DL_KIND, "c", b"prelude"), &mut conns, None).await;
        let (header, payload) = decode_device_frame(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            (header.k.as_str(), header.to.as_deref()),
            (DL_KIND, Some("c"))
        );
        assert!(payload.is_empty());
        assert!(!conns.contains_key("c"));
    }

    /// Random frames from random conns (any kind, empty and oversized
    /// payloads, relay teardowns) never panic, never hand the handler an
    /// empty or oversized message, and every frame the host sends back is
    /// addressed to a conn.
    #[tokio::test]
    async fn random_frames_route_without_panicking() {
        let mut seed = 0x5eed_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = seen.clone();
        let handler: DlHandler = Arc::new(move |_, mut frames: DlFrames| {
            let counter = counter.clone();
            tokio::spawn(async move {
                while let Some(payload) = frames.inbound.recv().await {
                    assert!(!payload.is_empty() && payload.len() <= MAX_DL_PAYLOAD);
                    counter.fetch_add(1, Ordering::Relaxed);
                }
            });
        });
        let service: Arc<dyn RpcService> = Arc::new(Null);
        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(1 << 16);
        let drain = tokio::spawn(async move {
            while let Some(frame) = out_rx.recv().await {
                let (header, _) = decode_device_frame(&frame).unwrap();
                assert!(header.to.is_some(), "{header:?}");
            }
        });
        let mut conns = HashMap::new();
        let nudge = noop_nudge();
        let kinds = [DL_KIND, RPC_KIND, ECHO_KIND, RELAY_KIND, NUDGE_KIND, "term"];
        for _ in 0..3_000 {
            let kind = kinds[next() as usize % kinds.len()];
            let from = format!("c{}", next() % 6);
            let payload: Vec<u8> = match next() % 5 {
                0 => Vec::new(),
                1 => vec![7; MAX_DL_PAYLOAD + 1],
                _ => (0..next() % 200).map(|_| next() as u8).collect(),
            };
            let frame = if next() % 10 == 0 {
                (0..next() % 40).map(|_| next() as u8).collect()
            } else {
                client_frame(kind, &from, &payload)
            };
            handle_host_frame(
                &frame,
                &mut conns,
                &service,
                &out_tx,
                &nudge,
                Some(&handler),
                None,
            )
            .await;
        }
        drop(conns);
        drop(out_tx);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(seen.load(Ordering::Relaxed) > 0);
        drain.abort();
    }

    #[test]
    fn ws_url_shapes() {
        let url = device_room_ws_url(
            "https://edge.example/",
            "dev-1",
            "client",
            Some("c1"),
            "tok",
        );
        assert_eq!(
            url,
            "wss://edge.example/device/dev-1/ws?role=client&connId=c1&token=tok"
        );
        let host = device_room_ws_url("http://localhost:26640", "d", "host", None, "t");
        assert_eq!(host, "ws://localhost:26640/device/d/ws?role=host&token=t");
    }
}
