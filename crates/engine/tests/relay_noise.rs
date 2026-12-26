//! Direct Link through the account relay between two engines
//! (docs/design/one-connection-model.md §5.1, P2): `dl` frames over an
//! in-memory device room, Noise end to end, the host's scopes per device.

#[path = "support/device_room.rs"]
mod device_room;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::{Device, HarnessId};
use halterio_remote::relay::RelayDialer;
use halterio_remote::{AccountEntry, AccountKind, Identity};
use halterio_rpc::{
    DeviceLink, LinkCache, LinkCacheConfig, RpcError, StaticToken, device_room_ws_url, methods,
};
use serde_json::json;

fn assemble(dir: &std::path::Path, device_id: &str) -> EngineCore {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("device-id"), device_id).unwrap();
    EngineCore::assemble(dir, Arc::new(HarnessRegistry::new()), HarnessId::Mock, None).unwrap()
}

fn entry(id: &str, kind: AccountKind, key: &[u8; 32]) -> AccountEntry {
    AccountEntry {
        id: id.into(),
        kind,
        name: id.into(),
        platform: "test".into(),
        public_key: *key,
        revoked: false,
        admission: 1,
    }
}

fn key_of(core: &EngineCore) -> [u8; 32] {
    *Identity::load_or_create(core.remote.data_dir())
        .unwrap()
        .public_key()
}

/// Dial `device_id`'s relay with Direct Link until its host relay is up.
async fn dial_dl(relay: &str, device_id: &str, dialer: &RelayDialer, conn: &str) -> DeviceLink {
    let url = device_room_ws_url(relay, device_id, "client", Some(conn), "test-user");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        match DeviceLink::connect_dl(&url, device_id, dialer).await {
            Ok(link) => return link,
            Err(err) if tokio::time::Instant::now() < deadline => {
                tracing::debug!(%err, "retrying");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(err) => panic!("Direct Link through the relay: {err}"),
        }
    }
}

/// Computer B, its remote access (the listener) off, mirroring `entries`
/// from the account directory and hosting its relay room.
async fn host_b(
    dir: &std::path::Path,
    relay: &device_room::FakeDeviceRoom,
    entries: Vec<AccountEntry>,
) -> (EngineCore, halterio_rpc::HostRelay) {
    let core = assemble(dir, "device-b");
    core.start_remote_access().await;
    core.remote.set_account_devices(entries).await.unwrap();
    let host = core.start_host_relay(&relay.url);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !relay.host_connected() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "host relay never joined"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (core, host)
}

async fn audit(core: &EngineCore) -> Vec<serde_json::Value> {
    let reply = core
        .remote
        .dispatch(methods::LIST_REMOTE_AUDIT, json!({}))
        .await
        .unwrap();
    let halterio_rpc::RpcReply::Value(value) = reply else {
        panic!("not a value");
    };
    value["entries"].as_array().cloned().unwrap_or_default()
}

/// A phone of the account reaches computer B through the relay with Direct
/// Link while B's remote access is off, and gets a phone's scopes there: it
/// can list harnesses but not open a terminal any more (A-03, D-01).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_phone_reaches_a_computer_through_the_relay_with_its_scopes() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let phone = Identity::generate().unwrap();
    let (b, _host) = host_b(
        &dirs.path().join("b"),
        &relay,
        vec![entry("phone-1", AccountKind::Phone, phone.public_key())],
    )
    .await;
    let b_key = key_of(&b);
    let dialer = RelayDialer::new(phone, Arc::new(move |_: &str| Some(b_key)));
    let link = dial_dl(&relay.url, "device-b", &dialer, "conn-phone").await;
    assert!(link.is_end_to_end());
    let client = link.client();
    let harnesses = client
        .call(methods::LIST_HARNESSES, json!({}))
        .await
        .unwrap();
    assert!(harnesses.is_array(), "{harnesses}");
    let err = client
        .call(methods::OPEN_TERMINAL, json!({ "cwd": "/" }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("terminal scope"), "{err}");
    // Local-only surfaces stay local whatever the scopes.
    let err = client
        .call(methods::LIST_REMOTE_AUDIT, json!({}))
        .await
        .unwrap_err();
    assert!(!matches!(err, RpcError::Closed), "{err}");

    let entries = audit(&b).await;
    let terminal = entries
        .iter()
        .find(|e| e["method"] == methods::OPEN_TERMINAL)
        .expect("the refused call is audited");
    assert_eq!(terminal["deviceId"], "phone-1");
    assert_eq!(terminal["outcome"], "denied");
    let connected = entries
        .iter()
        .find(|e| e["event"] == "connected")
        .expect("the session is audited");
    assert_eq!(connected["detail"], "relay");

    // A key the directory doesn't list is refused at the handshake.
    let stranger = RelayDialer::new(
        Identity::generate().unwrap(),
        Arc::new(move |_: &str| Some(b_key)),
    );
    let url = device_room_ws_url(
        &relay.url,
        "device-b",
        "client",
        Some("conn-x"),
        "test-user",
    );
    assert!(
        DeviceLink::connect_dl(&url, "device-b", &stranger)
            .await
            .is_err()
    );
}

