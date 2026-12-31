//! The browser's way to another computer's `localhost`
//! (docs/design/cloud-computer.md, "Pages the session runs").
//!
//! A browser context whose HTTP proxy this is sees the other computer's
//! loopback as its own: `http://localhost:5173` keeps its address, so
//! cookies, OAuth redirects, a frontend's calls to `localhost:3001` and hot
//! reload work as they do there, and no port is taken here. Everything else
//! a page loads (fonts, a CDN) goes straight out from this computer.
//!
//! It listens on a loopback port of its own, one per computer, and answers
//! only who knows its password: the context Halterio made. It carries nothing
//! while no [`Lease`] is held: closing the last page closes the way.
use crate::mux::Stream;
use base64::Engine as _;
use bytes::Bytes;
use futures::future::BoxFuture;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode, Uri,
    body::Incoming,
    header::{self, HeaderMap, HeaderValue},
};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

type Body = UnsyncBoxBody<Bytes, hyper::Error>;

/// Connections one computer's browser may hold.
const MAX_CONNECTIONS: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const USERNAME: &str = "halterio";

/// What a page gets instead of a server that can't be reached. No dev server
/// answers it, so the browser tells "nothing there" from a page's own error
/// (Cloudflare's "origin is unreachable").
pub const UNREACHABLE: u16 = 523;

/// Opens a stream to a loopback port of the computer.
pub type Opener = Arc<dyn Fn(u16) -> BoxFuture<'static, anyhow::Result<Stream>> + Send + Sync>;

/// A running proxy; dropping it closes it and what it carries.
pub struct ComputerProxy {
    pub port: u16,
    pub password: String,
    shared: Arc<Shared>,
}
impl Drop for ComputerProxy {
    fn drop(&mut self) {
        self.shared.stop.cancel();
    }
}

/// Keeps a proxy open; the last one dropped ends what it carries.
pub struct Lease(Arc<Shared>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.leases.send_modify(|leases| *leases -= 1);
    }
}

struct Shared {
    port: u16,
    leases: tokio::sync::watch::Sender<usize>,
    open: Opener,
    /// The `Proxy-Authorization` that is let in.
    credentials: String,
    stop: CancellationToken,
}

impl ComputerProxy {
    pub async fn start(open: Opener, stop: CancellationToken) -> anyhow::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        // Two random UUIDs: 244 bits.
        let password = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(format!("{USERNAME}:{password}"));
        let shared = Arc::new(Shared {
            port,
            leases: tokio::sync::watch::Sender::new(0),
            open,
            credentials: format!("Basic {encoded}"),
            stop,
        });
        tokio::spawn(serve(listener, shared.clone()));
        Ok(Self {
            port,
            password,
            shared,
        })
    }

    pub fn lease(&self) -> Lease {
        self.shared.leases.send_modify(|leases| *leases += 1);
        Lease(self.shared.clone())
    }
}

async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            _ = shared.stop.cancelled() => return,
            accepted = listener.accept() => accepted,
        };
        let Ok((socket, _)) = accepted else {
            // Out of handles, say: the listener itself still works.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if *shared.leases.borrow() == 0 {
            continue;
        }
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let _ = socket.set_nodelay(true);
        let shared = shared.clone();
        tokio::spawn(async move {
            let permit = Arc::new(permit);
            let service = hyper::service::service_fn(|request| {
                let (shared, permit) = (shared.clone(), permit.clone());
                async move {
                    Ok::<_, Infallible>(match shared.answer(request, permit).await {
                        Ok(response) => response,
                        Err(error) => {
                            let status = StatusCode::from_u16(UNREACHABLE);
                            plain(status.unwrap_or(StatusCode::BAD_GATEWAY), error.to_string())
                        }
                    })
                }
            });
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder
                .timer(hyper_util::rt::TokioTimer::new())
                .preserve_header_case(true);
            tokio::select! {
                _ = shared.closed() => {}
                _ = builder
                    .serve_connection(TokioIo::new(socket), service)
                    .with_upgrades() => {}
            }
        });
    }
}

/// Where an address leads from a browser whose loopback is the computer's.
#[derive(Debug, PartialEq, Eq)]
enum Destination {
    /// This loopback port of the computer.
    Computer(u16),
    Internet(String, u16),
}

