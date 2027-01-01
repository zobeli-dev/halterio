//! Direct Link end to end over loopback sockets: a real listener, a
//! [`RemoteHost`] serving a stand-in engine, and the dialer.
//!
//! The resume tests run twice ([`both!`]): over the listener's WebSocket, and
//! over the account relay's `dl` frames ([`RemoteHost::serve_frames`],
//! docs/design/one-connection-model.md §5.1). Pairing runs over the
//! listener only; the relay refuses it.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use halterio_remote::client::{self, DirectLink};
use halterio_remote::store::PairedDevices;
use halterio_remote::{
    Audit, HandshakeLimits, Identity, LinkEnd, Listener, Offer, Outcome, PairRequest, PairedHost,
    PairingClient, PairingCode, RemoteError, RemoteHost, Scopes,
};
use halterio_rpc::{RpcError, RpcReply, RpcService, methods};
use serde_json::json;

/// Answers every call; `WatchChats` streams until the connection drops.
struct Engine;

#[async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method == methods::WATCH_CHATS {
            let ticks = futures::stream::unfold(0u64, |n| async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Some((json!({ "tick": n }), n + 1))
            });
            return Ok(RpcReply::Stream(ticks.boxed()));
        }
        Ok(RpcReply::Value(json!({ "method": method })))
    }
}

/// Where a test's resumes go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transport {
    /// The listener's WebSocket.
    Tcp,
    /// `dl` frames, as the account relay carries them.
    Relay,
}

/// Run `$name(transport)` as two tests, `$name::tcp` and `$name::relay`.
macro_rules! both {
    ($name:ident) => {
        mod $name {
            #[tokio::test(flavor = "multi_thread")]
            async fn tcp() {
                super::$name(super::Transport::Tcp).await
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn relay() {
                super::$name(super::Transport::Relay).await
            }
        }
    };
}

/// Resume with `host` over `transport`: the listener at `addr`, or a fresh
/// relayed conn served by [`RemoteHost::serve_frames`].
async fn resume_over(
    transport: Transport,
    host: &Arc<RemoteHost>,
    addr: &str,
    phone: &Identity,
    host_key: &[u8; 32],
) -> Result<DirectLink, RemoteError> {
    match transport {
        Transport::Tcp => client::resume(addr, phone, host_key).await,
        Transport::Relay => {
            let (host_end, client_end) = halterio_rpc::DlFrames::pipe();
            tokio::spawn(host.clone().serve_frames(host_end));
            halterio_remote::relay::resume(client_end, phone, host_key).await
        }
    }
}

struct Setup {
    host: Arc<RemoteHost>,
    listener: Listener,
    _dir: tempfile::TempDir,
    transport: Transport,
}

impl Setup {
    async fn new(limits: HandshakeLimits) -> Setup {
        Self::over(Transport::Tcp, limits).await
    }

    async fn over(transport: Transport, limits: HandshakeLimits) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let host = RemoteHost::new(
            Identity::generate().unwrap(),
            PairedDevices::load(dir.path()).unwrap(),
            Arc::new(Audit::in_memory()),
            "desktop-1".into(),
            "Desk".into(),
            Arc::new(Engine),
            limits,
        );
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let listener = Listener::start_on(host.clone(), &[loopback], 0)
            .await
            .unwrap();
        Setup {
            host,
            listener,
            _dir: dir,
            transport,
        }
    }

    fn addr(&self) -> String {
        self.listener.addrs()[0].to_string()
    }

    /// Pair a phone by QR and approve it with `scopes`.
    async fn pair_phone(&self, scopes: Scopes) -> (Identity, PairedHost) {
        let ticket = self.host.begin_pairing(vec![self.addr()]).unwrap();
        let offer = Offer::parse(&ticket.uri).unwrap();
        let phone = Identity::generate().unwrap();
        let (addr, request) = (self.addr(), request());
        let paired = {
            let pairing = client::pair(&addr, &phone, PairingClient::Offer(offer), &request);
            let approving = async {
                let pending = self.next_request().await;
                assert!(!pending.confirm_fingerprint);
                assert_eq!(pending.suggested_scopes, Scopes::phone());
                self.host
                    .approve(&pending.request_id, scopes, false)
                    .unwrap();
            };
            tokio::join!(pairing, approving).0.unwrap()
        };
        (phone, paired)
    }

    async fn next_request(&self) -> halterio_remote::PendingPairing {
        self.host
            .watch_pairing()
            .wait_for(|view| view.pending.is_some())
            .await
            .unwrap()
            .pending
            .clone()
            .unwrap()
    }

    async fn resume(&self, phone: &Identity, paired: &PairedHost) -> DirectLink {
        self.try_resume(phone, &paired.host_key).await.unwrap()
    }

    async fn try_resume(
        &self,
        phone: &Identity,
        host_key: &[u8; 32],
    ) -> Result<DirectLink, RemoteError> {
        resume_over(self.transport, &self.host, &self.addr(), phone, host_key).await
    }
}

