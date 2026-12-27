use std::sync::Mutex as StdMutex;

use async_trait::async_trait;
use halterio_remote::client;
use halterio_remote::signing;
use halterio_rpc::{RpcError, RpcReply, RpcService, methods};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// A stand-in engine behind Direct Link.
struct Engine;

#[async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
        if method == methods::WATCH_CHATS {
            let ticks = futures::stream::unfold(0u64, |n| async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Some((json!({ "tick": n }), n + 1))
            });
            return Ok(RpcReply::Stream(futures::StreamExt::boxed(ticks)));
        }
        Ok(RpcReply::Value(json!({ "method": method })))
    }
}

#[derive(Default)]
struct EdgeState {
    devices: Vec<Value>,
    requests: Vec<(String, String, Value)>,
    /// The account lock record, as the edge lists it (P5). The mock stores
    /// what it's given: the engine's own checks are what's under test.
    lock: Option<Value>,
}

/// The edge's directory routes, in memory: `GET`/`POST /account/devices`
/// (checking the proof as the edge does) and revokes.
struct MockEdge {
    url: String,
    state: Arc<StdMutex<EdgeState>>,
}

const USER: &str = "user_1";

impl MockEdge {
    async fn start() -> MockEdge {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(StdMutex::new(EdgeState::default()));
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state = shared.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
                    let mut lines = head.lines();
                    let mut first = lines.next().unwrap_or("").split_whitespace();
                    let method = first.next().unwrap_or("").to_string();
                    let target = first.next().unwrap_or("").to_string();
                    let length = lines
                        .filter_map(|l| l.split_once(':'))
                        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while raw.len() < header_end + length {
                        let Ok(n) = stream.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                    }
                    let body: Value =
                        serde_json::from_slice(&raw[header_end..]).unwrap_or(Value::Null);
                    let (status, reply) = route(&mut state.lock().unwrap(), &method, &target, body);
                    let reply = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        MockEdge { url, state }
    }

    fn requests(&self, method: &str, path: &str) -> Vec<Value> {
        self.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|(m, p, _)| m == method && p == path)
            .map(|(_, _, b)| b.clone())
            .collect()
    }

    fn put(&self, device: Value) {
        let mut state = self.state.lock().unwrap();
        let id = device["deviceId"].clone();
        state.devices.retain(|d| d["deviceId"] != id);
        state.devices.push(device);
    }

    fn remove(&self, id: &str) {
        self.state
            .lock()
            .unwrap()
            .devices
            .retain(|d| d["deviceId"] != id);
    }
}

fn route(state: &mut EdgeState, method: &str, target: &str, body: Value) -> (u16, Value) {
    state
        .requests
        .push((method.into(), target.into(), body.clone()));
    match (method, target) {
        ("GET", "/account/devices") => {
            let mut listing = json!({ "userId": USER, "devices": state.devices });
            if let Some(lock) = &state.lock {
                listing["lock"] = lock.clone();
            }
            (200, listing)
        }
        ("POST", "/account/lock") => {
            state.lock = Some(body["lock"].clone());
            for item in body["approvals"].as_array().cloned().unwrap_or_default() {
                if let Some(d) = state
                    .devices
                    .iter_mut()
                    .find(|d| d["deviceId"] == item["deviceId"])
                {
                    d["approvedBy"] = item["approval"].clone();
                }
            }
            (200, json!({ "lock": body["lock"], "changed": true }))
        }
        ("POST", path) if path.starts_with("/account/devices/") && path.ends_with("/approve") => {
            let id = path
                .trim_start_matches("/account/devices/")
                .trim_end_matches("/approve");
            match state.devices.iter_mut().find(|d| d["deviceId"] == id) {
                Some(d) => {
                    d["approvedBy"] = body["approval"].clone();
                    (200, json!({ "device": d, "changed": true }))
                }
                None => (
                    404,
                    json!({ "error": "unknown_device", "message": "No such device on this account." }),
                ),
            }
        }
        ("POST", "/account/devices") => {
            let key = |field: &str| {
                URL_SAFE_NO_PAD
                    .decode(body[field].as_str().unwrap_or(""))
                    .unwrap_or_default()
            };
            let message = directory_proof_message(
                USER,
                body["deviceId"].as_str().unwrap_or(""),
                body["kind"].as_str().unwrap_or(""),
                &key("publicKey"),
                &key("signingKey"),
            );
            if !signing::verify(&key("signingKey"), message.as_bytes(), &key("proof")) {
                return (400, json!({ "error": "bad_proof" }));
            }
            let mut device = body.clone();
            device.as_object_mut().unwrap().remove("proof");
            let id = device["deviceId"].clone();
            state.devices.retain(|d| d["deviceId"] != id);
            state.devices.push(device.clone());
            (200, json!({ "device": device, "changed": true }))
        }
        ("POST", path) if path.starts_with("/account/devices/") && path.ends_with("/revoke") => {
            let id = path
                .trim_start_matches("/account/devices/")
                .trim_end_matches("/revoke");
            match state.devices.iter_mut().find(|d| d["deviceId"] == id) {
                Some(d) => {
                    d["revokedAt"] = json!(1);
                    d["revokedBy"] = body["by"].clone();
                    if body["by"] == id && body["sig"].is_string() {
                        d["selfRevoked"] = json!(true);
                    }
                    (200, json!({ "device": d, "changed": true }))
                }
                None => (404, json!({ "error": "unknown_device" })),
            }
        }
        _ => (404, json!({ "error": "not_found" })),
    }
}

