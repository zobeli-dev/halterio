//! "Connect with Linear": OAuth 2.0 with PKCE, so no client secret ships in
//! the app. The engine opens a loopback listener, the app opens Linear's
//! consent page in the browser, Linear redirects back to
//! `http://localhost:<port>/linear/callback`, and the engine trades the code
//! for an access token (24 hours) and a refresh token, which it renews.
//!
//! It uses Halterio's public Linear OAuth application ([`CLIENT_ID`]; a client
//! id isn't a secret). `HALTERIO_LINEAR_CLIENT_ID`, at run time or build time,
//! points it at another one, whose callback URL must be registered exactly as
//! [`redirect_uri`] prints it.

use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::pkce;

const AUTHORIZE: &str = "https://linear.app/oauth/authorize";
const TOKEN: &str = "https://api.linear.app/oauth/token";
const REVOKE: &str = "https://api.linear.app/oauth/revoke";
/// Halterio's Linear OAuth application (public, so other workspaces can
/// authorize it).
const CLIENT_ID: &str = "7782b9240e1660380953721664f27c22";
const CLIENT_ID_ENV: &str = "HALTERIO_LINEAR_CLIENT_ID";
const PORT_ENV: &str = "HALTERIO_LINEAR_REDIRECT_PORT";
const DEFAULT_PORT: u16 = 41872;
/// Read issues, and comment on them (the triage template does).
const SCOPES: &str = "read,comments:create";
/// How long the browser has to come back.
pub(crate) const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) fn client_id() -> String {
    std::env::var(CLIENT_ID_ENV)
        .ok()
        .or_else(|| option_env!("HALTERIO_LINEAR_CLIENT_ID").map(str::to_string))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| CLIENT_ID.to_string())
}

fn port() -> u16 {
    std::env::var(PORT_ENV)
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

/// The callback URL to register in the Linear OAuth application.
pub(crate) fn redirect_uri() -> String {
    format!("http://localhost:{}/linear/callback", port())
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires_at: DateTime<Utc>,
}

impl Tokens {
    pub(crate) fn header(&self) -> String {
        format!("Bearer {}", self.access)
    }

    /// Renew a few minutes early.
    pub(crate) fn stale(&self, now: DateTime<Utc>) -> bool {
        self.expires_at - now < TimeDelta::minutes(5)
    }
}

/// A started sign-in: the listener is already bound, so the browser can't
/// arrive before it.
pub(crate) struct PendingLogin {
    listener: tokio::net::TcpListener,
    verifier: String,
    state: String,
    client_id: String,
    redirect: String,
}

/// Bind the callback listener and build the consent URL.
pub(crate) async fn start() -> Result<(String, PendingLogin), String> {
    let client_id = client_id();
    let port = port();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| {
            format!("Port {port} for Linear's sign-in is in use ({e}). Use an API key instead.")
        })?;
    let verifier = pkce::random();
    let challenge = pkce::challenge(&verifier);
    let state = pkce::random();
    let redirect = redirect_uri();
    let url = reqwest::Url::parse_with_params(
        AUTHORIZE,
        &[
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("state", state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("prompt", "consent"),
        ],
    )
    .map_err(|e| e.to_string())?
    .to_string();
    Ok((
        url,
        PendingLogin {
            listener,
            verifier,
            state,
            client_id,
            redirect,
        },
    ))
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Halterio</title>\
<body style=\"font:15px -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:90vh;color:#333\">\
<div style=\"text-align:center\"><h2 style=\"font-weight:600\">Linear is connected</h2>\
<p>You can close this tab and go back to Halterio.</p></div>";

fn failed_page(message: &str) -> String {
    let message = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><meta charset=utf-8><title>Halterio</title>\
<body style=\"font:15px -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:90vh;color:#333\">\
<div style=\"text-align:center\"><h2 style=\"font-weight:600\">Linear wasn't connected</h2><p>{message}</p></div>"
    )
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The callback's query, from a request's first line.
pub(crate) fn callback_params(request: &str) -> Option<Vec<(String, String)>> {
    let target = request.lines().next()?.split_whitespace().nth(1)?;
    let url = reqwest::Url::parse(&format!("http://localhost{target}")).ok()?;
    (url.path() == "/linear/callback").then(|| {
        url.query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    })
}

impl PendingLogin {
    /// Wait for the browser, then trade the code for tokens.
    pub(crate) async fn finish(self) -> Result<Tokens, String> {
        let code = tokio::time::timeout(LOGIN_TIMEOUT, async {
            loop {
                let (mut stream, _) = self.listener.accept().await.map_err(|e| e.to_string())?;
                let mut buf = vec![0u8; 8192];
                let n = match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
                    .await
                {
                    Ok(Ok(n)) => n,
                    _ => continue,
                };
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let Some(params) = callback_params(&request) else {
                    // A favicon or a stray request.
                    respond(&mut stream, "404 Not Found", "").await;
                    continue;
                };
                let get = |key: &str| {
                    params
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.clone())
                };
                if let Some(error) = get("error") {
                    let message = get("error_description").unwrap_or(error);
                    respond(&mut stream, "200 OK", &failed_page(&message)).await;
                    return Err(format!("Linear: {message}"));
                }
                if get("state").as_deref() != Some(self.state.as_str()) {
                    respond(
                        &mut stream,
                        "400 Bad Request",
                        &failed_page(
                            "This sign-in link is out of date. Start again from Halterio.",
                        ),
                    )
                    .await;
                    continue;
                }
                let Some(code) = get("code") else {
                    respond(
                        &mut stream,
                        "400 Bad Request",
                        &failed_page("Linear sent no code."),
                    )
                    .await;
                    continue;
                };
                respond(&mut stream, "200 OK", DONE_PAGE).await;
                return Ok::<String, String>(code);
            }
        })
        .await
        .map_err(|_| "The sign-in timed out. Try again.".to_string())??;
        exchange(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect.as_str()),
            ("client_id", self.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ])
        .await
    }
}