fn request() -> PairRequest {
    PairRequest {
        name: "Daniel's iPhone".into(),
        platform: "ios".into(),
        app_version: "0.3.0".into(),
        requested_scopes: None,
    }
}

both!(pair_by_qr_then_resume_with_scopes_enforced);
async fn pair_by_qr_then_resume_with_scopes_enforced(transport: Transport) {
    let setup = Setup::over(transport, HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    assert_eq!(paired.device_id, "desktop-1");
    assert_eq!(paired.name, "Desk");
    assert_eq!(&paired.host_key, setup.host.public_key());
    assert_eq!(paired.scopes, Scopes::phone());

    // The offer is single use.
    assert!(setup.host.watch_pairing().borrow().pending.is_none());

    let link = setup.resume(&phone, &paired).await;
    let reply = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(reply, json!({ "method": methods::LOCAL_DEVICE }));
    let err = link
        .client()
        .call(methods::READ_WORKSPACE_FILE, json!({}))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("needs the workspace scope"),
        "{err}"
    );

    let presence = setup.host.watch_presence().borrow().clone();
    assert_eq!(presence.len(), 1);
    assert_eq!(presence[0].connections, 1);
    assert_eq!(presence[0].name, "Daniel's iPhone");

    let audit = setup.host.audit().list(None);
    assert_eq!(audit[0].method, methods::READ_WORKSPACE_FILE);
    assert_eq!(audit[0].outcome, Outcome::Denied);
    assert_eq!(audit[1].method, methods::LOCAL_DEVICE);
    assert_eq!(audit[1].outcome, Outcome::Ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_code_asks_for_the_fingerprint_and_can_be_rejected() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let ticket = setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let code = PairingCode::parse(&ticket.code).unwrap();
    let laptop = Identity::generate().unwrap();
    let (addr, request) = (setup.addr(), request());
    let pairing = client::pair(&addr, &laptop, PairingClient::Code(code), &request);
    let rejecting = async {
        let pending = setup.next_request().await;
        assert!(pending.confirm_fingerprint);
        assert_eq!(pending.client_fingerprint, laptop.fingerprint());
        assert_eq!(
            setup.host.watch_pairing().borrow().host_fingerprint,
            setup.host.fingerprint()
        );
        // Security review R-12: no approval without the keys compared.
        let unconfirmed = setup
            .host
            .approve(&pending.request_id, Scopes::phone(), false);
        assert!(unconfirmed.unwrap_err().to_string().contains("confirm"));
        setup.host.reject(&pending.request_id).unwrap();
    };
    let (result, ()) = tokio::join!(pairing, rejecting);
    assert!(result.unwrap_err().to_string().contains("rejected"));

    // Rejecting burned the offer.
    let again = client::pair(&addr, &laptop, PairingClient::Code(code), &request).await;
    assert!(again.is_err());
    assert!(setup.host.devices().is_empty());
}

both!(revoking_ends_a_live_stream_within_a_second);
async fn revoking_ends_a_live_stream_within_a_second(transport: Transport) {
    let setup = Setup::over(transport, HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let mut link = setup.resume(&phone, &paired).await;
    let mut ticks = link
        .client()
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    assert!(ticks.recv().await.is_some());

    let device_id = setup.host.devices()[0].device.id.clone();
    let revoked_at = tokio::time::Instant::now();
    assert!(setup.host.revoke_device(&device_id).unwrap());
    let end = tokio::time::timeout(Duration::from_secs(1), link.ended())
        .await
        .expect("the link closes within a second");
    assert!(matches!(end, LinkEnd::Revoked), "{end:?}");
    // The stream drains what was in flight, then ends.
    tokio::time::timeout(Duration::from_secs(1), async {
        while ticks.recv().await.is_some() {}
    })
    .await
    .expect("the stream ends");
    assert!(revoked_at.elapsed() < Duration::from_secs(1));

    // A revoked key can't come back.
    assert!(setup.try_resume(&phone, &paired.host_key).await.is_err());
    assert!(setup.host.devices()[0].device.revoked);
    assert!(setup.host.watch_presence().borrow().is_empty());
}

both!(rescoping_applies_to_the_live_connection);
async fn rescoping_applies_to_the_live_connection(transport: Transport) {
    let setup = Setup::over(transport, HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let link = setup.resume(&phone, &paired).await;
    let read = || link.client().call(methods::READ_WORKSPACE_FILE, json!({}));
    assert!(read().await.is_err());
    let id = setup.host.devices()[0].device.id.clone();
    let updated = setup
        .host
        .update_device(&id, Some("Work phone"), Some(Scopes::computer()))
        .unwrap()
        .unwrap();
    assert_eq!(updated.name, "Work phone");
    assert!(read().await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_keys_are_refused_and_rate_limited() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let stranger = Identity::generate().unwrap();
    for _ in 0..5 {
        let err = client::resume(&setup.addr(), &stranger, &paired.host_key)
            .await
            .err()
            .expect("an unpaired key is refused");
        assert!(
            matches!(err, RemoteError::Closed | RemoteError::WebSocket(_)),
            "{err}"
        );
    }
    // Five failures from 127.0.0.1 block it, paired device or not.
    assert!(
        client::resume(&setup.addr(), &phone, &paired.host_key)
            .await
            .is_err()
    );
}

/// Through the relay, an unpaired key is refused too, but there is no
/// address to block: every relayed client comes from the relay, so the
/// paired phone still gets in after a stranger's failures (the relay's own
/// slots bound what a stranger holds, see tests/security.rs).
#[tokio::test(flavor = "multi_thread")]
async fn unknown_keys_are_refused_through_the_relay_without_blocking_anyone() {
    let setup = Setup::over(Transport::Relay, HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let stranger = Identity::generate().unwrap();
    for _ in 0..6 {
        let err = setup
            .try_resume(&stranger, &paired.host_key)
            .await
            .err()
            .expect("an unpaired key is refused");
        assert!(matches!(err, RemoteError::Closed), "{err}");
    }
    assert_eq!(setup.host.relay_slots().counts(), (0, 0, 0));
    let link = setup.resume(&phone, &paired).await;
    assert!(
        link.client()
            .call(methods::LOCAL_DEVICE, json!({}))
            .await
            .is_ok()
    );
}

/// The relay offers no pairing: a pairing prelude there is closed without
/// touching the offer, which still pairs over the listener.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_is_refused_through_the_relay() {
    use halterio_remote::{Handshake, Prelude, Via};
    let setup = Setup::new(HandshakeLimits::default()).await;
    let ticket = setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let offer = Offer::parse(&ticket.uri).unwrap();
    let (host_end, mut client_end) = halterio_rpc::DlFrames::pipe();
    tokio::spawn(setup.host.clone().serve_frames(host_end));
    let prelude = Prelude::pair(Via::Qr).encode();
    let key = halterio_remote::pair_psk(Via::Qr, &offer.secret);
    let mut handshake = Handshake::pair_client(
        &Identity::generate().unwrap(),
        prelude.as_bytes(),
        &key,
        Some(&offer.host_key),
    )
    .unwrap();
    client_end
        .outbound
        .send(prelude.into_bytes())
        .await
        .unwrap();
    // The host may already have closed on the prelude.
    let _ = client_end
        .outbound
        .send(handshake.write(b"").unwrap())
        .await;
    let answer = tokio::time::timeout(Duration::from_secs(2), client_end.inbound.recv())
        .await
        .expect("the host answers at once");
    assert_eq!(answer, None, "closed without an answer");
    assert!(setup.host.watch_pairing().borrow().pending.is_none());
    // The offer is still good where pairing is offered.
    let phone = Identity::generate().unwrap();
    let request = request();
    let addr = setup.addr();
    let pairing = client::pair(&addr, &phone, PairingClient::Offer(offer), &request);
    let approving = async {
        let pending = setup.next_request().await;
        setup
            .host
            .approve(&pending.request_id, Scopes::phone(), false)
            .unwrap();
    };
    assert!(tokio::join!(pairing, approving).0.is_ok());
}

both!(a_silent_link_is_dropped);
async fn a_silent_link_is_dropped(transport: Transport) {
    let setup = Setup::over(
        transport,
        HandshakeLimits {
            lease: Duration::from_millis(300),
            ..HandshakeLimits::default()
        },
    )
    .await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    // The dialer echoes every 10 s, far past this host's 300 ms lease.
    let mut link = setup.resume(&phone, &paired).await;
    let end = tokio::time::timeout(Duration::from_secs(3), link.ended())
        .await
        .expect("the host drops the link");
    assert!(matches!(end, LinkEnd::Closed), "{end:?}");
    assert_eq!(setup.host.devices()[0].connections, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_handshake_times_out_and_counts_as_a_failure() {
    let setup = Setup::new(HandshakeLimits {
        handshake: Duration::from_millis(100),
        ..HandshakeLimits::default()
    })
    .await;
    for _ in 0..5 {
        let mut socket = tokio::net::TcpStream::connect(setup.addr()).await.unwrap();
        let mut buf = [0u8; 1];
        // The host closes the idle socket.
        let read = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::io::AsyncReadExt::read(&mut socket, &mut buf),
        )
        .await
        .expect("closed by the host");
        assert!(matches!(read, Ok(0) | Err(_)));
    }
    let pairing = setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let offer = Offer::parse(&pairing.uri).unwrap();
    let result = client::pair(
        &setup.addr(),
        &Identity::generate().unwrap(),
        PairingClient::Offer(offer),
        &request(),
    )
    .await;
    assert!(result.is_err(), "the address is blocked");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_code_fails_the_handshake() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let wrong = PairingCode::generate().unwrap();
    let err = client::pair(
        &setup.addr(),
        &Identity::generate().unwrap(),
        PairingClient::Code(wrong),
        &request(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, RemoteError::Closed | RemoteError::WebSocket(_)),
        "{err}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_leaves_burns_the_offer() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let ticket = setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let offer = Offer::parse(&ticket.uri).unwrap();
    let phone = Identity::generate().unwrap();
    let (addr, request) = (setup.addr(), request());
    let pairing = client::pair(&addr, &phone, PairingClient::Offer(offer.clone()), &request);
    // Give up as soon as the request is waiting.
    tokio::select! {
        _ = pairing => panic!("nobody answered"),
        _ = setup.next_request() => {}
    }
    setup
        .host
        .watch_pairing()
        .wait_for(|view| view.pending.is_none())
        .await
        .unwrap();
    let again = client::pair(&addr, &phone, PairingClient::Offer(offer), &request).await;
    assert!(again.is_err());
    assert!(setup.host.devices().is_empty());
}

// Stopping the listener closes its links, and signing out closes the
// relay's (`disconnect_relayed`); either way the device stays paired.
both!(stopping_closes_links_without_unpairing);
async fn stopping_closes_links_without_unpairing(transport: Transport) {
    let setup = Setup::over(transport, HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let mut link = setup.resume(&phone, &paired).await;
    match transport {
        Transport::Tcp => setup.host.disconnect_all(),
        Transport::Relay => setup.host.disconnect_relayed(),
    }
    let end = tokio::time::timeout(Duration::from_secs(1), link.ended())
        .await
        .unwrap();
    assert!(matches!(end, LinkEnd::Closed), "{end:?}");
    // Still paired: it can come back.
    let link = setup.resume(&phone, &paired).await;
    assert!(
        link.client()
            .call(methods::LOCAL_DEVICE, json!({}))
            .await
            .is_ok()
    );
}

/// The relay path is how account devices reach a computer, so it doesn't
/// depend on the listener ("remote access"): stopping the listener leaves
/// relayed sessions up and new ones still start, and leaving the relay
/// leaves the listener's.
#[tokio::test(flavor = "multi_thread")]
async fn the_relay_and_the_listener_stop_separately() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let relay = |phone, key| resume_over(Transport::Relay, &setup.host, "", phone, key);
    let relayed = relay(&phone, &paired.host_key).await.unwrap();
    let mut direct = setup.resume(&phone, &paired).await;
    let key = paired.host_key;
    setup.host.disconnect_all();
    setup.listener.shutdown().await;
    let end = tokio::time::timeout(Duration::from_secs(1), direct.ended())
        .await
        .unwrap();
    assert!(matches!(end, LinkEnd::Closed), "{end:?}");
    assert!(
        relayed
            .client()
            .call(methods::LOCAL_DEVICE, json!({}))
            .await
            .is_ok()
    );
    let mut again = relay(&phone, &key).await.unwrap();
    assert!(
        again
            .client()
            .call(methods::LOCAL_DEVICE, json!({}))
            .await
            .is_ok()
    );
    setup.host.disconnect_relayed();
    let end = tokio::time::timeout(Duration::from_secs(1), again.ended())
        .await
        .unwrap();
    assert!(matches!(end, LinkEnd::Closed), "{end:?}");
}

/// The relay sees ciphertext only: a byte it flips in a sealed message
/// ends the session, and the call never reaches the engine.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_flips_a_byte_breaks_the_session_before_any_handler() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Counting(Arc<AtomicUsize>);
    #[async_trait]
    impl RpcService for Counting {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(RpcReply::Value(json!(null)))
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let dir = tempfile::tempdir().unwrap();
    let phone = Identity::generate().unwrap();
    let host = RemoteHost::new(
        Identity::generate().unwrap(),
        PairedDevices::load(dir.path()).unwrap(),
        Arc::new(Audit::in_memory()),
        "desktop-1".into(),
        "Desk".into(),
        Arc::new(Counting(calls.clone())),
        HandshakeLimits::default(),
    );
    host.sync_account_devices(&[halterio_remote::AccountEntry {
        id: "pixel-9".into(),
        kind: halterio_remote::AccountKind::Phone,
        name: "Pixel 9".into(),
        platform: "android".into(),
        public_key: *phone.public_key(),
        revoked: false,
        admission: 1,
    }])
    .unwrap();

    // A relay between the two that flips the last byte of every message
    // once `tamper` is on.
    let tamper = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (host_end, mut relay_host) = halterio_rpc::DlFrames::pipe();
    let (mut relay_client, client_end) = halterio_rpc::DlFrames::pipe();
    tokio::spawn(host.clone().serve_frames(host_end));
    let flipping = tamper.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                up = relay_client.inbound.recv() => {
                    let Some(mut payload) = up else { break };
                    if flipping.load(Ordering::SeqCst) {
                        *payload.last_mut().unwrap() ^= 0x01;
                    }
                    if relay_host.outbound.send(payload).await.is_err() { break }
                }
                down = relay_host.inbound.recv() => {
                    let Some(payload) = down else { break };
                    if relay_client.outbound.send(payload).await.is_err() { break }
                }
            }
        }
    });
    let mut link = halterio_remote::relay::resume(client_end, &phone, host.public_key())
        .await
        .unwrap();
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    tamper.store(true, Ordering::SeqCst);
    let err = tokio::time::timeout(
        Duration::from_secs(2),
        link.client().call(methods::LOCAL_DEVICE, json!({})),
    )
    .await
    .expect("the session ends")
    .unwrap_err();
    assert!(matches!(err, RpcError::Closed), "{err}");
    let end = tokio::time::timeout(Duration::from_secs(1), link.ended())
        .await
        .unwrap();
    assert!(matches!(end, LinkEnd::Closed), "{end:?}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the flipped call reached no handler"
    );
    tokio::time::timeout(
        Duration::from_secs(1),
        host.watch_presence()
            .wait_for(|devices| devices.first().is_some_and(|d| d.connections == 0)),
    )
    .await
    .expect("the host closed its side")
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_link_path_is_served() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let url = format!("ws://{}/other", setup.addr());
    assert!(tokio_tungstenite::connect_async(url).await.is_err());
}

/// A Cloud computer is reached through its provider's HTTPS URL
/// (`wss://…`), so the address a controller dials can be a whole WebSocket
/// URL: pairing and every resume go through it, and it is kept first, ahead
/// of the `host:port` addresses the offer lists.
#[tokio::test(flavor = "multi_thread")]
async fn a_websocket_url_address_pairs_and_resumes() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let url = format!("ws://{}", setup.addr());
    let ticket = setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let offer = Offer::parse(&ticket.uri).unwrap();
    let phone = Identity::generate().unwrap();
    let request = request();
    let pairing = client::pair(&url, &phone, PairingClient::Offer(offer), &request);
    let approving = async {
        let pending = setup.next_request().await;
        setup
            .host
            .approve(&pending.request_id, Scopes::phone(), false)
            .unwrap();
    };
    let paired = tokio::join!(pairing, approving).0.unwrap();
    assert_eq!(paired.addrs, vec![url.clone(), setup.addr()]);

    let link = client::resume(&format!("{url}/link"), &phone, &paired.host_key)
        .await
        .unwrap();
    let reply = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(reply, json!({ "method": methods::LOCAL_DEVICE }));
}

/// A request through a relay on this machine: `forwarded` is the whole
/// `X-Forwarded-For` it arrives with. The relay appends the address it was
/// reached from, so the last entry is the client; anything before it is what
/// the client sent.
async fn via_relay(
    addr: &str,
    forwarded: &str,
) -> Option<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{addr}/link").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", forwarded.parse().unwrap());
    tokio_tungstenite::connect_async(request)
        .await
        .ok()
        .map(|(ws, _)| ws)
}