fn phone_entry(phone: &Identity) -> Value {
    json!({
        "deviceId": "pixel-9",
        "kind": "phone",
        "name": "Pixel 9",
        "platform": "android",
        "publicKey": URL_SAFE_NO_PAD.encode(phone.public_key()),
        "signingKey": URL_SAFE_NO_PAD.encode(phone.signing().public_key()),
        "addresses": [],
    })
}

struct Rig {
    edge: MockEdge,
    remote: Arc<RemoteAccess>,
    directory: Arc<AccountDevices>,
    _dir: tempfile::TempDir,
}

async fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let edge = MockEdge::start().await;
    let remote = RemoteAccess::new(dir.path(), "mac-1");
    remote.attach(Arc::new(Engine)).await;
    let peers = RemotePeers::new(dir.path(), "mac-1");
    let directory = AccountDevices::new(
        &edge.url,
        Arc::new(halterio_rpc::StaticToken("token".into())),
        Me {
            device_id: "mac-1".into(),
            name: "Studio Mac".into(),
            platform: "macos".into(),
        },
        dir.path(),
        remote.clone(),
        peers,
    )
    .unwrap();
    Rig {
        edge,
        remote,
        directory,
        _dir: dir,
    }
}

async fn paired_devices(remote: &RemoteAccess) -> Vec<Value> {
    let RpcReply::Value(reply) = remote
        .dispatch(methods::LIST_PAIRED_DEVICES, json!({}))
        .await
        .unwrap()
    else {
        panic!("a value")
    };
    reply["devices"].as_array().unwrap().clone()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test(flavor = "multi_thread")]
async fn publishes_this_computer_once_and_mirrors_the_others() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));

    rig.directory.sync().await.unwrap();
    let posts = rig.edge.requests("POST", "/account/devices");
    assert_eq!(posts.len(), 1, "published with a proof the edge accepts");
    let own = Identity::load_or_create(rig._dir.path()).unwrap();
    assert_eq!(posts[0]["deviceId"], "mac-1");
    assert_eq!(posts[0]["kind"], "computer");
    assert_eq!(
        posts[0]["publicKey"],
        URL_SAFE_NO_PAD.encode(own.public_key())
    );
    assert_eq!(posts[0]["addresses"], json!([]));

    let devices = paired_devices(&rig.remote).await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["id"], "pixel-9");
    assert_eq!(devices[0]["origin"], "account");
    assert_eq!(devices[0]["kind"], "phone");
    assert_eq!(
        devices[0]["scopes"],
        json!(["observe", "drive", "review", "cloud"])
    );

    // Unchanged: nothing is sent again.
    rig.directory.sync().await.unwrap();
    assert_eq!(rig.edge.requests("POST", "/account/devices").len(), 1);

    // The local copy holds the directory for the next start.
    let saved = load_local_copy(rig._dir.path()).unwrap();
    assert_eq!(saved.len(), 2);
}

/// A browser (the web app) mirrors with a browser's scopes: no terminals,
/// no Cloud. An entry of a kind this engine doesn't know is skipped, and the
/// rest of the directory still mirrors.
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_mirrors_with_its_scopes_and_unknown_kinds_are_skipped() {
    let rig = rig().await;
    let browser = Identity::generate().unwrap();
    let mut entry = phone_entry(&browser);
    entry["deviceId"] = "browser-0123456789abcdef".into();
    entry["kind"] = "browser".into();
    entry["name"] = "Chrome on macOS".into();
    entry["platform"] = "web".into();
    rig.edge.put(entry);
    let future = Identity::generate().unwrap();
    let mut unknown = phone_entry(&future);
    unknown["deviceId"] = "watch-1".into();
    unknown["kind"] = "watch".into();
    rig.edge.put(unknown);

    rig.directory.sync().await.unwrap();
    let devices = paired_devices(&rig.remote).await;
    assert_eq!(devices.len(), 1, "{devices:?}");
    assert_eq!(devices[0]["id"], "browser-0123456789abcdef");
    assert_eq!(devices[0]["kind"], "browser");
    assert_eq!(
        devices[0]["scopes"],
        json!(["observe", "drive", "review", "workspace"])
    );
}

