//! Direct Link's transport, shared by the host and the dialer: the
//! handshake loop, sealed envelopes, and the pump that joins a [`Session`] to
//! the string channels `halterio_rpc` serves and calls over (design §4.2–4.3).
//! Both carry the same messages over a [`Wire`]: a WebSocket on the LAN
//! listener, or the account relay's `dl` frames ([`FrameWire`],
//! docs/design/one-connection-model.md §5.1).
//!
//! Besides RPC frames, an envelope can be a control message:
//! `{"remote":"echo"}` (keepalive; the host echoes it back) or
//! `{"remote":"revoked"}` (the host revoked the device and is closing).

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::frame::MAX_NOISE_MESSAGE;
use crate::noise::{Handshake, Session};
use crate::{RemoteError, Result};

/// The path the listener serves.
pub const LINK_PATH: &str = "/link";
/// How often a client sends `{"remote":"echo"}`.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
/// Either end drops a connection that has been silent this long.
pub const SILENCE_LEASE: Duration = Duration::from_secs(25);

/// A control envelope: `{"remote":"<kind>"}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Control {
    Echo,
    Revoked,
}

/// The wire shape. A struct, because serde ignores `deny_unknown_fields` on
/// an internally tagged enum's unit variants.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlEnvelope {
    remote: Control,
}

impl Control {
    fn encode(self) -> Vec<u8> {
        serde_json::to_vec(&ControlEnvelope { remote: self }).expect("controls serialize")
    }

    /// RPC frames always carry `id`, so they never parse as a control.
    fn decode(envelope: &[u8]) -> Option<Control> {
        if envelope.len() > 32 {
            return None;
        }
        serde_json::from_slice::<ControlEnvelope>(envelope)
            .ok()
            .map(|c| c.remote)
    }
}

/// WebSocket limits: no message may exceed one Noise message.
pub(crate) fn ws_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_NOISE_MESSAGE),
        max_frame_size: Some(MAX_NOISE_MESSAGE),
        ..WebSocketConfig::default()
    }
}

/// One Direct Link message: the text prelude, or a binary Noise message.
#[derive(Debug)]
pub(crate) enum WireMessage {
    Text(String),
    Binary(Vec<u8>),
}

/// What carries Direct Link messages: a WebSocket on the LAN listener, or
/// the account relay's `dl` frames ([`FrameWire`]). The handshake, the
/// session and the pump run the same over either.
pub(crate) trait Wire: Send {
    /// The next message. [`RemoteError::Closed`] once the other end left.
    /// Cancel safe.
    fn next(&mut self) -> impl Future<Output = Result<WireMessage>> + Send;
    fn send_text(&mut self, text: String) -> impl Future<Output = Result<()>> + Send;
    /// Send binary messages, in order, as one write.
    fn send_binary(&mut self, messages: Vec<Vec<u8>>) -> impl Future<Output = Result<()>> + Send;
    fn close(&mut self) -> impl Future<Output = ()> + Send;
}

impl<S> Wire for WebSocketStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    /// Pings and pongs are skipped (tungstenite answers pings itself).
    async fn next(&mut self) -> Result<WireMessage> {
        loop {
            match StreamExt::next(self).await {
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Err(RemoteError::Closed),
                Some(Ok(Message::Text(text))) => return Ok(WireMessage::Text(text)),
                Some(Ok(Message::Binary(bytes))) => return Ok(WireMessage::Binary(bytes)),
                Some(Err(err)) => return Err(RemoteError::WebSocket(err.to_string())),
            }
        }
    }

    async fn send_text(&mut self, text: String) -> Result<()> {
        self.send(Message::Text(text))
            .await
            .map_err(|err| RemoteError::WebSocket(err.to_string()))
    }

    async fn send_binary(&mut self, messages: Vec<Vec<u8>>) -> Result<()> {
        for message in messages {
            self.feed(Message::Binary(message))
                .await
                .map_err(|err| RemoteError::WebSocket(err.to_string()))?;
        }
        self.flush()
            .await
            .map_err(|err| RemoteError::WebSocket(err.to_string()))
    }

    async fn close(&mut self) {
        let _ = WebSocketStream::close(self, None).await;
    }
}