async fn exchange(form: &[(&str, &str)]) -> Result<Tokens, String> {
    let response = reqwest::Client::new()
        .post(TOKEN)
        .form(form)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Linear didn't answer: {e}"))?;
    let status = response.status();
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Linear sent an unreadable reply: {e}"))?;
    parse_tokens(&body, Utc::now()).ok_or_else(|| {
        let reason = body["error_description"]
            .as_str()
            .or_else(|| body["error"].as_str())
            .unwrap_or("no token");
        format!("Linear refused the sign-in ({status}): {reason}")
    })
}

pub(crate) fn parse_tokens(body: &serde_json::Value, now: DateTime<Utc>) -> Option<Tokens> {
    Some(Tokens {
        access: body["access_token"].as_str()?.to_string(),
        refresh: body["refresh_token"].as_str().map(str::to_string),
        expires_at: now + TimeDelta::seconds(body["expires_in"].as_i64().unwrap_or(86_399)),
    })
}

/// A new access (and refresh) token.
pub(crate) async fn refresh(refresh_token: &str) -> Result<Tokens, String> {
    let client_id = client_id();
    exchange(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id.as_str()),
    ])
    .await
}

/// Best effort, on disconnect.
pub(crate) async fn revoke(token: &str) {
    let _ = reqwest::Client::new()
        .post(REVOKE)
        .form(&[("token", token)])
        .timeout(Duration::from_secs(15))
        .send()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requests_parse() {
        let params = callback_params(
            "GET /linear/callback?code=abc&state=x%2By HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .unwrap();
        assert_eq!(params[0], ("code".into(), "abc".into()));
        assert_eq!(params[1], ("state".into(), "x+y".into()));
        assert!(callback_params("GET /favicon.ico HTTP/1.1\r\n").is_none());
    }

    #[test]
    fn token_replies_parse() {
        let now = Utc::now();
        let tokens = parse_tokens(
            &serde_json::json!({ "access_token": "a", "refresh_token": "r", "expires_in": 3600 }),
            now,
        )
        .unwrap();
        assert_eq!(tokens.header(), "Bearer a");
        assert!(!tokens.stale(now));
        assert!(tokens.stale(now + TimeDelta::minutes(56)));
        assert!(parse_tokens(&serde_json::json!({ "error": "invalid_grant" }), now).is_none());
    }

    #[tokio::test]
    async fn the_browser_callback_hands_over_the_code() {
        // SAFETY: tests in this module set these before any reader runs.
        unsafe {
            std::env::set_var(CLIENT_ID_ENV, "test-client");
            std::env::set_var(PORT_ENV, "41873");
        }
        let (url, pending) = start().await.unwrap();
        assert!(url.starts_with("https://linear.app/oauth/authorize?client_id=test-client"));
        assert!(url.contains("code_challenge_method=S256"));
        let state = reqwest::Url::parse(&url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        // The exchange itself needs Linear; check the hand-over up to it.
        let finish = tokio::spawn(pending.finish());
        let page = reqwest::get(format!(
            "http://127.0.0.1:41873/linear/callback?state={}&error=access_denied&error_description=You%20said%20no",
            state
        ))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
        assert!(page.contains("wasn't connected"));
        let err = finish.await.unwrap().unwrap_err();
        assert_eq!(err, "Linear: You said no");
    }
}