/// A signed-in phone on the same network resumes Direct Link with its account
/// key and no QR code; when it leaves the directory its session closes.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_phone_resumes_without_a_qr_code() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    let port = free_port();
    rig.remote
        .dispatch(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": port }),
        )
        .await
        .unwrap();
    rig.directory.sync().await.unwrap();

    // Its entry now says where Direct Link listens; that's what the phone dials.
    let listed = rig.directory.devices();
    let own = listed.iter().find(|d| d.device_id == "mac-1").unwrap();
    let address = format!("127.0.0.1:{port}");
    assert_eq!(own.addresses, [address.clone()]);
    let host_key = own.key().unwrap();

    let mut link = client::resume(&address, &phone, &host_key).await.unwrap();
    let reply = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(reply, json!({ "method": methods::LOCAL_DEVICE }));
    let denied = link
        .client()
        .call(methods::READ_WORKSPACE_FILE, json!({}))
        .await
        .unwrap_err();
    assert!(denied.to_string().contains("workspace"), "{denied}");

    rig.edge.remove("pixel-9");
    rig.directory.sync().await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(2), link.ended())
        .await
        .expect("the session closes");
    assert!(matches!(end, halterio_remote::LinkEnd::Revoked), "{end:?}");
    assert!(client::resume(&address, &phone, &host_key).await.is_err());
    rig.remote.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_an_account_device_here_revokes_it_in_the_directory() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    rig.remote
        .dispatch(
            methods::REVOKE_PAIRED_DEVICE,
            json!({ "deviceId": "pixel-9" }),
        )
        .await
        .unwrap();
    let revokes = rig.edge.requests("POST", "/account/devices/pixel-9/revoke");
    assert_eq!(revokes.len(), 1);
    assert_eq!(revokes[0]["by"], "mac-1");
    assert_eq!(revokes[0]["admission"], 1);
    // Signed by this computer, for this account, this device and admission.
    let own = Identity::load_or_create(rig._dir.path()).unwrap();
    assert!(halterio_remote::account_lock::verify_b64(
        &URL_SAFE_NO_PAD.encode(own.signing().public_key()),
        &halterio_remote::revocation_message(USER, "pixel-9", 1, "mac-1"),
        revokes[0]["sig"].as_str().unwrap(),
    ));
    let devices = paired_devices(&rig.remote).await;
    assert_eq!(devices[0]["revoked"], true);
    // A later read keeps it revoked.
    rig.directory.sync().await.unwrap();
    assert_eq!(paired_devices(&rig.remote).await[0]["revoked"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn scope_edits_survive_directory_refreshes() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    rig.remote
        .dispatch(
            methods::UPDATE_PAIRED_DEVICE,
            json!({ "deviceId": "pixel-9", "scopes": ["observe"] }),
        )
        .await
        .unwrap();
    let mut renamed = phone_entry(&phone);
    renamed["name"] = json!("Work phone");
    rig.edge.put(renamed);
    rig.directory.sync().await.unwrap();
    let devices = paired_devices(&rig.remote).await;
    assert_eq!(devices[0]["scopes"], json!(["observe"]));
    assert_eq!(devices[0]["name"], "Work phone");
}

/// D-02: a paired host that names an account device's id with another key is
/// cut off, and pairing one is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_host_cant_shadow_an_account_device() {
    let dir = tempfile::tempdir().unwrap();
    let mut hosts = halterio_remote::PairedHosts::load(dir.path()).unwrap();
    hosts
        .add(
            halterio_remote::PairedHost {
                device_id: "laptop-c".into(),
                name: "Laptop".into(),
                host_key: [1; KEY_LEN],
                addrs: vec!["10.0.0.3:28655".into()],
                scopes: halterio_remote::Scopes::computer(),
            },
            1,
        )
        .unwrap();
    drop(hosts);
    let peers = RemotePeers::new(dir.path(), "mac-1");
    assert!(peers.is_host("laptop-c"));
    // The account's laptop C has another key: the paired one is an impostor.
    peers.set_account_devices(HashMap::from([("laptop-c".to_string(), [2; KEY_LEN])]));
    assert!(!peers.is_host("laptop-c"));
    assert!(!peers.reaches("laptop-c"));
    // The same key is the same computer, paired and signed in.
    peers.set_account_devices(HashMap::from([("laptop-c".to_string(), [1; KEY_LEN])]));
    assert!(peers.is_host("laptop-c"));
}

// ── account lock (P5) ───────────────────────────────────────────────────

use halterio_remote::account_lock::{LockRecord as Record, sign_approval};

/// `id`'s entry, as the edge lists it.
fn entry_of(rig: &Rig, id: &str) -> DirectoryDevice {
    serde_json::from_value(
        rig.edge
            .state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d["deviceId"] == id)
            .unwrap()
            .clone(),
    )
    .unwrap()
}

fn ids(devices: &[Value]) -> Vec<String> {
    let mut ids: Vec<String> = devices
        .iter()
        .filter(|d| d["revoked"] != true)
        .map(|d| d["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

async fn change(rig: &Rig, change: Value) -> Value {
    let RpcReply::Value(reply) = rig
        .remote
        .dispatch(methods::CHANGE_ACCOUNT_LOCK, change)
        .await
        .unwrap()
    else {
        panic!("a value")
    };
    reply
}

/// The engine turns the lock on: it's the root, the phone listed now stays
/// approved, and a device the edge adds afterwards doesn't mirror until this
/// computer approves it.
#[tokio::test(flavor = "multi_thread")]
async fn while_locked_a_host_mirrors_approved_entries_only() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();

    let on = change(&rig, json!({ "action": "enable" })).await;
    let code = on["recoveryCode"].as_str().unwrap();
    assert!(
        halterio_remote::RecoveryCode::parse(code).is_some(),
        "{code}"
    );
    assert_eq!(on["status"]["enabled"], true);
    assert_eq!(on["status"]["approved"], true);
    assert_eq!(on["status"]["hasRecoveryCode"], true);
    assert_eq!(on["status"]["devices"], 2);
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["pixel-9"]);

    // The edge (or a token holder) adds a device: listed, not trusted.
    let intruder = Identity::generate().unwrap();
    let mut extra = phone_entry(&intruder);
    extra["deviceId"] = "intruder".into();
    extra["name"] = "iPad".into();
    rig.edge.put(extra);
    rig.directory.sync().await.unwrap();
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["pixel-9"]);
    let status = rig.directory.status.borrow().clone();
    assert_eq!(status.pending.len(), 1);
    assert_eq!(status.pending[0].device_id, "intruder");
    assert_eq!(
        status.pending[0].join_code,
        entry_of(&rig, "intruder").chain().join_code()
    );
    // An approval the edge makes up doesn't count either.
    let mut forged = rig.edge.state.lock().unwrap().devices.clone();
    for d in &mut forged {
        if d["deviceId"] == "intruder" {
            d["approvedBy"] = json!({ "deviceId": "mac-1", "generation": 1, "sig": URL_SAFE_NO_PAD.encode([0u8; 64]) });
        }
    }
    rig.edge.state.lock().unwrap().devices = forged;
    rig.directory.sync().await.unwrap();
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["pixel-9"]);

    // Approve it here: now it mirrors.
    let approved = change(&rig, json!({ "action": "approve", "deviceId": "intruder" })).await;
    assert_eq!(approved["status"]["pending"], json!([]));
    assert_eq!(
        ids(&paired_devices(&rig.remote).await),
        ["intruder", "pixel-9"]
    );

    // The pin survives a restart: a new engine on the same data dir still
    // ignores an unapproved entry from the local copy.
    let pin = std::fs::read_to_string(rig._dir.path().join("remote").join(lock::PIN_FILE)).unwrap();
    assert!(pin.contains("\"enabled\": true"), "{pin}");
}