/// One failed handshake through the relay.
async fn fail_via_relay(addr: &str, forwarded: &str) {
    let Some(mut ws) = via_relay(addr, forwarded).await else {
        return; // refused before the upgrade: blocked
    };
    use futures::SinkExt;
    let _ = ws
        .send(tokio_tungstenite::tungstenite::Message::Text(
            "not a prelude".into(),
        ))
        .await;
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
}

/// A Cloud computer's listener: loopback only, behind its provider's HTTPS
/// relay.
async fn cloud_setup(audit: Arc<Audit>) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let host = RemoteHost::new(
        Identity::generate().unwrap(),
        PairedDevices::load(dir.path()).unwrap(),
        audit,
        "cloud-1".into(),
        "Cloud computer".into(),
        Arc::new(Engine),
        HandshakeLimits::default(),
    );
    let loopback: IpAddr = "127.0.0.1".parse().unwrap();
    let listener = Listener::start_on(host.clone(), &[loopback], 0)
        .await
        .unwrap();
    Setup {
        host,
        listener,
        _dir: dir,
        transport: Transport::Tcp,
    }
}

fn blocked_addresses(audit: &Audit) -> Vec<String> {
    audit
        .list(None)
        .into_iter()
        .filter(|e| matches!(e.event, Some(halterio_remote::audit::Event::Blocked)))
        .filter_map(|e| e.address)
        .collect()
}