/// Direct Link over the account relay: the payloads of one conn's `dl`
/// frames ([`halterio_rpc::DlFrames`]), each one message. The relay frames
/// carry no text/binary flag, so the prelude is told by its place: the
/// host's first inbound message is text, everything after it binary.
/// Closing (or dropping) the wire closes the conn.
pub struct FrameWire {
    outbound: Option<mpsc::Sender<Vec<u8>>>,
    inbound: mpsc::Receiver<Vec<u8>>,
    /// The next inbound message is the prelude.
    text_next: bool,
}

impl FrameWire {
    /// The host's end: the first message it reads is the prelude.
    pub fn host(frames: halterio_rpc::DlFrames) -> FrameWire {
        FrameWire {
            outbound: Some(frames.outbound),
            inbound: frames.inbound,
            text_next: true,
        }
    }

    /// The dialer's end: it sends the prelude and reads only binary.
    pub fn client(frames: halterio_rpc::DlFrames) -> FrameWire {
        FrameWire {
            outbound: Some(frames.outbound),
            inbound: frames.inbound,
            text_next: false,
        }
    }

    async fn push(&mut self, payload: Vec<u8>) -> Result<()> {
        if payload.is_empty() || payload.len() > MAX_NOISE_MESSAGE {
            return Err(RemoteError::Frame(
                "a relayed message is empty or too large",
            ));
        }
        let outbound = self.outbound.as_ref().ok_or(RemoteError::Closed)?;
        outbound
            .send(payload)
            .await
            .map_err(|_| RemoteError::Closed)
    }
}

impl Wire for FrameWire {
    async fn next(&mut self) -> Result<WireMessage> {
        let payload = self.inbound.recv().await.ok_or(RemoteError::Closed)?;
        // The relay's close (it never carries an empty message).
        if payload.is_empty() {
            return Err(RemoteError::Closed);
        }
        if payload.len() > MAX_NOISE_MESSAGE {
            return Err(RemoteError::TooLarge {
                limit: MAX_NOISE_MESSAGE,
            });
        }
        if std::mem::take(&mut self.text_next) {
            return String::from_utf8(payload)
                .map(WireMessage::Text)
                .map_err(|_| RemoteError::Prelude("the prelude is not UTF-8".into()));
        }
        Ok(WireMessage::Binary(payload))
    }

    async fn send_text(&mut self, text: String) -> Result<()> {
        self.push(text.into_bytes()).await
    }

    async fn send_binary(&mut self, messages: Vec<Vec<u8>>) -> Result<()> {
        for message in messages {
            self.push(message).await?;
        }
        Ok(())
    }

    async fn close(&mut self) {
        self.outbound = None;
        self.inbound.close();
    }
}

pub(crate) async fn next_binary(wire: &mut impl Wire) -> Result<Vec<u8>> {
    match wire.next().await? {
        WireMessage::Binary(bytes) => Ok(bytes),
        WireMessage::Text(_) => Err(RemoteError::Frame("expected a binary message")),
    }
}

/// Run `handshake` to completion. `after_read` sees the state after every
/// message read, so the host can refuse an unknown key before it answers.
pub(crate) async fn handshake(
    wire: &mut impl Wire,
    mut handshake: Handshake,
    mut after_read: impl FnMut(&Handshake) -> Result<()> + Send,
) -> Result<Session> {
    while !handshake.is_finished() {
        if handshake.is_my_turn() {
            let message = handshake.write(b"")?;
            wire.send_binary(vec![message]).await?;
        } else {
            let message = next_binary(wire).await?;
            handshake.read(&message)?;
            after_read(&handshake)?;
        }
    }
    handshake.into_session()
}