/// A host that saw the lock on keeps it: a forged "lock off", or a directory
/// without the record, changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_forged_lock_off_is_ignored() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    change(&rig, json!({ "action": "enable" })).await;
    let intruder = Identity::generate().unwrap();
    let mut extra = phone_entry(&intruder);
    extra["deviceId"] = "intruder".into();
    rig.edge.put(extra);

    // "Off", signed by the intruder's own key.
    let off = Record::signed(
        USER,
        false,
        1,
        2,
        "mac-1",
        None,
        "intruder",
        intruder.signing(),
    );
    rig.edge.state.lock().unwrap().lock = Some(serde_json::to_value(&off).unwrap());
    rig.directory.sync().await.unwrap();
    let status = rig.directory.status.borrow().clone();
    assert!(status.enabled);
    assert!(status.refused.is_some());
    assert!(!status.off_refused, "nothing suggests resetting the lock");
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["pixel-9"]);

    // "Off" claiming to be this computer's, without its signature.
    let mut unsigned = off.clone();
    unsigned.by = "mac-1".into();
    rig.edge.state.lock().unwrap().lock = Some(serde_json::to_value(&unsigned).unwrap());
    rig.directory.sync().await.unwrap();
    assert!(rig.directory.status.borrow().enabled);

    // No record at all.
    rig.edge.state.lock().unwrap().lock = None;
    rig.directory.sync().await.unwrap();
    assert!(rig.directory.status.borrow().enabled);
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["pixel-9"]);

    // A real "off" from here is taken, and the directory introduces again.
    change(&rig, json!({ "action": "disable" })).await;
    assert!(!rig.directory.status.borrow().enabled);
    assert_eq!(
        ids(&paired_devices(&rig.remote).await),
        ["intruder", "pixel-9"]
    );
}

/// When a device that approved others signs out, this computer approves the
/// ones it trusted again; a device its key signs afterwards stays out. A
/// revoked approver's sessions close at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_signed_out_approver_s_devices_are_approved_again() {
    let rig = rig().await;
    let old = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&old));
    rig.directory.sync().await.unwrap();
    change(&rig, json!({ "action": "enable" })).await;

    // The old phone approves a laptop.
    let laptop = Identity::generate().unwrap();
    let mut entry = phone_entry(&laptop);
    entry["deviceId"] = "laptop".into();
    entry["kind"] = "computer".into();
    rig.edge.put(entry);
    let approval = sign_approval(
        old.signing(),
        USER,
        1,
        "pixel-9",
        &entry_of(&rig, "laptop").chain().subject(),
    );
    rig.edge
        .state
        .lock()
        .unwrap()
        .devices
        .iter_mut()
        .find(|d| d["deviceId"] == "laptop")
        .unwrap()["approvedBy"] = serde_json::to_value(&approval).unwrap();
    rig.directory.sync().await.unwrap();
    assert_eq!(
        ids(&paired_devices(&rig.remote).await),
        ["laptop", "pixel-9"]
    );

    // It signs out, then signs one more device with its old key.
    {
        let mut state = rig.edge.state.lock().unwrap();
        let d = state
            .devices
            .iter_mut()
            .find(|d| d["deviceId"] == "pixel-9")
            .unwrap();
        d["revokedAt"] = json!(2);
        d["revokedBy"] = json!("pixel-9");
        d["selfRevoked"] = json!(true);
    }
    let later = Identity::generate().unwrap();
    let mut entry = phone_entry(&later);
    entry["deviceId"] = "later".into();
    rig.edge.put(entry);
    let approval = sign_approval(
        old.signing(),
        USER,
        1,
        "pixel-9",
        &entry_of(&rig, "later").chain().subject(),
    );
    rig.edge
        .state
        .lock()
        .unwrap()
        .devices
        .iter_mut()
        .find(|d| d["deviceId"] == "later")
        .unwrap()["approvedBy"] = serde_json::to_value(&approval).unwrap();

    rig.directory.sync().await.unwrap();
    let reapproved = rig.edge.requests("POST", "/account/devices/laptop/approve");
    assert_eq!(reapproved.len(), 1, "the laptop is approved again");
    assert_eq!(reapproved[0]["approval"]["deviceId"], "mac-1");
    assert!(
        rig.edge
            .requests("POST", "/account/devices/later/approve")
            .is_empty()
    );
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["laptop"]);
}