/// Behind an HTTPS relay (a Cloud computer's public URL) every client
/// reaches the listener from loopback. Failures count against the client the
/// relay names, so a stranger hammering the URL blocks itself, not the
/// person whose device comes through the same relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_relayed_stranger_is_blocked_without_blocking_the_relay() {
    let audit = Arc::new(Audit::in_memory());
    let setup = cloud_setup(audit.clone()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;

    for _ in 0..6 {
        fail_via_relay(&setup.addr(), "203.0.113.5").await;
    }
    assert_eq!(blocked_addresses(&audit), vec!["203.0.113.5".to_string()]);

    // The paired device, through the same loopback, still gets in.
    let link = setup.resume(&phone, &paired).await;
    let reply = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(reply, json!({ "method": methods::LOCAL_DEVICE }));
}

/// A machine that was stopped and woken (a Cloud sandbox) finds the redials
/// its paired host made meanwhile all dead at once. A connection that ends
/// before it sent a handshake is no failed guess: the host isn't blocked,
/// and gets in right after.
#[tokio::test(flavor = "multi_thread")]
async fn connections_that_die_before_a_handshake_dont_block_the_client() {
    let audit = Arc::new(Audit::in_memory());
    let setup = cloud_setup(audit.clone()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;

    for _ in 0..12 {
        let ws = via_relay(&setup.addr(), "203.0.113.9")
            .await
            .expect("not blocked");
        drop(ws);
    }
    // Plain sockets that never upgrade, too.
    for _ in 0..12 {
        drop(tokio::net::TcpStream::connect(setup.addr()).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(blocked_addresses(&audit), Vec::<String>::new());
    let link = setup.resume(&phone, &paired).await;
    let reply = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(reply, json!({ "method": methods::LOCAL_DEVICE }));

    // A guess that fails still counts, as before.
    for _ in 0..6 {
        fail_via_relay(&setup.addr(), "203.0.113.9").await;
    }
    assert_eq!(blocked_addresses(&audit), vec!["203.0.113.9".to_string()]);
}

/// D-04: only the hop the relay appended is believed. A client that makes up
/// a new `X-Forwarded-For` for every attempt still counts as itself (no
/// dodging the limiter), and one that names someone else's address (the
/// owner's phone) doesn't get that address blocked.
#[tokio::test(flavor = "multi_thread")]
async fn a_spoofed_forwarded_for_neither_dodges_the_limiter_nor_blocks_anyone_else() {
    let audit = Arc::new(Audit::in_memory());
    let setup = cloud_setup(audit.clone()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;

    for i in 0..6 {
        // What the client sent, then what the relay appended.
        let forwarded = format!("198.51.100.{i}, 198.51.100.77, 203.0.113.5");
        fail_via_relay(&setup.addr(), &forwarded).await;
    }
    assert_eq!(blocked_addresses(&audit), vec!["203.0.113.5".to_string()]);
    // A blocked client is refused whatever it claims to forward for.
    fail_via_relay(&setup.addr(), "192.0.2.1, 203.0.113.5").await;
    assert_eq!(blocked_addresses(&audit).len(), 1);

    let link = setup.resume(&phone, &paired).await;
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
}

/// D-04: four sockets held open through the relay used to fill the relay's
/// own (loopback) share of the slots and lock everyone out. They now count
/// against the client that opened them.
#[tokio::test(flavor = "multi_thread")]
async fn four_sockets_from_one_client_dont_lock_everyone_out() {
    let audit = Arc::new(Audit::in_memory());
    let setup = cloud_setup(audit).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;

    // Four upgrades that never send a prelude: handshakes in flight.
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(via_relay(&setup.addr(), "203.0.113.5").await.unwrap());
    }
    let (handshakes, _, addresses, _) = setup.host.slots().counts();
    assert_eq!((handshakes, addresses), (4, 1));

    // A fifth from the same client is closed once its request names it...
    let mut fifth = via_relay(&setup.addr(), "192.0.2.44, 203.0.113.5")
        .await
        .unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), fifth.next())
        .await
        .expect("the fifth socket is closed at once");
    assert!(!matches!(
        closed,
        Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(_)))
    ));

    // ...while another client behind the same relay, and the paired phone,
    // still get in.
    let mut other = via_relay(&setup.addr(), "198.51.100.9").await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), other.next())
            .await
            .is_err(),
        "another client's socket stays open"
    );
    let link = setup.resume(&phone, &paired).await;
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    drop(held);
}