fn destination(uri: &Uri, default_port: Option<u16>) -> anyhow::Result<Destination> {
    let authority = uri
        .authority()
        .ok_or_else(|| anyhow::anyhow!("this is a proxy; it serves no pages of its own"))?;
    let port = authority
        .port_u16()
        .or(default_port)
        .ok_or_else(|| anyhow::anyhow!("the address has no port"))?;
    let host = authority.host().trim_end_matches('.').to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = host == "localhost"
        || host.ends_with(".localhost")
        || bare.parse::<IpAddr>().is_ok_and(is_this_computer);
    Ok(if loopback {
        Destination::Computer(port)
    } else {
        Destination::Internet(bare.to_owned(), port)
    })
}

fn is_this_computer(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    ip.is_loopback() || ip.is_unspecified()
}

/// Connect straight out. A public name that resolves to loopback would reach
/// this computer's own ports, which the page takes for the other one's.
async fn internet(host: &str, port: u16) -> anyhow::Result<TcpStream> {
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await?
        .filter(|address| !is_this_computer(address.ip()))
        .collect();
    anyhow::ensure!(!addresses.is_empty(), "{host} has no address to open");
    let socket = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addresses[..])).await??;
    let _ = socket.set_nodelay(true);
    Ok(socket)
}

trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

impl Shared {
    /// Stopped, or without a page left.
    async fn closed(&self) {
        let mut leases = self.leases.subscribe();
        tokio::select! {
            _ = self.stop.cancelled() => {}
            _ = leases.wait_for(|leases| *leases == 0) => {}
        }
    }

    async fn dial(&self, destination: Destination) -> anyhow::Result<Box<dyn Io>> {
        // A server there asking for a password at this proxy's own address
        // would look like the proxy asking.
        anyhow::ensure!(
            destination != Destination::Computer(self.port),
            "this port isn't opened for other computers"
        );
        Ok(match destination {
            Destination::Computer(port) => Box::new((self.open)(port).await?),
            Destination::Internet(host, port) => Box::new(internet(&host, port).await?),
        })
    }

    async fn answer(
        self: &Arc<Self>,
        mut request: Request<Incoming>,
        permit: Arc<tokio::sync::OwnedSemaphorePermit>,
    ) -> anyhow::Result<Response<Body>> {
        let known = request
            .headers()
            .get(header::PROXY_AUTHORIZATION)
            .is_some_and(|value| value.as_bytes() == self.credentials.as_bytes());
        if !known {
            let mut response = plain(
                StatusCode::PROXY_AUTHENTICATION_REQUIRED,
                "Only Halterio's browser uses this proxy.".into(),
            );
            response.headers_mut().insert(
                header::PROXY_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"Halterio\""),
            );
            return Ok(response);
        }
        if request.method() == Method::CONNECT {
            // WebSockets and https: the bytes are the page's and the server's.
            let mut server = self.dial(destination(request.uri(), None)?).await?;
            let upgrade = hyper::upgrade::on(&mut request);
            let shared = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let Ok(browser) = upgrade.await else { return };
                let mut browser = TokioIo::new(browser);
                tokio::select! {
                    _ = shared.closed() => {}
                    _ = tokio::io::copy_bidirectional(&mut browser, &mut server) => {}
                }
            });
            return Ok(Response::new(empty()));
        }
        anyhow::ensure!(
            request.uri().scheme_str() == Some("http"),
            "this is a proxy; it serves no pages of its own"
        );
        let server = self.dial(destination(request.uri(), Some(80))?).await?;
        strip_proxy_headers(request.headers_mut());
        let path = request.uri().path_and_query().map_or("/", |path| path.as_str());
        *request.uri_mut() = path.parse()?;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .preserve_header_case(true)
            .handshake(TokioIo::new(server))
            .await?;
        // Dropped with the response's body, or with a request nobody waits
        // for, so a closed tab ends the stream on the computer too.
        let connection = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
            let _ = connection.await;
        }));
        let mut response = sender.send_request(request).await?;
        strip_proxy_headers(response.headers_mut());
        Ok(response.map(|body| {
            Kept {
                body,
                _connection: connection,
            }
            .boxed_unsync()
        }))
    }
}