/// Sign-out revokes this computer's own entry with its signature; signing in
/// again is a new admission, which this engine publishes.
#[tokio::test(flavor = "multi_thread")]
async fn sign_out_revokes_this_computer_and_signing_in_again_rejoins() {
    let rig = rig().await;
    rig.directory.sync().await.unwrap();
    rig.remote.revoke_own_entry().await;
    let revokes = rig.edge.requests("POST", "/account/devices/mac-1/revoke");
    assert_eq!(revokes.len(), 1);
    let own = Identity::load_or_create(rig._dir.path()).unwrap();
    assert!(halterio_remote::account_lock::verify_b64(
        &URL_SAFE_NO_PAD.encode(own.signing().public_key()),
        &halterio_remote::revocation_message(USER, "mac-1", 1, "mac-1"),
        revokes[0]["sig"].as_str().unwrap(),
    ));
    assert_eq!(entry_of(&rig, "mac-1").revoked_at, Some(1));
    // The next read publishes again (the edge makes it admission 2).
    rig.directory.sync().await.unwrap();
    assert_eq!(rig.edge.requests("POST", "/account/devices").len(), 2);
    assert_eq!(entry_of(&rig, "mac-1").revoked_at, None);
}

/// A new computer while the lock is on: it waits with its join code, and the
/// recovery code approves it.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_computer_waits_and_the_recovery_code_approves_it() {
    let rig = rig().await;
    // Another device is the root and has a recovery code.
    let root = Identity::generate().unwrap();
    let mut entry = phone_entry(&root);
    entry["deviceId"] = "root".into();
    rig.edge.put(entry);
    let code = halterio_remote::RecoveryCode::generate().unwrap();
    let approval = sign_approval(
        root.signing(),
        USER,
        1,
        "root",
        &entry_of(&rig, "root").chain().subject(),
    );
    rig.edge.state.lock().unwrap().devices[0]["approvedBy"] =
        serde_json::to_value(&approval).unwrap();
    let record = Record::signed(
        USER,
        true,
        1,
        1,
        "root",
        Some(code.public_key()),
        "root",
        root.signing(),
    );
    rig.edge.state.lock().unwrap().lock = Some(serde_json::to_value(&record).unwrap());

    rig.directory.sync().await.unwrap();
    let status = rig.directory.status.borrow().clone();
    assert!(status.enabled && !status.approved);
    assert_eq!(
        status.join_code.as_deref(),
        Some(entry_of(&rig, "mac-1").chain().join_code().as_str())
    );
    // Not approved: it can't approve others or turn the lock off.
    let refused = rig
        .remote
        .dispatch(methods::CHANGE_ACCOUNT_LOCK, json!({ "action": "disable" }))
        .await
        .err()
        .unwrap();
    assert!(refused.to_string().contains("approved"), "{refused}");
    let wrong = rig
        .remote
        .dispatch(
            methods::CHANGE_ACCOUNT_LOCK,
            json!({ "action": "recover", "code": halterio_remote::RecoveryCode::generate().unwrap().display() }),
        )
        .await
        .err()
        .unwrap();
    assert!(wrong.to_string().contains("isn’t right"), "{wrong}");
    let ok = change(
        &rig,
        json!({ "action": "recover", "code": code.display().to_lowercase() }),
    )
    .await;
    assert_eq!(ok["status"]["approved"], true);
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["root"]);
}

/// An approved phone turns the lock off and signs out before this computer
/// reads the account. The computer can't check the record any more and keeps
/// the lock, says so, and lets go of it only when the person resets it here.
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_turned_off_by_a_device_that_left_is_reset_here() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    change(&rig, json!({ "action": "enable" })).await;
    assert!(!rig.directory.status.borrow().off_refused);

    let off = Record::signed(USER, false, 1, 2, "mac-1", None, "pixel-9", phone.signing());
    {
        let mut state = rig.edge.state.lock().unwrap();
        state.lock = Some(serde_json::to_value(&off).unwrap());
        let entry = state.devices.iter_mut().find(|d| d["deviceId"] == "pixel-9");
        entry.unwrap()["revokedAt"] = 1_764_892_800_000_i64.into();
    }
    // Signing in on another computer is enough for the account, not here yet.
    let laptop = Identity::generate().unwrap();
    let mut entry = phone_entry(&laptop);
    entry["deviceId"] = "laptop".into();
    entry["kind"] = "computer".into();
    rig.edge.put(entry);
    rig.directory.sync().await.unwrap();
    let status = rig.directory.status.borrow().clone();
    assert!(status.enabled && status.off_refused);
    assert!(ids(&paired_devices(&rig.remote).await).is_empty());

    let reset = change(&rig, json!({ "action": "resetHere" })).await;
    assert_eq!(reset["status"]["enabled"], false, "{reset}");
    assert!(reset["status"]["offRefused"].is_null(), "{reset}");
    assert!(reset["status"]["refused"].is_null(), "{reset}");
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["laptop"]);
}