// A phone the account directory introduced resumes with its own key and no
// QR code (docs/design/one-connection-model.md §3), gets its kind's default
// scopes, and loses its live session the moment it leaves the directory.
both!(an_account_phone_resumes_without_pairing_and_leaving_closes_it);
async fn an_account_phone_resumes_without_pairing_and_leaving_closes_it(transport: Transport) {
    use halterio_remote::{AccountEntry, AccountKind, Origin, Scope};
    let setup = Setup::over(transport, HandshakeLimits::default()).await;
    let phone = Identity::generate().unwrap();
    let entry = AccountEntry {
        id: "pixel-9".into(),
        kind: AccountKind::Phone,
        name: "Pixel 9".into(),
        platform: "android".into(),
        public_key: *phone.public_key(),
        revoked: false,
        admission: 1,
    };
    // Unknown before the directory names it.
    assert!(
        setup
            .try_resume(&phone, setup.host.public_key())
            .await
            .is_err()
    );
    let sync = setup
        .host
        .sync_account_devices(std::slice::from_ref(&entry))
        .unwrap();
    assert_eq!(sync.added, ["pixel-9"]);
    let row = &setup.host.devices()[0].device;
    assert_eq!(row.origin, Origin::Account);
    assert!(row.scopes.contains(Scope::Cloud) && !row.scopes.contains(Scope::Workspace));

    let mut link = setup
        .try_resume(&phone, setup.host.public_key())
        .await
        .unwrap();
    let reply = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(reply, json!({ "method": methods::LOCAL_DEVICE }));
    let err = link
        .client()
        .call(methods::OPEN_TERMINAL, json!({}))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("needs the terminal scope"),
        "{err}"
    );
    assert_eq!(setup.host.watch_presence().borrow()[0].connections, 1);

    // It leaves the directory: the session closes at once and the key stops working.
    let sync = setup.host.sync_account_devices(&[]).unwrap();
    assert_eq!(sync.removed, ["pixel-9"]);
    let end = tokio::time::timeout(Duration::from_secs(1), link.ended())
        .await
        .expect("the link closes within a second");
    assert!(matches!(end, LinkEnd::Revoked), "{end:?}");
    assert!(
        setup
            .try_resume(&phone, setup.host.public_key())
            .await
            .is_err()
    );
    assert!(setup.host.watch_presence().borrow().is_empty());
}