/// Seal and send one envelope.
pub(crate) async fn send_envelope(
    wire: &mut impl Wire,
    session: &mut Session,
    envelope: &[u8],
) -> Result<()> {
    let messages = session.seal(envelope)?;
    wire.send_binary(messages).await
}

/// Read and open messages until one completes an envelope.
pub(crate) async fn next_envelope(wire: &mut impl Wire, session: &mut Session) -> Result<Vec<u8>> {
    loop {
        let message = next_binary(wire).await?;
        if let Some(envelope) = session.open(&message)? {
            return Ok(envelope);
        }
    }
}

/// Why a pumped connection ended.
#[derive(Debug)]
pub enum LinkEnd {
    /// The local side finished (its channel closed) or the peer closed.
    Closed,
    /// The host revoked this device (`{"remote":"revoked"}`).
    Revoked,
    /// Nothing arrived for [`SILENCE_LEASE`].
    Silent,
    /// The host closed it: [`Kick::Revoked`] or [`Kick::Stop`].
    Kicked,
    Failed(RemoteError),
}

/// Why the host closes a connection. A dropped sender means [`Kick::Stop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kick {
    /// The device was revoked: tell it, so it forgets this host.
    Revoked,
    /// The listener stopped: just close; the device may come back.
    Stop,
}

/// Which end a pump runs.
pub(crate) enum Side {
    /// Answers echoes; closes when kicked.
    Host { kick: oneshot::Receiver<Kick> },
    /// Sends an echo every `keepalive`.
    Client { keepalive: Duration },
}

/// Act on one opened envelope: answer an echo (host side), stop on
/// `revoked`, or hand an RPC frame to `inbound`. `Some` ends the pump.
async fn deliver(
    ws: &mut impl Wire,
    session: &mut Session,
    envelope: Vec<u8>,
    inbound: &mpsc::Sender<String>,
    answer_echo: bool,
) -> Option<LinkEnd> {
    match Control::decode(&envelope) {
        Some(Control::Echo) => {
            if answer_echo
                && let Err(err) = send_envelope(ws, session, &Control::Echo.encode()).await
            {
                return Some(LinkEnd::Failed(err));
            }
            None
        }
        Some(Control::Revoked) => Some(LinkEnd::Revoked),
        None => {
            let Ok(text) = String::from_utf8(envelope) else {
                return Some(LinkEnd::Failed(RemoteError::Frame("envelope is not UTF-8")));
            };
            inbound.send(text).await.err().map(|_| LinkEnd::Closed)
        }
    }
}

/// How long to look for the host's last words after a send failed.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// Why a link ended whose send failed with `err`. The host says `revoked` and
/// closes at once, so a send can fail while that message is still unread: what
/// already arrived decides, or the device would keep a pairing it lost.
async fn after_failed_send(ws: &mut impl Wire, session: &mut Session, err: RemoteError) -> LinkEnd {
    let last_words = async {
        while let Ok(envelope) = next_envelope(ws, session).await {
            if matches!(Control::decode(&envelope), Some(Control::Revoked)) {
                return true;
            }
        }
        false
    };
    if tokio::time::timeout(LAST_WORDS, last_words).await == Ok(true) {
        return LinkEnd::Revoked;
    }
    match err {
        RemoteError::Closed => LinkEnd::Closed,
        err => LinkEnd::Failed(err),
    }
}