/// EC-2: with the lock off, a token holder publishes a device and turns the
/// lock on with itself as root. This computer knew the account before, so
/// it doesn't pin that: it keeps the lock off and asks. Accepting it here
/// pins it; "Reset account lock on this computer" forgets it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_turned_on_by_an_unknown_device_waits_for_the_person() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    let status = rig.directory.status.borrow().clone();
    assert!(!status.enabled);
    // Turning it on would approve the phone: Settings names it.
    assert_eq!(status.listed.len(), 1);
    assert_eq!(status.listed[0].name, "Pixel 9");

    let intruder = Identity::generate().unwrap();
    let mut entry = phone_entry(&intruder);
    entry["deviceId"] = "intruder".into();
    entry["kind"] = "computer".into();
    entry["name"] = "Mac mini".into();
    rig.edge.put(entry);
    let approval = sign_approval(
        intruder.signing(),
        USER,
        1,
        "intruder",
        &entry_of(&rig, "intruder").chain().subject(),
    );
    rig.edge
        .state
        .lock()
        .unwrap()
        .devices
        .iter_mut()
        .find(|d| d["deviceId"] == "intruder")
        .unwrap()["approvedBy"] = serde_json::to_value(&approval).unwrap();
    let takeover = Record::signed(
        USER,
        true,
        1,
        1,
        "intruder",
        None,
        "intruder",
        intruder.signing(),
    );
    rig.edge.state.lock().unwrap().lock = Some(serde_json::to_value(&takeover).unwrap());
    rig.directory.sync().await.unwrap();

    let status = rig.directory.status.borrow().clone();
    assert!(!status.enabled, "not pinned");
    assert_eq!(status.refused, None);
    let confirm = status.confirm.clone().expect("the person is asked");
    assert_eq!(confirm.by.name, "Mac mini");
    assert_eq!(confirm.approves, ["Mac mini"]);
    // Nobody is locked out: the phone still mirrors.
    assert_eq!(
        ids(&paired_devices(&rig.remote).await),
        ["intruder", "pixel-9"]
    );
    // A stale confirmation is refused.
    let stale = rig
        .remote
        .dispatch(
            methods::CHANGE_ACCOUNT_LOCK,
            json!({ "action": "confirmLock", "sig": URL_SAFE_NO_PAD.encode([0u8; 64]) }),
        )
        .await
        .err()
        .unwrap();
    assert!(stale.to_string().contains("changed"), "{stale}");

    // The person accepts it here: pinned.
    let accepted = change(&rig, json!({ "action": "confirmLock", "sig": confirm.sig })).await;
    assert_eq!(accepted["status"]["enabled"], true);
    assert_eq!(accepted["status"]["approved"], false);
    assert_eq!(ids(&paired_devices(&rig.remote).await), ["intruder"]);

    // Reset here, without an approved device: the pin is gone, and the
    // account's lock waits for the person again.
    let reset = change(&rig, json!({ "action": "resetHere" })).await;
    assert_eq!(reset["status"]["enabled"], false);
    assert!(reset["status"]["confirm"].is_object(), "{reset}");
    assert_eq!(
        ids(&paired_devices(&rig.remote).await),
        ["intruder", "pixel-9"]
    );
}

/// MB-3: Approve signs the keys whose join code the person compared.
#[tokio::test(flavor = "multi_thread")]
async fn approve_refuses_a_join_code_that_no_longer_matches() {
    let rig = rig().await;
    rig.directory.sync().await.unwrap();
    change(&rig, json!({ "action": "enable" })).await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    let shown = rig.directory.status.borrow().pending[0].join_code.clone();
    let refused = rig
        .remote
        .dispatch(
            methods::CHANGE_ACCOUNT_LOCK,
            json!({ "action": "approve", "deviceId": "pixel-9", "joinCode": "0000-0000-0000-0000" }),
        )
        .await
        .err()
        .unwrap();
    assert!(refused.to_string().contains("keys changed"), "{refused}");
    assert!(
        rig.edge
            .requests("POST", "/account/devices/pixel-9/approve")
            .is_empty()
    );
    let approved = change(
        &rig,
        json!({ "action": "approve", "deviceId": "pixel-9", "joinCode": shown }),
    )
    .await;
    assert_eq!(approved["status"]["pending"], json!([]));
}

/// RC-4: a Cloud computer's entry mirrors with no scopes on a computer that
/// didn't pair it. EC-1: while locked, keys the lock holds back can't pair.
#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_entry_gets_no_scopes_here_and_the_lock_guards_pairing() {
    let rig = rig().await;
    let cloud = Identity::generate().unwrap();
    rig.edge.put(json!({
        "deviceId": "cloud-1",
        "kind": "cloud",
        "name": "Otter",
        "platform": "linux",
        "publicKey": URL_SAFE_NO_PAD.encode(cloud.public_key()),
        "addresses": [],
    }));
    rig.directory.sync().await.unwrap();
    let devices = paired_devices(&rig.remote).await;
    let row = devices.iter().find(|d| d["id"] == "cloud-1").unwrap();
    assert_eq!(row["scopes"], json!([]), "{row}");

    change(&rig, json!({ "action": "enable" })).await;
    let held = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&held));
    rig.directory.sync().await.unwrap();
    let guard = lock_guard(
        &rig.directory.devices(),
        &["cloud-1".to_string()].into(),
        "mac-1",
    );
    assert!(guard.held.contains(held.public_key()));
    assert!(guard.trusted.contains(cloud.public_key()));
}