// EC-1: on a Cloud computer, the account lock decides who pairs. A key the
// lock holds back loses a pairing made before it, and a new code pairing of
// a key the lock doesn't approve is refused, even when approved by hand.
#[tokio::test]
async fn the_account_lock_guard_refuses_and_revokes_held_back_keys() {
    use halterio_remote::{LockGuard, PairingError};
    let setup = Setup::new(HandshakeLimits::default()).await;
    setup.host.set_pairings_follow_directory(true);
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let mut link = setup.resume(&phone, &paired).await;
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    let phone_id = setup.host.devices()[0].device.id.clone();

    // The lock comes on and doesn't approve the phone's (listed) key.
    let guard = LockGuard {
        trusted: Default::default(),
        held: [*phone.public_key()].into(),
    };
    let revoked = setup.host.set_lock_guard(Some(guard)).unwrap();
    assert_eq!(revoked, [phone_id]);
    let end = tokio::time::timeout(Duration::from_secs(1), link.ended())
        .await
        .expect("the link closes within a second");
    assert!(matches!(end, LinkEnd::Revoked), "{end:?}");
    assert!(setup.try_resume(&phone, &paired.host_key).await.is_err());

    // A new code pairing of a key the lock doesn't approve is refused.
    let ticket = setup.host.begin_pairing(vec![setup.addr()]).unwrap();
    let offer = Offer::parse(&ticket.uri).unwrap();
    let stranger = Identity::generate().unwrap();
    let addr = setup.addr();
    let req = request();
    let pairing = client::pair(&addr, &stranger, PairingClient::Offer(offer), &req);
    let approving = async {
        let pending = setup.next_request().await;
        let err = setup
            .host
            .approve(&pending.request_id, Scopes::phone(), false)
            .unwrap_err();
        assert!(
            matches!(err, RemoteError::Pairing(PairingError::LockRefused)),
            "{err}"
        );
    };
    let (paired, ()) = tokio::join!(pairing, approving);
    // The stranger isn't paired, and hears why.
    assert!(
        matches!(paired, Err(RemoteError::Pairing(PairingError::LockRefused))),
        "{paired:?}"
    );
    assert!(
        setup
            .host
            .devices()
            .iter()
            .all(|d| d.device.public_key != *stranger.public_key() || d.device.revoked)
    );

    // With the lock off again, pairing works as before.
    setup.host.set_lock_guard(None).unwrap();
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    setup.resume(&phone, &paired).await;
}

