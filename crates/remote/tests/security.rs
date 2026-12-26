//! Regressions from the RC1 security review
//! (docs/security/remote-control-review.md), over real loopback sockets and
//! over the account relay's `dl` frames ([`RemoteHost::serve_frames`],
//! docs/design/one-connection-model.md §5.1).

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use halterio_remote::store::{NewDevice, PairedDevices};
use halterio_remote::{
    Audit, Handshake, HandshakeLimits, Identity, Listener, Prelude, RemoteHost, Scopes, client,
};
use halterio_rpc::{RpcError, RpcReply, RpcService};
use tokio_tungstenite::tungstenite::Message;

struct Engine;

/// A host with one paired phone, and the phone's identity.
fn host_with_phone(handshake: Duration) -> (Arc<RemoteHost>, Identity, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let phone = Identity::generate().unwrap();
    let mut store = PairedDevices::load(dir.path()).unwrap();
    store
        .add(
            NewDevice {
                name: "Phone".into(),
                platform: "ios".into(),
                public_key: *phone.public_key(),
                scopes: Scopes::phone(),
            },
            1,
        )
        .unwrap();
    let host = RemoteHost::new(
        Identity::generate().unwrap(),
        store,
        Arc::new(Audit::in_memory()),
        "desktop-1".into(),
        "Desk".into(),
        Arc::new(Engine),
        HandshakeLimits {
            handshake,
            ..HandshakeLimits::default()
        },
    );
    (host, phone, dir)
}

/// A relayed conn served by `host`; the other end is the client's.
fn relayed(host: &Arc<RemoteHost>) -> halterio_rpc::DlFrames {
    let (host_end, client_end) = halterio_rpc::DlFrames::pipe();
    tokio::spawn(host.clone().serve_frames(host_end));
    client_end
}

#[async_trait]
impl RpcService for Engine {
    async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
        Ok(RpcReply::Value(serde_json::Value::Null))
    }
}

/// R-09: someone who captured a paired device's IK message 1 can replay it
/// and the host finishes its side of the handshake. The replay must not
/// become a session (no presence, no slot held for the lease) and must count
/// as a failed handshake.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_resume_message_gets_no_session_and_counts_as_a_failure() {
    let (host, phone, _dir) = host_with_phone(Duration::from_millis(400));
    let loopback: IpAddr = "127.0.0.1".parse().unwrap();
    let listener = Listener::start_on(host.clone(), &[loopback], 0)
        .await
        .unwrap();
    let addr = listener.addrs()[0].to_string();

    // What a passive observer saw the phone send once.
    let prelude = Prelude::resume().encode();
    let captured = Handshake::resume_client(&phone, prelude.as_bytes(), host.public_key())
        .unwrap()
        .write(b"")
        .unwrap();

    for _ in 0..5 {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/link"))
            .await
            .unwrap();
        ws.send(Message::Text(prelude.clone())).await.unwrap();
        ws.send(Message::Binary(captured.clone())).await.unwrap();
        // The host answers the replay: IK can't tell it from the real thing.
        let reply = ws.next().await.unwrap().unwrap();
        assert!(matches!(reply, Message::Binary(_)), "{reply:?}");
        // ...but the replayer can't send anything that decrypts, so no
        // session starts, and the host closes the socket.
        assert_eq!(host.devices()[0].connections, 0);
        let closed = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(message)) = ws.next().await {
                if message.is_close() {
                    break;
                }
            }
        })
        .await;
        assert!(closed.is_ok(), "the host closes a replayed handshake");
        assert_eq!(host.devices()[0].connections, 0);
        assert!(host.watch_presence().borrow()[0].connections == 0);
    }

    // Five replays from one address block it, like any failed handshake.
    assert!(
        client::resume(&addr, &phone, host.public_key())
            .await
            .is_err()
    );
    listener.shutdown().await;
}