/// RC-7: which devices are new, and what their banners say.
#[test]
fn new_devices_ring_once_and_never_on_a_first_read() {
    let device = |id: &str, kind: AccountKind, admission: u64| DirectoryDevice {
        device_id: id.into(),
        kind,
        name: "Pixel 9".into(),
        platform: "android".into(),
        public_key: URL_SAFE_NO_PAD.encode([id.len() as u8; 32]),
        signing_key: None,
        addresses: Vec::new(),
        revoked_at: None,
        revoked_by: None,
        self_revoked: false,
        admission,
        approved_by: None,
        added_at: None,
    };
    let mac = device("mac-1", AccountKind::Computer, 1);
    let phone = device("pixel", AccountKind::Phone, 1);
    let cloud = device("cloud", AccountKind::Cloud, 1);
    let now = vec![mac.clone(), phone.clone(), cloud.clone()];
    assert!(new_devices(&[], &now, "mac-1").is_empty());
    let new = new_devices(std::slice::from_ref(&mac), &now, "mac-1");
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].device_id, "pixel");
    assert!(new_devices(&now, &now, "mac-1").is_empty());
    // Signing in again is a new admission: it rings again.
    let again = vec![mac.clone(), device("pixel", AccountKind::Phone, 2)];
    assert_eq!(new_devices(&now, &again, "mac-1").len(), 1);

    // F3-12: fixed text first, the name in quotes.
    let banners = new_device_banners(&new, None, &now);
    assert_eq!(banners[0].0, "New device on your account");
    assert!(
        banners[0]
            .1
            .starts_with("A phone named \u{201c}Pixel 9\u{201d} signed in."),
        "{}",
        banners[0].1
    );
    assert!(!banners[0].1.contains('\''));
    let waiting = new_device_banners(&new, Some(&Default::default()), &now);
    assert_eq!(waiting[0].0, "A device wants to join your account");
    assert!(waiting[0].1.contains(&phone.chain().join_code()));
    let many: Vec<&DirectoryDevice> = vec![&phone, &phone, &phone, &phone];
    assert_eq!(new_device_banners(&many, None, &now).len(), 1);
    // A name another device has too is flagged ("Pixel 9" is the mac's
    // name in this fixture as well).
    assert!(banners[0].1.contains("Another of your devices has the same name."));
    let mut lone = phone.clone();
    lone.name = "Pixel 10".into();
    let lone_banners = new_device_banners(&[&lone], None, std::slice::from_ref(&lone));
    assert!(!lone_banners[0].1.contains("same name"));
}

/// F3-12: removals ring too, and so does this computer's own removal.
#[test]
fn removals_ring_and_this_computer_s_removal_says_what_happens_next() {
    let device = |id: &str, name: &str, revoked_by: Option<&str>, self_revoked: bool| {
        DirectoryDevice {
            device_id: id.into(),
            kind: AccountKind::Phone,
            name: name.into(),
            platform: "ios".into(),
            public_key: URL_SAFE_NO_PAD.encode([id.len() as u8; 32]),
            signing_key: None,
            addresses: Vec::new(),
            revoked_at: revoked_by.map(|_| 1),
            revoked_by: revoked_by.map(str::to_string),
            self_revoked,
            admission: 1,
            approved_by: None,
            added_at: None,
        }
    };
    let before = vec![
        device("mac-1", "Studio Mac", None, false),
        device("pixel", "Pixel 9", None, false),
        device("ipad", "iPad", None, false),
    ];
    let now = vec![
        device("mac-1", "Studio Mac", None, false),
        device("pixel", "Pixel 9", Some("intruder"), false),
        device("ipad", "iPad", Some("ipad"), true),
        device("intruder", "Mac mini", None, false),
    ];
    let removed = removed_devices(&before, &now, "mac-1");
    assert_eq!(removed.len(), 1, "a sign-out isn't a removal");
    let banners = removed_device_banners(&removed, &now);
    assert_eq!(banners[0].0, "A device was removed from your account");
    assert!(
        banners[0].1.starts_with(
            "A phone named \u{201c}Pixel 9\u{201d} was removed by \u{201c}Mac mini\u{201d}."
        ),
        "{}",
        banners[0].1
    );
    let (title, body) = this_computer_removed_banner(Some(&now[3]));
    assert_eq!(title, "This computer was removed from your account");
    assert!(
        body.starts_with("Removed by \u{201c}Mac mini\u{201d}. Your other devices no longer reach it."),
        "{body}"
    );
    let (_, body) = this_computer_removed_banner(None);
    assert!(body.starts_with("Removed. Your other devices no longer reach it."));
}

/// F3-12: a loop of new devices rings a few banners an hour, then one summary.
#[test]
fn device_banners_are_throttled_to_a_few_an_hour() {
    let mut budget = BannerBudget::default();
    let t0 = Instant::now();
    let banner = |n: usize| (format!("t{n}"), String::new());
    let first = budget.take((0..2).map(banner).collect(), t0);
    assert_eq!(first.len(), 2);
    let next = budget.take((2..6).map(banner).collect(), t0 + Duration::from_secs(60));
    assert_eq!(next.len(), 2, "one more, then the summary");
    assert_eq!(next[0].0, "t2");
    assert!(next[1].0.starts_with("More changes"));
    let quiet = budget.take(vec![banner(7)], t0 + Duration::from_secs(120));
    assert!(quiet.is_empty(), "the summary rang once this hour");
    let later = budget.take(vec![banner(8)], t0 + Duration::from_secs(3700));
    assert_eq!(later, [banner(8)]);
}

/// Removing is final: another device removed this computer, and it never
/// publishes itself again, lock off or on (a stolen computer's keys stay
/// out).
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_removed_by_another_device_stays_removed() {
    let rig = rig().await;
    rig.directory.sync().await.unwrap();
    assert_eq!(rig.edge.requests("POST", "/account/devices").len(), 1);
    let mut own = rig.edge.state.lock().unwrap().devices[0].clone();
    own["revokedAt"] = json!(5);
    own["revokedBy"] = json!("intruder");
    rig.edge.put(own);
    rig.directory.sync().await.unwrap();
    rig.directory.sync().await.unwrap();
    assert_eq!(rig.edge.requests("POST", "/account/devices").len(), 1);
    assert!(entry_of(&rig, "mac-1").revoked_at.is_some());
}

