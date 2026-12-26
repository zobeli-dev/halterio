//! A Cloud computer on the one connection model
//! (docs/design/one-connection-model.md §8, `cloud_computer_link.rs`): it
//! mirrors the account directory read only, account devices reach it
//! through the relay with Direct Link and their own keys under their kind's
//! scopes, it serves no plaintext there, and a device the directory revokes
//! loses its session.

#[path = "support/device_room.rs"]
mod device_room;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use halterio_engine::cloud_computer_link::LinkConfig;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_remote::Identity;
use halterio_remote::relay::RelayDialer;
use halterio_rpc::{DeviceLink, RpcError, StaticToken, device_room_ws_url, methods};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const BOX: &str = "box-1";

/// The edge's `GET /account/devices`, in memory. Anything else (a publish,
/// a revoke) is recorded and refused.
struct Directory {
    url: String,
    devices: Arc<Mutex<Vec<Value>>>,
    writes: Arc<Mutex<Vec<String>>>,
}

impl Directory {
    async fn start(devices: Vec<Value>) -> Directory {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let devices = Arc::new(Mutex::new(devices));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let (list, log) = (devices.clone(), writes.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (list, log) = (list.clone(), log.clone());
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&raw).to_string();
                    let line = head.lines().next().unwrap_or_default().to_string();
                    let authorized = head
                        .to_ascii_lowercase()
                        .contains("authorization: bearer link-token");
                    let (status, body) = if !authorized {
                        (401, json!({ "error": "unauthenticated" }))
                    } else if line.starts_with("GET /account/devices ") {
                        let devices = list.lock().unwrap().clone();
                        (200, json!({ "userId": "user_1", "devices": devices }))
                    } else {
                        log.lock().unwrap().push(line);
                        (403, json!({ "error": "forbidden" }))
                    };
                    let body = body.to_string();
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        Directory {
            url,
            devices,
            writes,
        }
    }
}

fn entry(id: &str, kind: &str, key: &[u8; 32]) -> Value {
    json!({
        "deviceId": id,
        "kind": kind,
        "name": id,
        "platform": "test",
        "publicKey": URL_SAFE_NO_PAD.encode(key),
        "addresses": [],
    })
}

/// Until `ready` holds, or fail after 15 s.
async fn eventually<F: std::future::Future<Output = bool>>(
    what: &str,
    mut ready: impl FnMut() -> F,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !ready().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn paired_ids(core: &EngineCore) -> Vec<(String, bool)> {
    let reply = core
        .remote
        .dispatch(methods::LIST_PAIRED_DEVICES, json!({}))
        .await
        .unwrap();
    let halterio_rpc::RpcReply::Value(value) = reply else {
        panic!("not a value");
    };
    value["devices"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|d| {
            let d = if d.get("device").is_some() {
                &d["device"]
            } else {
                d
            };
            (
                d["id"].as_str().unwrap_or_default().to_string(),
                d["revoked"].as_bool().unwrap_or(false),
            )
        })
        .collect()
}

/// The Cloud computer's engine, its listener off (the relay doesn't need
/// it), linked to `directory` and `relay` as its vault identity would link
/// it to the edge.
async fn cloud_computer(
    dir: &std::path::Path,
    directory: &Directory,
    relay: &device_room::FakeDeviceRoom,
) -> EngineCore {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("device-id"), BOX).unwrap();
    let core =
        EngineCore::assemble(dir, Arc::new(HarnessRegistry::new()), HarnessId::Mock, None).unwrap();
    core.start_remote_access().await;
    core.cloud_link
        .start(LinkConfig {
            directory_url: directory.url.clone(),
            relay_url: relay.url.clone(),
            token: Arc::new(StaticToken("link-token".into())),
            refresh_every: Duration::from_secs(3600),
        })
        .await;
    eventually("the Cloud computer hosts its relay room", || async {
        relay.host_connected()
    })
    .await;
    core
}

async fn dial(relay: &str, dialer: &RelayDialer, conn: &str) -> Result<DeviceLink, RpcError> {
    let url = device_room_ws_url(relay, BOX, "client", Some(conn), "user_1");
    DeviceLink::connect_dl(&url, BOX, dialer).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_phone_reaches_a_cloud_computer_over_dl_with_its_scopes_until_revoked() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let box_dir = dirs.path().join("box");
    // The computer's identity first: the directory lists its key (the edge
    // pinned it at the first pairing).
    let box_key = *Identity::load_or_create(&box_dir).unwrap().public_key();
    let phone = Identity::generate().unwrap();
    let phone_key = *phone.public_key();
    let directory = Directory::start(vec![
        entry(BOX, "cloud", &box_key),
        entry("phone-1", "phone", &phone_key),
    ])
    .await;
    let core = cloud_computer(&box_dir, &directory, &relay).await;
    eventually("the phone is mirrored", || async {
        paired_ids(&core).await.contains(&("phone-1".into(), false))
    })
    .await;
    // Its own entry isn't a device of its own.
    assert!(!paired_ids(&core).await.iter().any(|(id, _)| id == BOX));

    let dialer = RelayDialer::new(phone, Arc::new(move |_: &str| Some(box_key)));
    let link = dial(&relay.url, &dialer, "conn-phone").await.unwrap();
    assert!(link.is_end_to_end());
    let client = link.client();
    let harnesses = client
        .call(methods::LIST_HARNESSES, json!({}))
        .await
        .unwrap();
    assert!(harnesses.is_array(), "{harnesses}");
    // A phone's scopes: no terminal here unless granted.
    let err = client
        .call(methods::OPEN_TERMINAL, json!({ "cwd": "/" }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("terminal scope"), "{err}");

    // No plaintext through the relay: a token holder (or the edge) reaches
    // nothing here.
    let url = device_room_ws_url(&relay.url, BOX, "client", Some("conn-plain"), "user_1");
    let plain = DeviceLink::connect(&url).await.unwrap();
    let refused = plain
        .client()
        .call(methods::LIST_HARNESSES, json!({}))
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Direct Link only"),
        "{refused}"
    );

    // A stranger's key, not in the directory, gets no session.
    let stranger = RelayDialer::new(
        Identity::generate().unwrap(),
        Arc::new(move |_: &str| Some(box_key)),
    );
    assert!(dial(&relay.url, &stranger, "conn-x").await.is_err());

    // The phone is removed from the account: on the next read (the edge's
    // nudge) its live session closes and it can't come back.
    {
        let mut devices = directory.devices.lock().unwrap();
        devices[1]["revokedAt"] = json!(1_800_000_000_000_i64);
    }
    core.cloud_link.refresh();
    let mut closed = link.closed();
    tokio::time::timeout(Duration::from_secs(10), closed.wait_for(Option::is_some))
        .await
        .expect("the revoked phone's session closes")
        .unwrap();
    assert!(paired_ids(&core).await.contains(&("phone-1".into(), true)));
    assert!(dial(&relay.url, &dialer, "conn-again").await.is_err());

    // Mirror only: it never wrote to the directory.
    assert!(
        directory.writes.lock().unwrap().is_empty(),
        "{:?}",
        directory.writes.lock().unwrap()
    );
}