/// Shuttle envelopes between `ws` and the string channels until either side
/// ends: `out` is sealed and sent, opened envelopes go to `inbound`. `first`
/// is an envelope already read from `ws`, handled before anything else.
pub(crate) async fn pump(
    mut ws: impl Wire,
    mut session: Session,
    first: Option<Vec<u8>>,
    mut out: mpsc::Receiver<String>,
    inbound: mpsc::Sender<String>,
    side: Side,
    lease: Duration,
) -> LinkEnd {
    let (mut kick, keepalive) = match side {
        Side::Host { kick } => (Some(kick), None),
        Side::Client { keepalive } => (None, Some(keepalive)),
    };
    if let Some(envelope) = first
        && let Some(end) = deliver(
            &mut ws,
            &mut session,
            envelope,
            &inbound,
            keepalive.is_none(),
        )
        .await
    {
        ws.close().await;
        return end;
    }
    let mut echo = tokio::time::interval(keepalive.unwrap_or(Duration::from_secs(3600)));
    echo.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut silent_after = Instant::now() + lease;
    let end = loop {
        tokio::select! {
            frame = out.recv() => match frame {
                Some(text) => {
                    if let Err(err) = send_envelope(&mut ws, &mut session, text.as_bytes()).await {
                        break after_failed_send(&mut ws, &mut session, err).await;
                    }
                }
                None => break LinkEnd::Closed,
            },
            message = ws.next() => {
                let bytes = match message {
                    Ok(WireMessage::Binary(bytes)) => bytes,
                    Ok(WireMessage::Text(_)) => break LinkEnd::Failed(RemoteError::Frame("text after the handshake")),
                    Err(RemoteError::Closed) => break LinkEnd::Closed,
                    Err(err) => break LinkEnd::Failed(err),
                };
                silent_after = Instant::now() + lease;
                let envelope = match session.open(&bytes) {
                    Ok(Some(envelope)) => envelope,
                    Ok(None) => continue,
                    Err(err) => break LinkEnd::Failed(err),
                };
                if let Some(end) =
                    deliver(&mut ws, &mut session, envelope, &inbound, keepalive.is_none()).await
                {
                    break end;
                }
            }
            _ = echo.tick(), if keepalive.is_some() => {
                if let Err(err) = send_envelope(&mut ws, &mut session, &Control::Echo.encode()).await {
                    break after_failed_send(&mut ws, &mut session, err).await;
                }
            }
            why = async { kick.as_mut().unwrap().await }, if kick.is_some() => {
                if why == Ok(Kick::Revoked) {
                    let _ = send_envelope(&mut ws, &mut session, &Control::Revoked.encode()).await;
                }
                break LinkEnd::Kicked;
            }
            _ = tokio::time::sleep_until(silent_after) => break LinkEnd::Silent,
        }
    };
    ws.close().await;
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_tiny_and_never_rpc_frames() {
        assert_eq!(Control::Echo.encode(), br#"{"remote":"echo"}"#);
        assert_eq!(Control::Revoked.encode(), br#"{"remote":"revoked"}"#);
        assert_eq!(
            Control::decode(br#"{"remote":"echo"}"#),
            Some(Control::Echo)
        );
        for envelope in [
            &br#"{"id":1,"method":"WatchChats"}"#[..],
            br#"{"remote":"echo","id":1}"#,
            br#"{"remote":"shell"}"#,
            b"",
        ] {
            assert_eq!(Control::decode(envelope), None);
        }
    }

    /// The host revokes a device and hangs up before the device's first echo
    /// or call goes out: the failed send must not hide the `revoked`.
    #[tokio::test]
    async fn a_revoke_is_read_even_when_a_send_fails_first() {
        // `select!` picks at random between the ready branches.
        for _ in 0..64 {
            let (client, mut host, ..) = crate::noise::tests::resumed_pair();
            let (host_end, client_end) = halterio_rpc::DlFrames::pipe();
            let mut host_wire = FrameWire::host(host_end);
            send_envelope(&mut host_wire, &mut host, &Control::Revoked.encode())
                .await
                .unwrap();
            drop(host_wire);
            let (calls, out) = mpsc::channel(1);
            calls.send("{}".into()).await.unwrap();
            let (inbound, _replies) = mpsc::channel(1);
            let end = pump(
                FrameWire::client(client_end),
                client,
                None,
                out,
                inbound,
                Side::Client {
                    keepalive: Duration::from_secs(10),
                },
                Duration::from_secs(30),
            )
            .await;
            assert!(matches!(end, LinkEnd::Revoked), "{end:?}");
        }
    }
}