/// Engine A's peer links (targetDeviceId forwarding, mesh) dial computer B
/// with Direct Link through the relay when B advertises `relay-noise-v1` and
/// the directory lists B's key; B serves A under A's computer scopes and
/// audits the calls as A's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engines_forward_through_the_relay_over_direct_link() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let a = assemble(&dirs.path().join("a"), "device-a");
    let (b, _host) = host_b(
        &dirs.path().join("b"),
        &relay,
        vec![entry("device-a", AccountKind::Computer, &key_of(&a))],
    )
    .await;
    a.directory_keys()
        .set([("device-b".to_string(), key_of(&b))].into_iter().collect());
    a.workspace.upsert_device_row(&Device {
        id: "device-b".into(),
        name: "B".into(),
        platform: "macos".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities: vec![halterio_proto::capabilities::RELAY_NOISE_V1.into()],
    });
    let mut config =
        LinkCacheConfig::new(relay.url.clone(), Arc::new(StaticToken("test-user".into())));
    config.dl = Some(a.relay_dialer());
    config.probe_timeout = Duration::from_secs(5);
    a.set_links(LinkCache::new(config));

    let client = halterio_rpc::memory_client(a.rpc_service());
    let remote = client
        .call(
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": "device-b" }),
        )
        .await
        .unwrap();
    assert!(remote.is_array(), "{remote}");
    let entries = audit(&b).await;
    assert!(
        entries
            .iter()
            .any(|e| e["deviceId"] == "device-a" && e["method"] == methods::LIST_HARNESSES),
        "B served A over Direct Link: {entries:?}"
    );
}

/// The relay sees only ciphertext: once it flips a byte of a `dl` payload,
/// the session breaks and the call never reaches B's engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_rewrites_a_payload_breaks_the_session() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let phone = Identity::generate().unwrap();
    let (b, _host) = host_b(
        &dirs.path().join("b"),
        &relay,
        vec![entry("phone-1", AccountKind::Phone, phone.public_key())],
    )
    .await;
    let b_key = key_of(&b);
    let dialer = RelayDialer::new(phone, Arc::new(move |_: &str| Some(b_key)));
    let link = dial_dl(&relay.url, "device-b", &dialer, "conn-phone").await;
    let client = link.client();
    client
        .call(methods::LIST_HARNESSES, json!({}))
        .await
        .unwrap();

    relay.tamper.store(true, Ordering::SeqCst);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        client.call(methods::ENGINE_INFO, json!({})),
    )
    .await
    .expect("the call ends");
    assert!(matches!(result, Err(RpcError::Closed)), "{result:?}");
    let mut closed = link.closed();
    tokio::time::timeout(Duration::from_secs(2), closed.wait_for(Option::is_some))
        .await
        .expect("the link closes")
        .unwrap();
    let entries = audit(&b).await;
    assert!(
        !entries.iter().any(|e| e["method"] == methods::ENGINE_INFO),
        "the rewritten call reached no handler: {entries:?}"
    );
}

/// RC-6 (security audit 2026-12-05): once A has reached B with Direct Link
/// through the relay, an edge that strips B's `relay-noise-v1` and key from
/// what it serves doesn't get A's calls in plaintext: they fail instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_computer_reached_with_direct_link_is_never_dialed_in_plaintext() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let a = assemble(&dirs.path().join("a"), "device-a");
    let (b, _host) = host_b(
        &dirs.path().join("b"),
        &relay,
        vec![entry("device-a", AccountKind::Computer, &key_of(&a))],
    )
    .await;
    let b_row = |capabilities: Vec<String>| Device {
        id: "device-b".into(),
        name: "B".into(),
        platform: "macos".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities,
    };
    let links = |a: &EngineCore| {
        let mut config =
            LinkCacheConfig::new(relay.url.clone(), Arc::new(StaticToken("test-user".into())));
        config.dl = Some(a.relay_dialer());
        config.probe_timeout = Duration::from_secs(5);
        LinkCache::new(config)
    };
    a.directory_keys()
        .set([("device-b".to_string(), key_of(&b))].into_iter().collect());
    a.workspace
        .upsert_device_row(&b_row(vec![halterio_proto::capabilities::RELAY_NOISE_V1.into()]));
    a.set_links(links(&a));
    let client = halterio_rpc::memory_client(a.rpc_service());
    client
        .call(
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": "device-b" }),
        )
        .await
        .unwrap();

    // The edge drops B's capability and key; A dials afresh.
    a.directory_keys().set(Default::default());
    a.workspace.upsert_device_row(&b_row(Vec::new()));
    a.links().unwrap().invalidate("device-b");
    let err = client
        .call(
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": "device-b" }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("fall back to plaintext"), "{err}");
    // The pin is on disk: a restarted engine keeps it.
    let pins = std::fs::read_to_string(dirs.path().join("a/remote/relay-pins.json")).unwrap();
    assert!(pins.contains("device-b"), "{pins}");
}

