//! Dials, reads and live links when the phone comes back or changes network:
//! a real host behind a proxy that can go silent, and a counting edge.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use halterio_remote::store::PairedDevices;
use halterio_remote::{
    Audit, HandshakeLimits, Identity, Listener, Offer, PairRequest, PairingClient, RemoteHost,
    Scopes, client,
};
use halterio_rpc::{RpcError, RpcReply, RpcService};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::wake::{app_returned, network_changed, until_fresh};
use crate::{Account, AccountRoute, Link, LinkError, PairedRoute, connect_computer};

/// Wakes are the process's: one test at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Engine;

#[async_trait::async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
        Ok(RpcReply::Value(serde_json::json!({ "method": method })))
    }
}

struct Host {
    listener: Listener,
    key: Vec<u8>,
    phone: Vec<u8>,
    _dir: tempfile::TempDir,
}

impl Host {
    fn addr(&self) -> String {
        self.listener.addrs()[0].to_string()
    }

    async fn paired() -> Host {
        let dir = tempfile::tempdir().unwrap();
        let host = RemoteHost::new(
            Identity::generate().unwrap(),
            PairedDevices::load(dir.path()).unwrap(),
            Arc::new(Audit::in_memory()),
            "mac".into(),
            "Desk".into(),
            Arc::new(Engine),
            HandshakeLimits::default(),
        );
        let listener = Listener::start_on(host.clone(), &["127.0.0.1".parse().unwrap()], 0)
            .await
            .unwrap();
        let addr = listener.addrs()[0].to_string();
        let ticket = host.begin_pairing(vec![addr.clone()]).unwrap();
        let offer = Offer::parse(&ticket.uri).unwrap();
        let phone = [7u8; 32];
        let request = PairRequest {
            name: "Phone".into(),
            platform: "ios".into(),
            app_version: "0".into(),
            requested_scopes: None,
        };
        let identity = Identity::from_private(phone);
        let approve = async {
            let mut pairing = host.watch_pairing();
            let view = pairing.wait_for(|view| view.pending.is_some()).await.unwrap().clone();
            host.approve(&view.pending.unwrap().request_id, Scopes::phone(), false)
                .unwrap();
        };
        let (paired, ()) = tokio::join!(
            client::pair(&addr, &identity, PairingClient::Offer(offer), &request),
            approve
        );
        Host {
            listener,
            key: paired.unwrap().host_key.to_vec(),
            phone: phone.to_vec(),
            _dir: dir,
        }
    }

    async fn dial(&self, addresses: Vec<String>) -> Result<Arc<Link>, LinkError> {
        let route = PairedRoute {
            addresses,
            host_key: self.key.clone(),
        };
        connect_computer("mac".into(), self.phone.clone(), Some(route), None, AccountRoute::new()).await
    }
}