/// R-09 through the relay: a replayed IK message 1 (the edge could keep
/// one) gets an answer but no session, no presence, and no slot past its
/// handshake. There is no address to block; the phone still gets in.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_resume_message_through_the_relay_gets_no_session() {
    let (host, phone, _dir) = host_with_phone(Duration::from_millis(400));
    let prelude = Prelude::resume().encode();
    let captured = Handshake::resume_client(&phone, prelude.as_bytes(), host.public_key())
        .unwrap()
        .write(b"")
        .unwrap();
    for _ in 0..5 {
        let mut conn = relayed(&host);
        conn.outbound
            .send(prelude.clone().into_bytes())
            .await
            .unwrap();
        conn.outbound.send(captured.clone()).await.unwrap();
        let reply = conn.inbound.recv().await;
        assert!(
            reply.is_some_and(|r| !r.is_empty()),
            "the host answers the replay"
        );
        assert_eq!(host.devices()[0].connections, 0);
        let closed = tokio::time::timeout(Duration::from_secs(3), conn.inbound.recv()).await;
        assert_eq!(closed, Ok(None), "the host closes a replayed handshake");
        assert_eq!(host.devices()[0].connections, 0);
        assert_eq!(host.watch_presence().borrow()[0].connections, 0);
    }
    assert_eq!(host.relay_slots().counts(), (0, 0, 0));
    let link = halterio_remote::relay::resume(relayed(&host), &phone, host.public_key())
        .await
        .unwrap();
    assert!(
        link.client()
            .call(halterio_rpc::methods::LOCAL_DEVICE, serde_json::json!({}))
            .await
            .is_ok()
    );
}

/// R-09, the other side, through the relay: the real dialer's session
/// outlives the handshake timeout without making a call.
#[tokio::test(flavor = "multi_thread")]
async fn the_real_dialer_resumes_through_the_relay_without_making_a_call() {
    let (host, phone, _dir) = host_with_phone(Duration::from_millis(400));
    let _link = halterio_remote::relay::resume(relayed(&host), &phone, host.public_key())
        .await
        .unwrap();
    let mut presence = host.watch_presence();
    tokio::time::timeout(
        Duration::from_secs(2),
        presence.wait_for(|devices| devices.first().is_some_and(|d| d.connections == 1)),
    )
    .await
    .expect("the session starts")
    .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(host.devices()[0].connections, 1);
    assert_eq!(host.relay_slots().counts(), (0, 1, 0));
}

