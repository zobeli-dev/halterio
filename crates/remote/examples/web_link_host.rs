//! A Direct Link host for the web app's live interop test
//! (`apps/web/src/lib/protocol/noise.host.test.ts`): the real [`RemoteHost`]
//! serving relayed conns ([`RemoteHost::serve_frames`], what `HostRelay` does
//! on an engine), behind a loopback WebSocket that frames messages as the
//! device room does (`dl` and `echo` frames, the `ping`/`pong` text). The
//! browser key given on the command line is mirrored as an account device of
//! kind `browser`, so it gets a browser's default scopes.
//!
//! ```sh
//! cargo build -p halterio-remote --example web_link_host
//! target/debug/examples/web_link_host <browser public key, hex>
//! ```
//!
//! Prints one JSON line, `{"address": "127.0.0.1:…", "hostKey": "<hex>"}`,
//! then serves until stdin closes.

use std::sync::Arc;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use halterio_remote::store::PairedDevices;
use halterio_remote::{AccountEntry, AccountKind, Audit, HandshakeLimits, Identity, RemoteHost};
use halterio_rpc::device_room::{DeviceFrameHeader, decode_device_frame, encode_device_frame};
use halterio_rpc::{DlFrames, RpcError, RpcReply, RpcService};
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio_tungstenite::tungstenite::Message;

/// A stand-in engine: answers what the web app's link asks first, and echoes
/// the method of anything else (scopes are checked before it is reached).
struct Engine;

#[async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        Ok(RpcReply::Value(match method {
            "ListHarnesses" => json!([{ "id": "mock", "name": "Mock" }]),
            "EngineInfo" => json!({ "deviceId": "web-link-host", "params": params }),
            _ => json!({ "method": method }),
        }))
    }
}

fn unhex(text: &str) -> [u8; 32] {
    let bytes: Vec<u8> = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect();
    bytes.try_into().expect("a 32-byte key")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[tokio::main]
async fn main() {
    let browser = unhex(
        &std::env::args()
            .nth(1)
            .expect("the browser's public key, hex"),
    );
    let dir = tempfile::tempdir().unwrap();
    let host = RemoteHost::new(
        Identity::generate().unwrap(),
        PairedDevices::load(dir.path()).unwrap(),
        Arc::new(Audit::in_memory()),
        "web-link-host".into(),
        "Link host".into(),
        Arc::new(Engine),
        HandshakeLimits::default(),
    );
    host.sync_account_devices(&[AccountEntry {
        id: "browser-test".into(),
        kind: AccountKind::Browser,
        name: "Chrome on macOS".into(),
        platform: "web".into(),
        public_key: browser,
        revoked: false,
        admission: 1,
    }])
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!(
        "{}",
        json!({ "address": listener.local_addr().unwrap().to_string(), "hostKey": hex(host.public_key()) })
    );

    let serve = async {
        while let Ok((stream, _)) = listener.accept().await {
            let host = host.clone();
            tokio::spawn(async move {
                let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                bridge(ws, host).await;
            });
        }
    };
    // Serve until the test closes our stdin.
    let stdin = async {
        let mut sink = Vec::new();
        let _ = tokio::io::stdin().read_to_end(&mut sink).await;
    };
    tokio::select! {
        _ = serve => {}
        _ = stdin => {}
    }
}

/// One client socket as one relayed conn: `dl` payloads into
/// `serve_frames`, its messages back as `dl` frames; `echo` frames and
/// `ping` answered as the device room and the edge do.
async fn bridge(
    ws: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    host: Arc<RemoteHost>,
) {
    let (host_end, mut conn) = DlFrames::pipe();
    tokio::spawn(host.serve_frames(host_end));
    let (mut tx, mut rx) = ws.split();
    let frame = |kind: &str, payload: &[u8]| {
        encode_device_frame(&DeviceFrameHeader::new(kind, kind), payload).expect("a frame encodes")
    };
    loop {
        tokio::select! {
            message = rx.next() => {
                let Some(Ok(message)) = message else { break };
                match message {
                    Message::Text(text) if text == "ping" => {
                        if tx.send(Message::Text("pong".into())).await.is_err() { break }
                    }
                    Message::Binary(bytes) => {
                        let Ok((header, payload)) = decode_device_frame(&bytes) else { break };
                        if header.k == "echo" {
                            if tx.send(Message::Binary(frame("echo", &payload))).await.is_err() { break }
                        } else if header.k == "dl" {
                            let close = payload.is_empty();
                            if conn.outbound.send(payload).await.is_err() || close { break }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = conn.inbound.recv() => {
                let payload = out.unwrap_or_default();
                let close = payload.is_empty();
                if tx.send(Message::Binary(frame("dl", &payload))).await.is_err() || close { break }
            }
        }
    }
    let _ = tx.close().await;
}