// F3-2: a pairing made before the Cloud computer read the account (so before
// its guard) of a key the directory never listed loses it when the guard
// arrives, as `LockGuard::refuses` would refuse it now. A key the lock
// approves keeps its pairing. A desktop (not following the directory) keeps
// both: a QR pairing doesn't need the account there.
#[tokio::test]
async fn the_lock_guard_revokes_every_pairing_it_would_refuse_on_a_cloud_computer() {
    use halterio_remote::LockGuard;
    let setup = Setup::new(HandshakeLimits::default()).await;
    setup.host.set_pairings_follow_directory(true);
    let (stranger, stranger_paired) = setup.pair_phone(Scopes::phone()).await;
    let (owner, owner_paired) = setup.pair_phone(Scopes::phone()).await;
    let mut link = setup.resume(&stranger, &stranger_paired).await;
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    let stranger_id = setup
        .host
        .devices()
        .into_iter()
        .find(|d| d.device.public_key == *stranger.public_key())
        .unwrap()
        .device
        .id;
    let guard = LockGuard {
        trusted: [*owner.public_key()].into(),
        held: Default::default(),
    };
    let revoked = setup.host.set_lock_guard(Some(guard.clone())).unwrap();
    assert_eq!(revoked, [stranger_id]);
    let end = tokio::time::timeout(Duration::from_secs(1), link.ended())
        .await
        .expect("the link closes within a second");
    assert!(matches!(end, LinkEnd::Revoked), "{end:?}");
    assert!(
        setup
            .try_resume(&stranger, &stranger_paired.host_key)
            .await
            .is_err()
    );
    setup.resume(&owner, &owner_paired).await;

    // On a desktop, the same guard revokes nothing.
    let desktop = Setup::new(HandshakeLimits::default()).await;
    let (other, other_paired) = desktop.pair_phone(Scopes::phone()).await;
    assert!(desktop.host.set_lock_guard(Some(guard)).unwrap().is_empty());
    desktop.resume(&other, &other_paired).await;
}

