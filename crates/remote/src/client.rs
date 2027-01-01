//! The dialing side: pair with a host, then resume to get an [`RpcClient`]
//! over Direct Link, from one address ([`resume`]) or the first of several
//! that answers ([`resume_any`], or [`resume_fastest`] to try them side by
//! side). The controller's paired-host list is
//! [`crate::hosts`].

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use halterio_rpc::RpcClient;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::frame::Prelude;
use crate::host::unix_now;
use crate::identity::{Identity, KEY_LEN};
use crate::link::{self, KEEPALIVE_INTERVAL, LinkEnd, SILENCE_LEASE, Side, Wire};
use crate::noise::Handshake;
use crate::pairing::{APPROVAL_TIMEOUT_SECS, PairRequest, PairResult, PairedHost, PairingClient};
use crate::{RemoteError, Result};

/// Connecting and handshaking, together.
pub const DIAL_TIMEOUT: Duration = Duration::from_secs(10);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The WebSocket URL for an address: `host:port` is plain `ws://` (Noise
/// already encrypts), and a `ws://` or `wss://` URL is used as written, with
/// [`link::LINK_PATH`] added when it has no path. The URL form reaches a host
/// behind an HTTPS proxy, such as a Cloud computer's public URL.
pub fn link_url(addr: &str) -> String {
    let addr = addr.trim();
    match addr.split_once("://") {
        Some((scheme, rest)) if scheme == "ws" || scheme == "wss" => {
            if rest.trim_end_matches('/').contains('/') {
                addr.to_string()
            } else {
                format!(
                    "{scheme}://{}{}",
                    rest.trim_end_matches('/'),
                    link::LINK_PATH
                )
            }
        }
        _ => format!("ws://{addr}{}", link::LINK_PATH),
    }
}

/// Whether an address is a full `ws://` or `wss://` URL rather than `host:port`.
pub fn is_link_url(addr: &str) -> bool {
    let addr = addr.trim();
    addr.starts_with("ws://") || addr.starts_with("wss://")
}

async fn connect(addr: &str) -> Result<Ws> {
    let url = link_url(addr);
    let (ws, _) = tokio_tungstenite::connect_async_with_config(url, Some(link::ws_config()), false)
        .await
        .map_err(|err| RemoteError::WebSocket(err.to_string()))?;
    Ok(ws)
}

/// Pair with the host at `addr` (`host:port`) and wait for the person there
/// to answer. Returns what to keep for [`resume`].
pub async fn pair(
    addr: &str,
    identity: &Identity,
    client: PairingClient,
    request: &PairRequest,
) -> Result<PairedHost> {
    pair_watching(addr, identity, client, request, |_| {}).await
}

/// [`pair`], calling `handshaken` with the host's key once the handshake is
/// done and the request is on its way. A device that typed the code shows its
/// fingerprint while the host's person decides (design §4.2).
pub async fn pair_watching(
    addr: &str,
    identity: &Identity,
    client: PairingClient,
    request: &PairRequest,
    handshaken: impl FnOnce(&[u8; KEY_LEN]),
) -> Result<PairedHost> {
    let handshake = client.handshake(identity, unix_now())?;
    let prelude = client.prelude();
    let (mut ws, mut session) = tokio::time::timeout(DIAL_TIMEOUT, async {
        let mut ws = connect(addr).await?;
        ws.send_text(prelude.encode()).await?;
        let session = link::handshake(&mut ws, handshake, |_| Ok(())).await?;
        Ok::<_, RemoteError>((ws, session))
    })
    .await
    .map_err(|_| RemoteError::Timeout)??;
    let host_key = *session.remote_static();
    link::send_envelope(&mut ws, &mut session, &serde_json::to_vec(request)?).await?;
    handshaken(&host_key);
    let answer = Duration::from_secs(APPROVAL_TIMEOUT_SECS) + DIAL_TIMEOUT;
    let envelope = tokio::time::timeout(answer, link::next_envelope(&mut ws, &mut session))
        .await
        .map_err(|_| RemoteError::Timeout)??;
    let result: PairResult = serde_json::from_slice(&envelope)?;
    Wire::close(&mut ws).await;
    client.finish(host_key, addr, result)
}

/// A resumed connection: call the host through [`DirectLink::client`].
pub struct DirectLink {
    client: Arc<RpcClient>,
    ended: oneshot::Receiver<LinkEnd>,
    task: tokio::task::JoinHandle<()>,
}

impl DirectLink {
    pub fn client(&self) -> &RpcClient {
        &self.client
    }

    /// The client, to keep beyond a borrow (a proxied stream holds one).
    pub fn shared_client(&self) -> Arc<RpcClient> {
        self.client.clone()
    }

    /// Wait for the connection to end and say why.
    pub async fn ended(&mut self) -> LinkEnd {
        (&mut self.ended).await.unwrap_or(LinkEnd::Closed)
    }
}

impl Drop for DirectLink {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Reconnect to a host this device paired with.
pub async fn resume(
    addr: &str,
    identity: &Identity,
    host_key: &[u8; KEY_LEN],
) -> Result<DirectLink> {
    tokio::time::timeout(DIAL_TIMEOUT, async {
        let ws = connect(addr).await?;
        resume_over(ws, identity, host_key).await
    })
    .await
    .map_err(|_| RemoteError::Timeout)?
}

/// Resume over a wire already open to the host: the prelude, the `IK`
/// handshake, then the pump. The socket dialer and the relay's
/// ([`crate::relay`]) share it.
pub(crate) async fn resume_over(
    mut wire: impl Wire + 'static,
    identity: &Identity,
    host_key: &[u8; KEY_LEN],
) -> Result<DirectLink> {
    let prelude = Prelude::resume().encode();
    let handshake = Handshake::resume_client(identity, prelude.as_bytes(), host_key)?;
    wire.send_text(prelude).await?;
    let session = link::handshake(&mut wire, handshake, |_| Ok(())).await?;
    let (out_tx, out_rx) = mpsc::channel::<String>(256);
    let (in_tx, in_rx) = mpsc::channel::<String>(256);
    let (ended_tx, ended) = oneshot::channel();
    let task = tokio::spawn(async move {
        let end = link::pump(
            wire,
            session,
            None,
            out_rx,
            in_tx,
            Side::Client {
                keepalive: KEEPALIVE_INTERVAL,
            },
            SILENCE_LEASE,
        )
        .await;
        let _ = ended_tx.send(end);
    });
    Ok(DirectLink {
        client: Arc::new(RpcClient::new(out_tx, in_rx)),
        ended,
        task,
    })
}

/// Resume through the first of `addrs` that answers. Returns the link and
/// the address that worked.
///
/// Stops at the first answer that isn't about reachability: a host that
/// closes the handshake (an unknown or revoked key, a rate limit) or speaks
/// something else would say the same through every address.
pub async fn resume_any(
    addrs: &[String],
    identity: &Identity,
    host_key: &[u8; KEY_LEN],
) -> Result<(DirectLink, String)> {
    let mut last = RemoteError::WebSocket("no address to dial".into());
    for addr in addrs {
        match resume(addr, identity, host_key).await {
            Ok(link) => return Ok((link, addr.clone())),
            Err(err @ (RemoteError::Io(_) | RemoteError::WebSocket(_) | RemoteError::Timeout)) => {
                last = err;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last)
}

/// How long [`resume_fastest`] gives an address before it dials the next one
/// beside it (RFC 8305's connection attempt delay).
pub const NEXT_ADDRESS_AFTER: Duration = Duration::from_millis(250);
/// How long a connected address gets to finish the handshake before
/// [`resume_fastest`] goes on with the others.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(4);

/// Resume through the first of `addrs` that connects, in order of preference:
/// each gets a head start of [`NEXT_ADDRESS_AFTER`] on the next one, so an
/// address of a network this device has left costs that and not its whole
/// [`DIAL_TIMEOUT`]. Returns the link and the address that worked.
///
/// Only the connections race. Handshakes run one at a time: a host lets a
/// device have two at once and counts one it refuses as a failure
/// ([`crate::slots`]), while a connection that closes before its handshake
/// counts for nothing. Any failure goes on to the next address: on another
/// network a different machine may answer there.
pub async fn resume_fastest(
    addrs: &[String],
    identity: &Identity,
    host_key: &[u8; KEY_LEN],
) -> Result<(DirectLink, String)> {
    let dial = |addr: String| async move {
        let connected = tokio::time::timeout(DIAL_TIMEOUT, connect(&addr))
            .await
            .unwrap_or(Err(RemoteError::Timeout));
        (addr, connected)
    };
    let mut rest: VecDeque<String> = addrs.iter().cloned().collect();
    let mut dials = FuturesUnordered::new();
    let mut next_at = tokio::time::Instant::now();
    let mut last = RemoteError::WebSocket("no address to dial".into());
    loop {
        if dials.is_empty() || tokio::time::Instant::now() >= next_at {
            match rest.pop_front() {
                Some(addr) => {
                    dials.push(dial(addr));
                    next_at = tokio::time::Instant::now() + NEXT_ADDRESS_AFTER;
                }
                None if dials.is_empty() => return Err(last),
                None => {}
            }
        }
        tokio::select! {
            Some((addr, connected)) = dials.next() => {
                let resumed = match connected {
                    Ok(ws) => tokio::time::timeout(
                        HANDSHAKE_TIMEOUT,
                        resume_over(ws, identity, host_key),
                    )
                    .await
                    .unwrap_or(Err(RemoteError::Timeout)),
                    Err(err) => Err(err),
                };
                match resumed {
                    Ok(link) => return Ok((link, addr)),
                    // The next one needn't wait out this one's head start.
                    Err(err) => {
                        last = err;
                        next_at = tokio::time::Instant::now();
                    }
                }
            }
            _ = tokio::time::sleep_until(next_at), if !rest.is_empty() => {}
        }
    }
}

#[cfg(test)]
mod link_url_tests {
    use super::{is_link_url, link_url};

    #[test]
    fn a_host_and_port_dials_plain_websocket() {
        assert_eq!(link_url("10.0.0.2:28655"), "ws://10.0.0.2:28655/link");
        assert_eq!(link_url("[fe80::1]:28655"), "ws://[fe80::1]:28655/link");
        assert!(!is_link_url("10.0.0.2:28655"));
    }

    #[test]
    fn a_url_is_dialed_as_written_with_the_link_path_added() {
        assert_eq!(
            link_url("wss://bx-1-28655.on.boat.dev"),
            "wss://bx-1-28655.on.boat.dev/link"
        );
        assert_eq!(
            link_url("wss://bx-1-28655.on.boat.dev/"),
            "wss://bx-1-28655.on.boat.dev/link"
        );
        assert_eq!(
            link_url("ws://proxy.local/halterio/link"),
            "ws://proxy.local/halterio/link"
        );
        assert!(is_link_url(" wss://bx-1-28655.on.boat.dev"));
    }
}
