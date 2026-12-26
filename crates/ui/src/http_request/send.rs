//! Sending a request from this computer. Preview routes
//! (`<device>.<service>.localhost:<proxy port>`, the addresses a session's
//! Servers list gives) are resolved to loopback here, so they reach the
//! preview proxy, which forwards to the dev server on whichever computer it
//! runs (remote and Cloud computers included), the same way the browser tab
//! reaches it. Redirects are never followed: the tab shows them.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

use super::model::{BODY_MAX_BYTES, Prepared, ResponseSummary};

const TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A failed send, as the tab shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendError(pub String);

/// `localhost`, `*.localhost` or a loopback address: sent directly, never
/// through a system proxy, and the names resolved to 127.0.0.1.
fn local_name(url: &url::Url) -> Option<String> {
    match url.host()? {
        url::Host::Domain(host) => {
            let host = host.to_ascii_lowercase();
            (host == "localhost" || host.ends_with(".localhost")).then_some(host)
        }
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => None,
    }
}

fn client_for(url: &url::Url) -> reqwest::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        // Show what the server sent, not a decoded copy.
        .no_gzip();
    if crate::browser::model::loopback(url) {
        builder = builder.no_proxy();
    }
    if let Some(host) = local_name(url) {
        // The port comes from the address; this only answers the lookup.
        // Both loopbacks: a dev server started by Node on macOS (Vite,
        // SvelteKit, Astro…) often listens on [::1] only.
        builder = builder.resolve_to_addrs(
            &host,
            &[
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
            ],
        );
    }
    builder.build()
}

/// Send `request` and read at most [`BODY_MAX_BYTES`] of the body. Runs on
/// Tokio (`gpui_tokio::Tokio::spawn`).
pub async fn send(request: Prepared) -> Result<ResponseSummary, SendError> {
    let host = request
        .url
        .host_str()
        .map(|host| match request.url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        })
        .unwrap_or_default();
    let fail = |err: reqwest::Error| SendError(describe(&host, err));
    let client = client_for(&request.url).map_err(fail)?;
    let mut builder = client
        .request(request.method, request.url)
        .headers(request.headers);
    if let Some(body) = request.body {
        builder = builder.body(body);
    }
    let started = Instant::now();
    let mut response = builder.send().await.map_err(fail)?;
    let status = response.status();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let mut body = Vec::new();
    let mut truncated = false;
    // Once the status and headers are in, a body that fails or times out
    // (a stream that never ends, a connection closed early) still shows
    // what came, marked incomplete.
    let mut incomplete = false;
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(err) => {
                crate::user_error::log("read the response body", &err.without_url());
                incomplete = true;
                break;
            }
        };
        let room = BODY_MAX_BYTES - body.len();
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(ResponseSummary {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().to_string(),
        elapsed: started.elapsed(),
        size: body.len(),
        truncated,
        incomplete,
        headers,
        body,
    })
}