/// An address that takes the connection and never says anything, as one on a
/// network the phone has left behaves (only sooner than a lost SYN).
async fn dead_address() -> (String, tokio::net::TcpListener) {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    (socket.local_addr().unwrap().to_string(), socket)
}

/// Dead addresses ahead of the good one cost their head start, not their
/// whole dial timeout (10 s each).
#[tokio::test(flavor = "multi_thread")]
async fn dead_addresses_dont_hold_up_the_one_that_works() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let (first, _one) = dead_address().await;
    let (second, _two) = dead_address().await;
    // Nothing listens here at all.
    let closed = dead_address().await.0;
    let addrs = [first, second, closed, setup.addr()];

    let started = std::time::Instant::now();
    let (link, addr) = client::resume_fastest(&addrs, &phone, &paired.host_key)
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert_eq!(addr, setup.addr());
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
}

/// Another machine may answer at an address on this network: its refusal
/// doesn't end the search.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_at_an_address_doesnt_end_the_search() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let stranger = Setup::new(HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let addrs = [stranger.addr(), setup.addr()];
    let (_link, addr) = client::resume_fastest(&addrs, &phone, &paired.host_key)
        .await
        .unwrap();
    assert_eq!(addr, setup.addr());

    let none = client::resume_fastest(&[stranger.addr()], &phone, &paired.host_key).await;
    assert!(none.is_err());
    assert!(client::resume_fastest(&[], &phone, &paired.host_key).await.is_err());
}

/// Many dials of a host with several addresses, the slower ones dropped each
/// time, never add up to a block.
#[tokio::test(flavor = "multi_thread")]
async fn racing_addresses_never_blocks_the_phone() {
    let setup = Setup::new(HandshakeLimits::default()).await;
    let (phone, paired) = setup.pair_phone(Scopes::phone()).await;
    let port = setup.listener.addrs()[0].port();
    let addrs = [setup.addr(), format!("localhost:{port}"), setup.addr()];
    for _ in 0..12 {
        client::resume_fastest(&addrs, &phone, &paired.host_key)
            .await
            .unwrap();
        // One given up on between its connection and its handshake.
        let dial = client::resume_fastest(&addrs, &phone, &paired.host_key);
        let _ = tokio::time::timeout(Duration::from_millis(1), dial).await;
    }
    setup.resume(&phone, &paired).await;
}