async fn allow_older(core: &EngineCore, allow: bool) {
    core.remote
        .dispatch(methods::SET_ALLOW_OLDER_APPS, json!({ "allow": allow }))
        .await
        .unwrap();
}

/// P6: whoever holds a token of the account can still join B's relay room,
/// but gets nothing from it in plaintext, unless the person turned "Allow
/// older Halterio apps" on, and only for as long as it's on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_computer_serves_plaintext_only_while_older_apps_are_allowed() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let (b, _host) = host_b(&dirs.path().join("b"), &relay, Vec::new()).await;
    let url = device_room_ws_url(&relay.url, "device-b", "client", Some("old"), "test-user");
    let link = DeviceLink::connect(&url).await.unwrap();
    let client = link.client();
    for method in [
        methods::LIST_HARNESSES,
        methods::ENGINE_INFO,
        methods::OPEN_TERMINAL,
        methods::WATCH_DEVICES,
    ] {
        let err = client.call(method, json!({})).await.unwrap_err().to_string();
        assert!(
            err.contains(halterio_engine::older_apps::PLAINTEXT_REFUSED),
            "{method}: {err}"
        );
    }

    allow_older(&b, true).await;
    assert!(
        client
            .call(methods::LIST_HARNESSES, json!({}))
            .await
            .unwrap()
            .is_array()
    );
    let mut devices = client
        .subscribe(methods::WATCH_DEVICES, json!({}))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), devices.recv())
        .await
        .expect("the stream answers")
        .expect("a first item");

    // Off again: calls are refused, and what it still watched ends.
    allow_older(&b, false).await;
    assert!(
        client
            .call(methods::LIST_HARNESSES, json!({}))
            .await
            .is_err()
    );
    b.workspace.upsert_device_row(&row("device-c", Vec::new()));
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(item) = devices.recv().await {
            assert!(!item.to_string().contains("device-c"), "{item}");
        }
    })
    .await
    .expect("the stream ends");
}

fn row(id: &str, capabilities: Vec<String>) -> Device {
    Device {
        id: id.into(),
        name: id.into(),
        platform: "macos".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities,
    }
}

/// P6: A sends B nothing in plaintext because its row says it's too old, or
/// because its key isn't listed: both come from the edge. With the switch on
/// it does, until the switch goes off again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_computer_sends_plaintext_only_while_older_apps_are_allowed() {
    let relay = device_room::FakeDeviceRoom::start().await;
    let dirs = tempfile::tempdir().unwrap();
    let a = assemble(&dirs.path().join("a"), "device-a");
    let (b, _host) = host_b(&dirs.path().join("b"), &relay, Vec::new()).await;
    allow_older(&b, true).await;
    let mut config =
        LinkCacheConfig::new(relay.url.clone(), Arc::new(StaticToken("test-user".into())));
    config.dl = Some(a.relay_dialer());
    config.probe_timeout = Duration::from_secs(5);
    a.set_links(LinkCache::new(config));
    let client = halterio_rpc::memory_client(a.rpc_service());
    let list = || {
        client.call(
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": "device-b" }),
        )
    };

    // No row for B yet: not known to be old.
    let err = list().await.unwrap_err().to_string();
    assert!(err.contains("key isn’t listed"), "{err}");
    a.workspace.upsert_device_row(&row("device-b", Vec::new()));
    let err = list().await.unwrap_err().to_string();
    assert!(err.contains("update Halterio there"), "{err}");

    allow_older(&a, true).await;
    assert!(list().await.unwrap().is_array());

    // The open plaintext link isn't used once the switch is off.
    allow_older(&a, false).await;
    let err = list().await.unwrap_err().to_string();
    assert!(err.contains("update Halterio there"), "{err}");
}

/// A Cloud session's machine has no Direct Link: the one device still dialed
/// in plaintext with the switch off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_cloud_sessions_machine_may_be_dialed_in_plaintext() {
    let dirs = tempfile::tempdir().unwrap();
    let a = assemble(&dirs.path().join("a"), "device-a");
    let dialer = a.relay_dialer();
    assert!(!dialer.requires_dl("cloud-5f0c"));
    assert!(dialer.requires_dl("device-b"));
    assert!(dialer.requires_dl("my-cloud-5f0c"));
    // Unless it was seen speaking Direct Link before (RC-6).
    a.directory_keys()
        .set([("cloud-5f0c".to_string(), [7; 32])].into_iter().collect());
    a.workspace.upsert_device_row(&row(
        "cloud-5f0c",
        vec![halterio_proto::capabilities::RELAY_NOISE_V1.into()],
    ));
    assert!(dialer.speaks_dl("cloud-5f0c"));
    assert!(dialer.requires_dl("cloud-5f0c"));
}
