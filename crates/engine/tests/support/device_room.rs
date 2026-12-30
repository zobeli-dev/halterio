//! A minimal in-memory DeviceRoom (the routing subset of
//! edge/src/device-room.ts): client frames go to the host with `from`
//! stamped, host frames to the client named by `to`, routing keys stripped.
//! The edge doesn't look inside frames; this one can be told to flip a byte
//! of every client `dl` payload, as a compromised edge might, and to drop
//! everyone on it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::{SinkExt, StreamExt};
use halterio_rpc::{DeviceFrameHeader, decode_device_frame, encode_device_frame};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as WsRequest, Response as WsResponse,
};

#[derive(Default)]
struct RelayState {
    host: Option<mpsc::UnboundedSender<Vec<u8>>>,
    clients: HashMap<String, mpsc::UnboundedSender<Vec<u8>>>,
}

pub struct FakeDeviceRoom {
    pub url: String,
    /// Flip the last byte of every client → host `dl` payload.
    #[allow(dead_code)]
    pub tamper: Arc<AtomicBool>,
    /// The largest client → host message so far; the edge closes the socket
    /// of one over 1 MiB.
    #[allow(dead_code)]
    pub largest: Arc<AtomicUsize>,
    state: Arc<Mutex<RelayState>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeDeviceRoom {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeDeviceRoom {
    pub fn host_connected(&self) -> bool {
        self.state.lock().unwrap().host.is_some()
    }

    /// End every client's socket, as a connection lost mid-call does.
    #[allow(dead_code)]
    pub fn drop_clients(&self) {
        self.state.lock().unwrap().clients.clear();
    }

    /// The host is gone, and the edge says so to whoever calls it.
    #[allow(dead_code)]
    pub fn drop_host(&self) {
        let mut state = self.state.lock().unwrap();
        state.host = None;
        state.clients.clear();
    }

    pub async fn start() -> FakeDeviceRoom {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind relay");
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(RelayState::default()));
        let tamper = Arc::new(AtomicBool::new(false));
        let largest = Arc::new(AtomicUsize::new(0));
        let (accept_state, accept_tamper) = (state.clone(), tamper.clone());
        let accept_largest = largest.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(socket(
                    stream,
                    accept_state.clone(),
                    accept_tamper.clone(),
                    accept_largest.clone(),
                ));
            }
        });
        FakeDeviceRoom {
            url,
            tamper,
            largest,
            state,
            task,
        }
    }
}

#[allow(clippy::result_large_err)]
async fn socket(
    stream: tokio::net::TcpStream,
    state: Arc<Mutex<RelayState>>,
    tamper: Arc<AtomicBool>,
    largest: Arc<AtomicUsize>,
) {
    let mut uri = String::new();
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, |req: &WsRequest, res: WsResponse| {
        uri = req.uri().to_string();
        Ok(res)
    })
    .await
    else {
        return;
    };
    let query = uri.split_once('?').map(|(_, q)| q).unwrap_or("");
    let is_host = query.contains("role=host");
    let conn_id = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("connId="))
        .unwrap_or("anon")
        .to_string();
    let (mut sink, mut ws_stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    {
        let mut st = state.lock().unwrap();
        if is_host {
            st.host = Some(tx);
        } else {
            st.clients.insert(conn_id.clone(), tx);
        }
    }
    let writer = tokio::spawn(async move {
        while let Some(bytes) = rx.recv().await {
            if sink.send(WsMessage::Binary(bytes)).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    while let Some(Ok(message)) = ws_stream.next().await {
        let WsMessage::Binary(bytes) = message else {
            continue; // pings
        };
        let Ok((header, mut payload)) = decode_device_frame(&bytes) else {
            break;
        };
        let st = state.lock().unwrap();
        if is_host {
            let Some(to) = header.to else { continue };
            if let Some(client) = st.clients.get(&to) {
                let stripped = DeviceFrameHeader::new(header.s, header.k);
                let _ = client.send(encode_device_frame(&stripped, &payload).unwrap());
            }
        } else if let Some(host) = &st.host {
            largest.fetch_max(bytes.len(), Ordering::SeqCst);
            if header.k == "dl" && tamper.load(Ordering::SeqCst) && !payload.is_empty() {
                *payload.last_mut().unwrap() ^= 0x01;
            }
            let mut routed = DeviceFrameHeader::new(header.s, header.k);
            routed.from = Some(conn_id.clone());
            let _ = host.send(encode_device_frame(&routed, &payload).unwrap());
        } else if let Some(client) = st.clients.get(&conn_id) {
            let gone = DeviceFrameHeader::new(
                halterio_rpc::device_room::RELAY_KIND,
                halterio_rpc::device_room::RELAY_KIND,
            );
            let error = format!(
                "{{\"error\":\"{}\"}}",
                halterio_rpc::device_room::HOST_OFFLINE
            );
            let _ = client.send(encode_device_frame(&gone, error.as_bytes()).unwrap());
        }
    }
    writer.abort();
}