/// Passes bytes to `to` until told to go silent: the sockets stay open and
/// nothing arrives, as after a network change.
async fn proxy(to: String) -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let silent = Arc::new(AtomicBool::new(false));
    let quiet = silent.clone();
    tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            let far = TcpStream::connect(&to).await.unwrap();
            let (near_in, near_out) = near.into_split();
            let (far_in, far_out) = far.into_split();
            for (mut from, mut into) in [(near_in, far_out), (far_in, near_out)] {
                let quiet = quiet.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 16 * 1024];
                    while let Ok(n @ 1..) = from.read(&mut buffer).await {
                        if !quiet.load(Ordering::Acquire) && into.write_all(&buffer[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    (addr, silent)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_died_while_away_ends_at_once_and_a_live_one_stays() {
    let _one = ONE.lock().await;
    let host = Host::paired().await;
    let (addr, silent) = proxy(host.addr()).await;
    let link = host.dial(vec![addr]).await.unwrap();

    app_returned();
    network_changed();
    let ended = tokio::time::timeout(Duration::from_millis(2500), link.clone().closed()).await;
    assert!(ended.is_err(), "a link that answers stays: {ended:?}");

    silent.store(true, Ordering::Release);
    // What the app asks at every return mustn't make it wait like an upload.
    let asking = link.clone();
    tokio::spawn(async move { asking.call("ListHarnesses".into(), "{}".into()).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let started = Instant::now();
    app_returned();
    let reason = tokio::time::timeout(Duration::from_secs(10), link.clone().closed()).await;
    assert_eq!(reason.as_deref(), Ok("stale"));
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dial_stuck_on_the_old_network_starts_over_on_the_new_one() {
    let _one = ONE.lock().await;
    let host = Host::paired().await;
    let (addr, silent) = proxy(host.addr()).await;
    silent.store(true, Ordering::Release);
    let started = Instant::now();
    let change = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        silent.store(false, Ordering::Release);
        network_changed();
    };
    let (link, ()) = tokio::join!(host.dial(vec![addr]), change);
    link.unwrap();
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn coming_back_leaves_a_new_dial_alone_and_restarts_an_old_one() {
    let _one = ONE.lock().await;
    let runs = AtomicUsize::new(0);
    let attempt = || async {
        runs.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(2600)).await;
    };
    let wake = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        app_returned();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 1, "just begun");
        tokio::time::sleep(Duration::from_millis(2000)).await;
        app_returned();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 2, "begun before");
    };
    tokio::join!(until_fresh(attempt), wake);
}

/// A slow upload isn't taken for a dead link.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_gets_longer_to_be_answered() {
    let _one = ONE.lock().await;
    let host = Host::paired().await;
    let (addr, silent) = proxy(host.addr()).await;
    let link = host.dial(vec![addr]).await.unwrap();
    silent.store(true, Ordering::Release);
    let sending = link.clone();
    let chunk = serde_json::json!({ "data": "a".repeat(64 * 1024) }).to_string();
    tokio::spawn(async move { sending.call("UploadChunk".into(), chunk).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    app_returned();
    let ended = tokio::time::timeout(Duration::from_secs(4), link.clone().closed()).await;
    assert!(ended.is_err(), "{ended:?}");
    let reason = tokio::time::timeout(Duration::from_secs(8), link.clone().closed()).await;
    assert_eq!(reason.as_deref(), Ok("stale"));
}

/// An edge that serves `listing` (slowly, so callers overlap) or nothing.
async fn edge(listing: Arc<Mutex<Option<String>>>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (listing, counter) = (listing.clone(), counter.clone());
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 8192];
                let n = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
                let body = listing.lock().unwrap().clone();
                let (status, body) = match body {
                    Some(body) if request.starts_with("GET /account/devices") => {
                        counter.fetch_add(1, Ordering::SeqCst);
                        (200, body)
                    }
                    _ => (503, "{}".into()),
                };
                tokio::time::sleep(Duration::from_millis(100)).await;
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (url, reads)
}

fn listing(mac_key: &[u8], address: &str) -> String {
    use base64::Engine as _;
    let b64 = |key: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key);
    let me = crate::account_device_id(vec![7; 32]).unwrap();
    serde_json::json!({ "userId": "u", "devices": [
        { "deviceId": "mac", "kind": "computer", "publicKey": b64(mac_key), "addresses": [address] },
        { "deviceId": me, "kind": "phone", "publicKey": b64(&[1; 32]) },
    ]})
    .to_string()
}

fn online(account: &Arc<Account>) -> Arc<AccountRoute> {
    let route = AccountRoute::new();
    route.set(Some(account.clone()));
    route
}

/// The app dials the pairing at launch; the account says the computer is
/// online a moment later. Its addresses join the dial under way, which would
/// wait out a dead one otherwise.
#[tokio::test(flavor = "multi_thread")]
async fn the_account_s_ways_join_a_dial_under_way() {
    let _one = ONE.lock().await;
    let host = Host::paired().await;
    let (dead, silent) = proxy(host.addr()).await;
    silent.store(true, Ordering::Release);
    let (url, _) = edge(Arc::new(Mutex::new(Some(listing(&host.key, &host.addr()))))).await;
    let account = Account::dev(url, "u".into(), "o".into());
    let route = AccountRoute::new();
    let paired = PairedRoute { addresses: vec![dead], host_key: host.key.clone() };
    let started = Instant::now();
    let dial = connect_computer("mac".into(), host.phone.clone(), Some(paired), None, route.clone());
    let later = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        route.set(Some(account));
    };
    let (link, ()) = tokio::join!(dial, later);
    assert_eq!(link.unwrap().address(), host.addr());
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
}

/// The account's computers all dial at the same moment: one read between
/// them, and no pairing needed.
#[tokio::test(flavor = "multi_thread")]
async fn dials_share_one_read_of_the_directory() {
    let _one = ONE.lock().await;
    let host = Host::paired().await;
    let (url, reads) = edge(Arc::new(Mutex::new(Some(listing(&host.key, &host.addr()))))).await;
    let account = Account::dev(url, "u".into(), "o".into());
    let dial = || connect_computer("mac".into(), host.phone.clone(), None, Some(account.clone()), online(&account));
    // Two: what a host lets one device shake hands on at once.
    let (a, b) = tokio::join!(dial(), dial());
    for link in [a, b] {
        assert!(!link.unwrap().is_relay());
    }
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

/// F1-14 holds while racing: a pairing the account lists with another key is
/// never dialed, also when only an earlier reading says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_shadowed_pairing_is_never_dialed() {
    let _one = ONE.lock().await;
    let host = Host::paired().await;
    let trap = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let served = Arc::new(Mutex::new(Some(listing(&[9; 32], "127.0.0.1:1"))));
    let (url, _) = edge(served.clone()).await;
    let account = Account::dev(url, "u".into(), "o".into());
    let dial = || {
        let route = PairedRoute {
            addresses: vec![trap.local_addr().unwrap().to_string()],
            host_key: host.key.clone(),
        };
        connect_computer("mac".into(), host.phone.clone(), Some(route), Some(account.clone()), AccountRoute::new())
    };
    assert!(matches!(dial().await, Err(LinkError::Unreachable { .. })));
    *served.lock().unwrap() = None;
    account.inner.age_directory();
    assert!(matches!(dial().await, Err(LinkError::Unreachable { .. })));
    let knocked = tokio::time::timeout(Duration::from_millis(50), trap.accept()).await;
    assert!(knocked.is_err(), "it was dialed");
}