/// "Couldn’t …" for the tab. The raw error goes to the log without its
/// address (a query string can carry a token); headers are never in it.
fn describe(host: &str, err: reqwest::Error) -> String {
    let err = err.without_url();
    crate::user_error::log("send the request", &err);
    if err.is_timeout() {
        crate::user_error::sentence("send the request", &crate::user_error::Cause::TimedOut)
    } else if err.is_connect() {
        format!("Couldn’t connect to {host}. Check that the server is running.")
    } else if err.is_body() || err.is_decode() {
        "Couldn’t read the whole response: the connection closed.".into()
    } else {
        crate::user_error::sentence("send the request", &crate::user_error::Cause::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_request::model::{RequestSpec, prepare};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A one-request-per-connection HTTP/1.1 server on loopback: it answers
    /// every request with `respond(request head and body)`.
    async fn serve(
        respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        serve_on(listener, respond)
    }

    fn serve_on(
        listener: tokio::net::TcpListener,
        respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let port = listener.local_addr().unwrap().port();
        let (seen, rx) = tokio::sync::mpsc::unbounded_channel();
        let respond = std::sync::Arc::new(respond);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let respond = respond.clone();
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    // Read the head, then as much body as Content-Length says.
                    loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&raw).to_string();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let length = text[..end]
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if raw.len() >= end + 4 + length {
                                break;
                            }
                        }
                    }
                    let request = String::from_utf8_lossy(&raw).to_string();
                    let _ = seen.send(request.clone());
                    let _ = socket.write_all(&respond(&request)).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (port, rx)
    }

    fn reply(status: &str, headers: &[&str], body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for header in headers {
            out.push_str(header);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        let mut out = out.into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn spec(method: &str, url: String, headers: &str, body: &str) -> RequestSpec {
        RequestSpec {
            method: method.into(),
            url,
            headers: headers.into(),
            body: body.into(),
        }
    }

    #[test]
    fn a_post_reaches_a_preview_route_with_its_headers_and_body() {
        runtime().block_on(async {
            let (port, mut seen) = serve(|_| {
                reply(
                    "201 Created",
                    &["Content-Type: application/json", "Set-Cookie: s=1"],
                    br#"{"id":7}"#,
                )
            })
            .await;
            // A preview route's name resolves to loopback; the server sees
            // the route's Host, which is how the preview proxy picks the
            // dev server.
            let request = prepare(&spec(
                "POST",
                format!("api.fieldnotes.localhost:{port}/users"),
                "Content-Type: application/json\nAuthorization: Bearer t",
                r#"{"name":"Ada"}"#,
            ))
            .unwrap();
            let response = send(request).await.unwrap();
            assert_eq!(response.status_line(), "201 Created");
            assert_eq!(response.header("set-cookie"), Some("s=1"));
            assert_eq!(response.pretty_body(), "{\n  \"id\": 7\n}");
            assert_eq!(response.size, 8);
            let request = seen.recv().await.unwrap();
            assert!(request.starts_with("POST /users HTTP/1.1\r\n"), "{request}");
            let lower = request.to_ascii_lowercase();
            assert!(
                lower.contains(&format!("host: api.fieldnotes.localhost:{port}")),
                "{request}"
            );
            assert!(lower.contains("authorization: bearer t"), "{request}");
            assert!(request.ends_with(r#"{"name":"Ada"}"#), "{request}");
        });
    }

    #[test]
    fn a_redirect_is_returned_not_followed() {
        runtime().block_on(async {
            let (port, mut seen) =
                serve(|_| reply("302 Found", &["Location: /elsewhere"], b"")).await;
            let response =
                send(prepare(&spec("GET", format!("127.0.0.1:{port}/old"), "", "")).unwrap())
                    .await
                    .unwrap();
            assert_eq!(response.status, 302);
            let base = url::Url::parse(&format!("http://127.0.0.1:{port}/old")).unwrap();
            assert_eq!(
                response.redirect_target(&base).unwrap().path(),
                "/elsewhere"
            );
            seen.recv().await.unwrap();
            // Only the one request: nothing went to /elsewhere.
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(seen.try_recv().is_err());
        });
    }

    #[test]
    fn a_large_body_is_cut_at_one_megabyte() {
        runtime().block_on(async {
            let big = vec![b'a'; BODY_MAX_BYTES + 5000];
            let (port, _seen) =
                serve(move |_| reply("200 OK", &["Content-Type: text/plain"], &big)).await;
            let response =
                send(prepare(&spec("GET", format!("localhost:{port}/"), "", "")).unwrap())
                    .await
                    .unwrap();
            assert!(response.truncated);
            assert_eq!(response.size, BODY_MAX_BYTES);
            assert_eq!(response.body.len(), BODY_MAX_BYTES);
        });
    }

    #[test]
    fn localhost_reaches_a_server_listening_on_ipv6_loopback_only() {
        runtime().block_on(async {
            // Node dev servers on macOS often bind [::1] only.
            let Ok(listener) = tokio::net::TcpListener::bind("[::1]:0").await else {
                eprintln!("no IPv6 loopback here; skipped");
                return;
            };
            let (port, mut seen) = serve_on(listener, |_| reply("200 OK", &[], b"v6"));
            let response =
                send(prepare(&spec("GET", format!("localhost:{port}/x"), "", "")).unwrap())
                    .await
                    .unwrap();
            assert_eq!(response.status, 200);
            assert_eq!(response.body, b"v6");
            seen.recv().await.unwrap();
        });
    }

    #[test]
    fn a_body_cut_short_keeps_the_status_headers_and_what_was_read() {
        runtime().block_on(async {
            // Promises 100 bytes, sends 9, closes.
            let (port, _seen) = serve(|_| {
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nX-Kind: stream\r\n\r\npartial!!".to_vec()
            })
            .await;
            let response =
                send(prepare(&spec("GET", format!("127.0.0.1:{port}/"), "", "")).unwrap())
                    .await
                    .unwrap();
            assert_eq!(response.status, 200);
            assert!(response.incomplete);
            assert!(!response.truncated);
            assert_eq!(response.header("x-kind"), Some("stream"));
            assert_eq!(response.body, b"partial!!");
        });
    }

    #[test]
    fn a_closed_port_says_the_server_isnt_running() {
        runtime().block_on(async {
            let port = {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                listener.local_addr().unwrap().port()
            };
            let err = send(
                prepare(&spec(
                    "GET",
                    format!("127.0.0.1:{port}/?token=secret"),
                    "",
                    "",
                ))
                .unwrap(),
            )
            .await
            .unwrap_err();
            assert_eq!(
                err.0,
                format!("Couldn’t connect to 127.0.0.1:{port}. Check that the server is running.")
            );
            assert!(!err.0.contains("secret"));
        });
    }
}