/// F3-9: the guard holds from engine start, from the saved pin and copy.
#[tokio::test(flavor = "multi_thread")]
async fn the_lock_guard_holds_from_engine_start() {
    let rig = rig().await;
    let phone = Identity::generate().unwrap();
    rig.edge.put(phone_entry(&phone));
    rig.directory.sync().await.unwrap();
    change(&rig, json!({ "action": "enable" })).await;
    let held = Identity::generate().unwrap();
    let mut entry = phone_entry(&held);
    entry["deviceId"] = "held".into();
    rig.edge.put(entry);
    rig.directory.sync().await.unwrap();

    // A restart: a fresh RemoteAccess, and the edge doesn't answer.
    let remote = RemoteAccess::new(rig._dir.path(), "mac-1");
    assert_eq!(remote.lock_guard().await, None);
    let _restarted = AccountDevices::new(
        "http://127.0.0.1:9",
        Arc::new(halterio_rpc::StaticToken("token".into())),
        Me {
            device_id: "mac-1".into(),
            name: "Studio Mac".into(),
            platform: "macos".into(),
        },
        rig._dir.path(),
        remote.clone(),
        RemotePeers::new(rig._dir.path(), "mac-1"),
    )
    .unwrap();
    let guard = remote.lock_guard().await.expect("a guard before any read");
    assert!(guard.trusted.contains(phone.public_key()));
    assert!(guard.held.contains(held.public_key()));
}

/// F3-6: a Cloud computer (mirror-only) vouches for a lock turned on by the
/// computer paired with it by code with `admin`.
#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_computer_takes_the_lock_its_controller_turned_on() {
    for paired in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let edge = MockEdge::start().await;
        let remote = RemoteAccess::new(dir.path(), "cloud-1");
        let mac = Identity::generate().unwrap();
        let laptop = Identity::generate().unwrap();
        if paired {
            let mut store = halterio_remote::PairedDevices::load(dir.path()).unwrap();
            store
                .add(
                    halterio_remote::store::NewDevice {
                        name: "Studio Mac".into(),
                        platform: "macos".into(),
                        public_key: *mac.public_key(),
                        scopes: halterio_remote::Scopes::phone()
                            .with(halterio_remote::Scope::Admin),
                    },
                    1,
                )
                .unwrap();
        }
        let directory = AccountDevices::mirror_only(
            &edge.url,
            Arc::new(halterio_rpc::StaticToken("token".into())),
            Me {
                device_id: "cloud-1".into(),
                name: "Cloud".into(),
                platform: "linux".into(),
            },
            dir.path(),
            remote.clone(),
            RemotePeers::new(dir.path(), "cloud-1"),
            DirectoryKeys::default(),
        )
        .unwrap();
        // The box first read the account when only the laptop was listed.
        let mut laptop_entry = phone_entry(&laptop);
        laptop_entry["deviceId"] = "laptop".into();
        laptop_entry["kind"] = "computer".into();
        edge.put(laptop_entry);
        directory.sync().await.unwrap();
        let mut mac_entry = phone_entry(&mac);
        mac_entry["deviceId"] = "mac-1".into();
        mac_entry["kind"] = "computer".into();
        edge.put(mac_entry);
        let subject = ChainEntry {
            device_id: "mac-1".into(),
            kind: "computer".into(),
            public_key: URL_SAFE_NO_PAD.encode(mac.public_key()),
            signing_key: Some(URL_SAFE_NO_PAD.encode(mac.signing().public_key())),
            admission: 1,
            approved_by: None,
            revoked: false,
        };
        let approval = sign_approval(mac.signing(), USER, 1, "mac-1", &subject.subject());
        edge.state
            .lock()
            .unwrap()
            .devices
            .iter_mut()
            .find(|d| d["deviceId"] == "mac-1")
            .unwrap()["approvedBy"] = serde_json::to_value(&approval).unwrap();
        let on = Record::signed(USER, true, 1, 1, "mac-1", None, "mac-1", mac.signing());
        edge.state.lock().unwrap().lock = Some(serde_json::to_value(&on).unwrap());
        directory.sync().await.unwrap();
        assert_eq!(directory.status.borrow().enabled, paired, "paired: {paired}");
    }
}

/// A Cloud computer this computer paired through Cloud, with the key its
/// entry names, is approved on any read while the lock holds it back; one it
/// didn't pair, one with another key, other kinds and approved ones aren't.
#[test]
fn a_paired_cloud_computer_is_approved_on_any_read() {
    let device = |id: &str, kind: AccountKind, key: u8| DirectoryDevice {
        device_id: id.into(),
        kind,
        name: "Cloud computer".into(),
        platform: "linux".into(),
        public_key: URL_SAFE_NO_PAD.encode([key; 32]),
        signing_key: None,
        addresses: Vec::new(),
        revoked_at: None,
        revoked_by: None,
        self_revoked: false,
        admission: 1,
        approved_by: None,
        added_at: None,
    };
    let devices = vec![
        device("cloud-paired", AccountKind::Cloud, 1),
        device("cloud-other-key", AccountKind::Cloud, 2),
        device("cloud-unpaired", AccountKind::Cloud, 3),
        device("cloud-approved", AccountKind::Cloud, 4),
        device("pixel", AccountKind::Phone, 5),
        DirectoryDevice {
            revoked_at: Some(1),
            ..device("cloud-revoked", AccountKind::Cloud, 6)
        },
    ];
    let approved: std::collections::BTreeSet<String> = ["cloud-approved".to_string()].into();
    let paired = |id: &str| match id {
        "cloud-paired" => Some([1; 32]),
        "cloud-other-key" => Some([9; 32]),
        "cloud-approved" => Some([4; 32]),
        "pixel" => Some([5; 32]),
        "cloud-revoked" => Some([6; 32]),
        _ => None,
    };
    let found = lock::paired_cloud_computers(&devices, &approved, paired);
    let ids: Vec<_> = found.iter().map(|e| e.device_id.as_str()).collect();
    assert_eq!(ids, ["cloud-paired"]);
}