/// R-11 through the relay: relayed handshakes have a pool of their own, so
/// idle relayed conns can't keep the listener's devices out; and one device
/// holds at most two relayed handshakes at once, so its replays can't fill
/// the pool for the others.
#[tokio::test(flavor = "multi_thread")]
async fn the_relay_has_its_own_slots_and_one_device_cant_fill_them() {
    use halterio_remote::slots::{MAX_RELAY_HANDSHAKES, MAX_RELAY_HANDSHAKES_PER_DEVICE};
    let (host, phone, _dir) = host_with_phone(Duration::from_secs(2));
    let loopback: IpAddr = "127.0.0.1".parse().unwrap();
    let listener = Listener::start_on(host.clone(), &[loopback], 0)
        .await
        .unwrap();
    let addr = listener.addrs()[0].to_string();

    // Idle relayed conns, each holding a handshake slot (through the real
    // relay a conn starts at its first frame; here at once).
    let mut idle = Vec::new();
    for _ in 0..MAX_RELAY_HANDSHAKES {
        let conn = relayed(&host);
        idle.push(conn);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(host.relay_slots().counts().0, MAX_RELAY_HANDSHAKES);
    let mut extra = relayed(&host);
    let refused = tokio::time::timeout(Duration::from_secs(1), extra.inbound.recv()).await;
    assert_eq!(
        refused,
        Ok(None),
        "the ninth relayed conn is closed at once"
    );
    // The listener is untouched.
    let _direct = client::resume(&addr, &phone, host.public_key())
        .await
        .unwrap();
    drop(idle);
    tokio::time::timeout(Duration::from_secs(1), async {
        while host.relay_slots().counts().0 != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("closed conns give their slots back");

    // Replays of the phone's IK message hold handshakes counted against it.
    let prelude = Prelude::resume().encode();
    let captured = Handshake::resume_client(&phone, prelude.as_bytes(), host.public_key())
        .unwrap()
        .write(b"")
        .unwrap();
    let mut replays = Vec::new();
    for _ in 0..MAX_RELAY_HANDSHAKES_PER_DEVICE {
        let mut conn = relayed(&host);
        conn.outbound
            .send(prelude.clone().into_bytes())
            .await
            .unwrap();
        conn.outbound.send(captured.clone()).await.unwrap();
        assert!(conn.inbound.recv().await.is_some());
        replays.push(conn);
    }
    assert_eq!(host.relay_slots().counts(), (2, 0, 1));
    // A third handshake as the phone is refused while they last...
    assert!(
        halterio_remote::relay::resume(relayed(&host), &phone, host.public_key())
            .await
            .is_err()
    );
    // ...and once they time out, the phone gets in.
    drop(replays);
    tokio::time::timeout(Duration::from_secs(3), async {
        while host.relay_slots().counts().0 != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the replays give their slots back");
    let _link = halterio_remote::relay::resume(relayed(&host), &phone, host.public_key())
        .await
        .unwrap();
    listener.shutdown().await;
}

/// R-09, the other side: the real dialer still resumes, because its first
/// keepalive goes out right after the handshake.
#[tokio::test(flavor = "multi_thread")]
async fn the_real_dialer_resumes_without_making_a_call() {
    let (host, phone, _dir) = host_with_phone(Duration::from_millis(400));
    let loopback: IpAddr = "127.0.0.1".parse().unwrap();
    let listener = Listener::start_on(host.clone(), &[loopback], 0)
        .await
        .unwrap();
    let addr = listener.addrs()[0].to_string();
    let _link = client::resume(&addr, &phone, host.public_key())
        .await
        .unwrap();
    let mut presence = host.watch_presence();
    tokio::time::timeout(
        Duration::from_secs(2),
        presence.wait_for(|devices| devices.first().is_some_and(|d| d.connections == 1)),
    )
    .await
    .expect("the session starts")
    .unwrap();
    // Well past the handshake timeout, it's still up.
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(host.devices()[0].connections, 1);
    listener.shutdown().await;
}

/// R-11: one address can't take every slot. Four idle sockets from it hold
/// their handshake slots; a fifth is closed at once, and the paired phone,
/// from the same address here, can't get in either until one leaves.
///
/// The listener here is on loopback, where a relay on this machine may carry
/// many clients (D-04), so a socket counts against its address once its
/// request is read: the idle ones upgrade and then say nothing.
#[tokio::test(flavor = "multi_thread")]
async fn one_address_holds_at_most_four_connections() {
    let (host, phone, _dir) = host_with_phone(Duration::from_secs(5));
    let loopback: IpAddr = "127.0.0.1".parse().unwrap();
    let listener = Listener::start_on(host.clone(), &[loopback], 0)
        .await
        .unwrap();
    let addr = listener.addrs()[0];
    let url = format!("ws://{addr}/link");

    let mut idle = Vec::new();
    for _ in 0..halterio_remote::slots::MAX_PER_ADDRESS {
        idle.push(tokio_tungstenite::connect_async(&url).await.unwrap().0);
    }
    let (mut fifth, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let read =
        tokio::time::timeout(Duration::from_secs(2), futures::StreamExt::next(&mut fifth)).await;
    assert!(
        matches!(
            read,
            Ok(None | Some(Err(_)) | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))))
        ),
        "the fifth socket is closed: {read:?}"
    );
    assert!(
        client::resume(&addr.to_string(), &phone, host.public_key())
            .await
            .is_err()
    );

    // One leaves; the phone gets its slot.
    idle.pop();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _link = client::resume(&addr.to_string(), &phone, host.public_key())
        .await
        .unwrap();
    listener.shutdown().await;
}