/// A response's body and the connection it comes over.
struct Kept {
    body: Incoming,
    _connection: tokio_util::task::AbortOnDropHandle<()>,
}
impl hyper::body::Body for Kept {
    type Data = Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, hyper::Error>>> {
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }
    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}

/// Headers of one hop. Hyper frames each side itself. Not a Connection
/// header's own list: a page's server never needs to be told of ours.
fn strip_proxy_headers(headers: &mut HeaderMap) {
    for name in [
        "proxy-authorization",
        "proxy-authenticate",
        "proxy-connection",
        "connection",
        "keep-alive",
        "transfer-encoding",
        "upgrade",
        "te",
        "trailer",
    ] {
        headers.remove(name);
    }
}

fn empty() -> Body {
    Full::new(Bytes::new())
        .map_err(|never: Infallible| match never {})
        .boxed_unsync()
}

fn plain(status: StatusCode, message: String) -> Response<Body> {
    let body = Full::new(Bytes::from(message))
        .map_err(|never: Infallible| match never {})
        .boxed_unsync();
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mux::{self, BoxIo, Connector};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The other computer: 5173 and 3001 answer there, on ports of this
    /// computer that a test can have.
    struct Computer(std::collections::HashMap<String, u16>);
    #[async_trait::async_trait]
    impl Connector for Computer {
        async fn connect(&self, service: &str) -> anyhow::Result<BoxIo> {
            let port = self.0.get(service).ok_or_else(|| anyhow::anyhow!("closed"))?;
            Ok(Box::new(TcpStream::connect(("127.0.0.1", *port)).await?))
        }
    }

    /// Answers every request with its own head, then echoes.
    async fn server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let head = head(&mut socket).await;
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nSet-Cookie: a=1\r\n\r\n{head}",
                        head.len()
                    );
                    let _ = socket.write_all(answer.as_bytes()).await;
                    let (mut read, mut write) = socket.split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                });
            }
        });
        port
    }

    async fn head(socket: &mut TcpStream) -> String {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            match socket.read_u8().await {
                Ok(byte) => head.push(byte),
                Err(_) => break,
            }
        }
        String::from_utf8(head).unwrap()
    }

    async fn proxy() -> (ComputerProxy, Lease) {
        let ports = [(5173, server().await), (3001, server().await)]
            .map(|(there, here)| (crate::ports::service_id(there), here));
        let stop = CancellationToken::new();
        let mux = mux::local(Arc::new(Computer(ports.into())), stop.clone());
        let open: Opener = Arc::new(move |port| {
            let mux = mux.clone();
            Box::pin(async move { mux.open(&crate::ports::service_id(port), false).await })
        });
        let proxy = ComputerProxy::start(open, stop).await.unwrap();
        let lease = proxy.lease();
        (proxy, lease)
    }

    fn browser(proxy: &ComputerProxy, password: &str) -> reqwest::Client {
        let through = reqwest::Proxy::all(format!("http://127.0.0.1:{}", proxy.port))
            .unwrap()
            .basic_auth(USERNAME, password);
        reqwest::Client::builder().proxy(through).build().unwrap()
    }

    #[tokio::test]
    async fn localhost_is_the_other_computers_with_its_own_address() {
        let (proxy, _lease) = proxy().await;
        let browser = browser(&proxy, &proxy.password);
        for (url, host) in [
            ("http://localhost:5173/a?b=1", "localhost:5173"),
            ("http://127.0.0.1:3001/a?b=1", "127.0.0.1:3001"),
        ] {
            let response = browser
                .get(url)
                .header("origin", "http://localhost:5173")
                .send()
                .await
                .unwrap();
            assert_eq!(response.headers()["set-cookie"], "a=1");
            let seen = response.text().await.unwrap().to_ascii_lowercase();
            assert!(seen.starts_with("get /a?b=1 http/1.1\r\n"), "{seen}");
            assert!(seen.contains(&format!("host: {host}\r\n")), "{seen}");
            assert!(seen.contains("origin: http://localhost:5173\r\n"), "{seen}");
            assert!(!seen.contains("proxy-"), "the password stays here: {seen}");
        }
        // Nothing there: an error, never this computer's port. Nor its own.
        for port in [9, proxy.port] {
            let url = format!("http://localhost:{port}/");
            let closed = browser.get(url).send().await.unwrap();
            assert_eq!(closed.status(), UNREACHABLE);
        }
    }

    #[tokio::test]
    async fn only_who_knows_the_password_gets_through() {
        let (proxy, _lease) = proxy().await;
        let stranger = browser(&proxy, "guess");
        let refused = stranger.get("http://localhost:5173/").send().await.unwrap();
        assert_eq!(refused.status(), 407);
        let mut socket = TcpStream::connect(("127.0.0.1", proxy.port)).await.unwrap();
        socket
            .write_all(b"CONNECT localhost:5173 HTTP/1.1\r\nHost: localhost:5173\r\n\r\n")
            .await
            .unwrap();
        assert!(head(&mut socket).await.starts_with("HTTP/1.1 407"));
        // Asked for a page itself, as a website guessing ports would.
        let direct = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://127.0.0.1:{}/", proxy.port);
        assert_eq!(direct.get(url).send().await.unwrap().status(), 407);
    }

    #[tokio::test]
    async fn a_tunnel_carries_both_ways_and_ends_with_the_last_page() {
        let (proxy, lease) = proxy().await;
        let another = proxy.lease();
        let basic = base64::engine::general_purpose::STANDARD
            .encode(format!("{USERNAME}:{}", proxy.password));
        let mut socket = TcpStream::connect(("127.0.0.1", proxy.port)).await.unwrap();
        let connect = format!(
            "CONNECT localhost:5173 HTTP/1.1\r\nHost: localhost:5173\r\nProxy-Authorization: Basic {basic}\r\n\r\n"
        );
        socket.write_all(connect.as_bytes()).await.unwrap();
        assert!(head(&mut socket).await.starts_with("HTTP/1.1 200"));
        socket.write_all(b"GET /hmr HTTP/1.1\r\n\r\n").await.unwrap();
        assert!(head(&mut socket).await.starts_with("HTTP/1.1 200"));
        let mut rest = [0; b"GET /hmr HTTP/1.1\r\n\r\nping".len()];
        socket.write_all(b"ping").await.unwrap();
        socket.read_exact(&mut rest).await.unwrap();
        assert!(rest.ends_with(b"ping"));
        drop(lease);
        socket.write_all(b"pong").await.unwrap();
        socket.read_exact(&mut rest[..4]).await.unwrap();
        drop(another);
        let ended = tokio::time::timeout(Duration::from_secs(5), socket.read_u8()).await;
        assert!(ended.expect("the tunnel ends").is_err());
        // Closed until a page opens again, at the same port.
        let browser = browser(&proxy, &proxy.password);
        assert!(browser.get("http://localhost:5173/").send().await.is_err());
        let _lease = proxy.lease();
        let open = browser.get("http://localhost:5173/").send().await.unwrap();
        assert_eq!(open.status(), 200);
    }

    #[test]
    fn every_name_of_loopback_is_the_computers() {
        let to = |url: &str| destination(&url.parse().unwrap(), Some(80)).unwrap();
        for host in [
            "localhost", "LOCALHOST", "localhost.", "app.localhost", "127.0.0.1", "127.1.2.3",
            "0.0.0.0", "[::1]", "[::ffff:127.0.0.1]",
        ] {
            assert_eq!(to(&format!("http://{host}:8080/")), Destination::Computer(8080), "{host}");
        }
        assert_eq!(to("http://localhost/"), Destination::Computer(80));
        for host in ["example.com", "localhost.example.com", "192.168.1.4"] {
            assert_eq!(
                to(&format!("http://{host}/")),
                Destination::Internet(host.into(), 80)
            );
        }
        assert!(destination(&"/page".parse().unwrap(), Some(80)).is_err());
    }

    #[tokio::test]
    async fn a_public_name_for_loopback_leads_nowhere() {
        // Resolved as any name would be; its only addresses are loopback.
        let refused = internet("localhost", 80).await.err().unwrap();
        assert!(refused.to_string().contains("no address"), "{refused}");
    }
}
