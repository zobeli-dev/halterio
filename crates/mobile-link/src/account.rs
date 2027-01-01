//! Signing in to Halterio on the phone (docs/design/mobile-app.md §4.10).
//!
//! Signed in, the phone is one more device of the account, as a computer or
//! the web app is: it reads the account's computers from the registry room,
//! reaches each over the account relay, and manages Cloud computers through
//! the edge. Nothing here needs a paired computer.
//!
//! - **Sign-in** is WorkOS AuthKit in the system browser sheet, with PKCE:
//!   [`begin_sign_in`] makes the page to open (the edge adds its own client
//!   id), the edge hands the code back through `halterio://auth/callback`
//!   ([`sign_in_code`]), and [`finish_sign_in`] exchanges it with the
//!   verifier, which never left the phone.
//! - **Tokens** stay with the platform (Keychain, Keystore): an [`Account`]
//!   takes the pair in and reports every rotation through
//!   [`AccountListener`]. WorkOS refresh tokens are single use, so every
//!   refresh is single-flight and runs to its end even when its caller gave
//!   up waiting.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::account_devices::RegistryMirror;
use crate::{Link, LinkError, RUNTIME, on_runtime};

/// Refresh this long before the access token's `exp`.
const EARLY_REFRESH_SECS: i64 = 60;
/// Where the edge sends a finished sign-in (edge/src/auth-routes.ts).
const CALLBACK: &str = "halterio://auth/callback";

// MARK: HTTP

static CLIENT: Mutex<Option<reqwest::Client>> = Mutex::new(None);

pub(crate) fn http() -> reqwest::Client {
    lock(&CLIENT)
        .get_or_insert_with(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .build()
                .expect("reqwest client")
        })
        .clone()
}

/// Let go of the kept connections: after a network change, or a while away,
/// they may be dead, and a request on a dead one waits out its whole timeout.
/// Requests under way keep the client they have.
pub(crate) fn forget_connections() {
    *lock(&CLIENT) = None;
}

pub(crate) fn endpoint(edge_url: &str, path: &str) -> String {
    format!("{}/{path}", edge_url.trim_end_matches('/'))
}

pub(crate) fn network(err: reqwest::Error) -> EdgeFailure {
    tracing::debug!(error = %err, "account: request failed");
    EdgeFailure::Network {
        timed_out: err.is_timeout(),
    }
}

/// How a request to the edge failed.
#[derive(Debug)]
pub(crate) enum EdgeFailure {
    /// Nothing answered.
    Network { timed_out: bool },
    /// The edge answered with an error. Both shapes are read: `{error,
    /// message}` (Cloud) and `{error}` (auth, rooms).
    Status {
        status: u16,
        code: String,
        message: Option<String>,
        /// The whole answer: some refusals say more beside these two.
        body: serde_json::Value,
    },
}

impl EdgeFailure {
    /// The edge refused the request itself, rather than failing to serve it.
    pub(crate) fn is_refusal(&self) -> bool {
        matches!(self, EdgeFailure::Status { status, .. }
            if (400..500).contains(status) && !matches!(status, 408 | 429))
    }
}

impl From<EdgeFailure> for LinkError {
    fn from(failure: EdgeFailure) -> Self {
        match failure {
            EdgeFailure::Network { timed_out: true } => LinkError::Unreachable {
                message: "Halterio took too long to answer.".into(),
            },
            EdgeFailure::Network { timed_out: false } => LinkError::Unreachable {
                message: "Can’t reach Halterio. Check the connection.".into(),
            },
            failure @ EdgeFailure::Status { .. } if !failure.is_refusal() => {
                LinkError::Unreachable {
                    message: "Halterio is having trouble. Try again in a moment.".into(),
                }
            }
            EdgeFailure::Status {
                code,
                message,
                body,
                ..
            } => LinkError::Refused {
                message: crate::cloud_use::agent_maximum_text(&body).unwrap_or_else(|| {
                    crate::account_cloud::refusal_text(&code, message.as_deref())
                }),
                code,
            },
        }
    }
}

/// A reply the edge sent: its JSON on success, else how it failed.
pub(crate) async fn reply(response: reqwest::Response) -> Result<serde_json::Value, EdgeFailure> {
    let status = response.status();
    let body = response.bytes().await.map_err(network)?;
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    if status.is_success() {
        return Ok(value);
    }
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let code = text("error").unwrap_or_else(|| "failed".into());
    tracing::debug!(status = status.as_u16(), %code, "account: the edge refused");
    Err(EdgeFailure::Status {
        status: status.as_u16(),
        code,
        message: text("message"),
        body: value,
    })
}

pub(crate) async fn send(
    request: reqwest::RequestBuilder,
) -> Result<serde_json::Value, EdgeFailure> {
    reply(request.send().await.map_err(network)?).await
}

fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).expect("the OS random source");
    URL_SAFE_NO_PAD.encode(buffer)
}

// MARK: Sign-in

/// A sign-in on its way: open `url` in the system browser sheet with the
/// callback scheme `halterio`, then pass what comes back to
/// [`sign_in_code`] with `state` and [`finish_sign_in`] with `verifier`.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SignInRequest {
    pub url: String,
    pub state: String,
    pub verifier: String,
}

/// Start a sign-in against the edge at `edge_url`.
#[uniffi::export]
pub fn begin_sign_in(edge_url: String) -> SignInRequest {
    // RFC 7636: 32 random bytes, and their SHA-256 as the challenge.
    let verifier = random_token(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_token(16);
    SignInRequest {
        url: format!(
            "{}?state={state}&challenge={challenge}",
            endpoint(&edge_url, "auth/mobile/start")
        ),
        state,
        verifier,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 3 <= bytes.len() => match std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                Some(byte) => {
                    out.push(byte);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The code in the URL a sign-in came back with
/// (`halterio://auth/callback?state=…&code=…`). `state` is the one
/// [`begin_sign_in`] made: a callback for another sign-in, or one somebody
/// else made up, is refused.
#[uniffi::export]
pub fn sign_in_code(callback_url: String, state: String) -> Result<String, LinkError> {
    let failed = |message: &str| LinkError::Failed {
        message: message.into(),
    };
    let (address, query) = callback_url
        .split_once('?')
        .ok_or_else(|| failed("Sign-in didn’t finish. Try again."))?;
    if address.trim_end_matches('/') != CALLBACK {
        return Err(failed("Sign-in didn’t finish. Try again."));
    }
    let query = query.split('#').next().unwrap_or(query);
    let mut code = None;
    let mut returned_state = None;
    let mut error = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match percent_decode(key).as_str() {
            "code" => code = Some(percent_decode(value)),
            "state" => returned_state = Some(percent_decode(value)),
            "error" => error = Some(percent_decode(value)),
            _ => {}
        }
    }
    if state.is_empty() || returned_state.as_deref() != Some(state.as_str()) {
        return Err(failed(
            "That sign-in isn’t the one this app started. Try again.",
        ));
    }
    if error.is_some() {
        return Err(failed("Sign-in was not completed."));
    }
    code.filter(|code| !code.is_empty())
        .ok_or_else(|| failed("Sign-in didn’t finish. Try again."))
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountUser {
    pub id: String,
    pub email: String,
    /// First and last name, when the account has them.
    pub name: Option<String>,
}

/// A workspace (a WorkOS organization) the person belongs to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountOrg {
    pub id: String,
    pub name: String,
}

/// The pair the platform keeps in its Keychain or Keystore.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountTokens {
    pub access_token: String,
    pub refresh_token: String,
}

/// A finished sign-in: who, the (not yet workspace-scoped) tokens, and the
/// workspaces to choose from. None means the person makes one
/// ([`create_workspace`]).
#[derive(Debug, Clone, uniffi::Record)]
pub struct SignedIn {
    pub user: AccountUser,
    pub tokens: AccountTokens,
    pub orgs: Vec<AccountOrg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireUser {
    id: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    first_name: Option<String>,
    #[serde(default)]
    last_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTokens {
    access_token: String,
    refresh_token: String,
}

async fn list_orgs(edge_url: &str, access_token: &str) -> Result<Vec<AccountOrg>, LinkError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireOrg {
        organization_id: String,
        #[serde(default)]
        name: String,
    }
    #[derive(Deserialize)]
    struct Orgs {
        orgs: Vec<WireOrg>,
    }
    let value = send(
        http()
            .get(endpoint(edge_url, "auth/orgs"))
            .bearer_auth(access_token),
    )
    .await?;
    let orgs: Orgs = serde_json::from_value(value).map_err(malformed)?;
    Ok(orgs
        .orgs
        .into_iter()
        .map(|org| AccountOrg {
            id: org.organization_id,
            name: org.name,
        })
        .collect())
}

pub(crate) fn malformed(err: serde_json::Error) -> LinkError {
    tracing::warn!(error = %err, "account: unexpected reply");
    LinkError::Failed {
        message: "Halterio answered in a way this app doesn’t understand. Update the app.".into(),
    }
}

/// Exchange the code a sign-in came back with, and list the person's
/// workspaces.
#[uniffi::export]
pub async fn finish_sign_in(
    edge_url: String,
    code: String,
    verifier: String,
) -> Result<SignedIn, LinkError> {
    on_runtime(async move {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Exchange {
            user: WireUser,
            #[serde(flatten)]
            tokens: WireTokens,
        }
        let value = send(
            http()
                .post(endpoint(&edge_url, "auth/exchange"))
                .json(&serde_json::json!({ "code": code.trim(), "codeVerifier": verifier })),
        )
        .await
        .map_err(|failure| {
            if failure.is_refusal() {
                // A spent or expired code: start over.
                LinkError::Failed {
                    message: "Sign-in expired before it finished. Try again.".into(),
                }
            } else {
                failure.into()
            }
        })?;
        let exchange: Exchange = serde_json::from_value(value).map_err(malformed)?;
        let orgs = list_orgs(&edge_url, &exchange.tokens.access_token).await?;
        let name = [exchange.user.first_name, exchange.user.last_name]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(SignedIn {
            user: AccountUser {
                id: exchange.user.id,
                email: exchange.user.email.unwrap_or_default(),
                name: (!name.is_empty()).then_some(name),
            },
            tokens: AccountTokens {
                access_token: exchange.tokens.access_token,
                refresh_token: exchange.tokens.refresh_token,
            },
            orgs,
        })
    })
    .await
}

/// Make the person's first workspace (1 to 80 characters); they become its
/// admin. `access_token` is the one [`finish_sign_in`] returned.
#[uniffi::export]
pub async fn create_workspace(
    edge_url: String,
    access_token: String,
    name: String,
) -> Result<AccountOrg, LinkError> {
    on_runtime(async move {
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(LinkError::Failed {
                message: "A workspace name is 1 to 80 characters.".into(),
            });
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Created {
            organization_id: String,
        }
        let value = send(
            http()
                .post(endpoint(&edge_url, "auth/orgs"))
                .bearer_auth(access_token)
                .json(&serde_json::json!({ "name": name })),
        )
        .await?;
        let created: Created = serde_json::from_value(value).map_err(malformed)?;
        Ok(AccountOrg {
            id: created.organization_id,
            name,
        })
    })
    .await
}

// MARK: Tokens

/// The claims this app reads from an access token, unverified: the edge is
/// the one that checks it.
#[derive(Debug, Default, Deserialize)]
struct Claims {
    #[serde(default)]
    exp: Option<f64>,
    #[serde(default)]
    org_id: Option<String>,
}

fn claims(jwt: &str) -> Option<Claims> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether `access_token` can be used for `org_id` now: scoped to it and not
/// about to expire.
fn usable(access_token: &str, org_id: &str, now_secs: i64) -> bool {
    let Some(claims) = claims(access_token) else {
        return false;
    };
    claims.org_id.as_deref() == Some(org_id)
        && claims
            .exp
            .is_some_and(|exp| now_secs < exp as i64 - EARLY_REFRESH_SECS)
}

/// Told about the account's tokens. Called on a link thread.
#[uniffi::export(with_foreign)]
pub trait AccountListener: Send + Sync {
    /// The pair rotated: store it now. The old refresh token is spent.
    fn on_tokens(&self, tokens: AccountTokens);
    /// The sign-in ended (revoked, or the person left the workspace): forget
    /// the account and offer Sign in.
    fn on_signed_out(&self);
}

enum Auth {
    /// A local edge in dev auth: the bearer is `user@org`.
    Dev { bearer: String },
    WorkOs {
        tokens: Arc<Mutex<AccountTokens>>,
        /// Held across a whole refresh, so there is one at a time.
        gate: Arc<tokio::sync::Mutex<()>>,
        signed_out: Arc<std::sync::atomic::AtomicBool>,
        listener: Arc<dyn AccountListener>,
    },
}

pub(crate) struct Inner {
    pub(crate) edge_url: String,
    pub(crate) org_id: String,
    auth: Auth,
    pub(crate) registry: tokio::sync::Mutex<RegistryMirror>,
    /// Which computers' rows advertise `relay-noise-v1`, as last read: apart
    /// from [`Inner::registry`], which a read holds while it asks the edge.
    pub(crate) relay_noise: Mutex<std::collections::HashMap<String, bool>>,
    /// The directory as dials share it.
    pub(crate) directory_reads: Mutex<crate::account_directory::DirectoryReads>,
    /// Computers seen speaking Direct Link through the relay (WB-1): never
    /// dialed plaintext again. The app stores them ([`Account::dl_pins`]).
    pub(crate) dl_pins: Mutex<std::collections::BTreeSet<String>>,
    /// The account lock as this phone pinned it (F3-4). The app stores it
    /// ([`Account::account_lock_pin`]).
    pub(crate) lock_pin: Mutex<crate::account_lock::PhoneLockPin>,
    /// The computers known not to be connected at the last
    /// [`Account::computers`], and when that was.
    pub(crate) disconnected: Mutex<Option<(std::time::Instant, std::collections::HashSet<String>)>>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Inner {
    /// A bearer for this account's workspace, refreshed first when it is
    /// about to expire or isn't scoped to the workspace yet.
    pub(crate) async fn bearer(self: &Arc<Self>) -> Result<String, LinkError> {
        let (tokens, signed_out) = match &self.auth {
            Auth::Dev { bearer } => return Ok(bearer.clone()),
            Auth::WorkOs {
                tokens, signed_out, ..
            } => (tokens, signed_out),
        };
        if signed_out.load(std::sync::atomic::Ordering::Acquire) {
            return Err(LinkError::SignedOut);
        }
        let current = lock(tokens).access_token.clone();
        if usable(&current, &self.org_id, chrono::Utc::now().timestamp()) {
            return Ok(current);
        }
        // Its own task: a caller that stops waiting (a timeout, a closed
        // screen) must not drop a refresh after the edge rotated the pair.
        let inner = self.clone();
        RUNTIME
            .spawn(async move { inner.refresh().await })
            .await
            .map_err(|err| LinkError::Failed {
                message: err.to_string(),
            })?
    }

    async fn refresh(self: Arc<Self>) -> Result<String, LinkError> {
        let Auth::WorkOs {
            tokens,
            gate,
            signed_out,
            listener,
        } = &self.auth
        else {
            return Err(LinkError::SignedOut);
        };
        let _gate = gate.lock().await;
        // Joined a refresh that was under way: it already rotated the pair.
        let current = lock(tokens).clone();
        if usable(
            &current.access_token,
            &self.org_id,
            chrono::Utc::now().timestamp(),
        ) {
            return Ok(current.access_token);
        }
        if signed_out.load(std::sync::atomic::Ordering::Acquire) {
            return Err(LinkError::SignedOut);
        }
        let result = send(http().post(endpoint(&self.edge_url, "auth/refresh")).json(
            &serde_json::json!({
                "refreshToken": current.refresh_token,
                "organizationId": self.org_id,
            }),
        ))
        .await;
        match result {
            Ok(value) => {
                let next: WireTokens = serde_json::from_value(value).map_err(malformed)?;
                let next = AccountTokens {
                    access_token: next.access_token,
                    refresh_token: next.refresh_token,
                };
                *lock(tokens) = next.clone();
                // Stored before anyone uses it: the old one is spent.
                listener.on_tokens(next.clone());
                let scoped = claims(&next.access_token)
                    .and_then(|claims| claims.org_id)
                    .is_some_and(|org| org == self.org_id);
                if !scoped {
                    return Err(LinkError::Refused {
                        code: "not_a_member".into(),
                        message: "This account is no longer a member of that workspace.".into(),
                    });
                }
                Ok(next.access_token)
            }
            // The edge said no to the refresh token itself: the session is
            // over. An outage or a dropped connection is not that.
            Err(failure) if failure.is_refusal() => {
                if !signed_out.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    listener.on_signed_out();
                }
                Err(LinkError::SignedOut)
            }
            Err(failure) => Err(failure.into()),
        }
    }
}

// MARK: Account

/// A signed-in Halterio account on this phone, for one workspace. Keep
/// exactly one per sign-in: two would spend each other's refresh tokens.
#[derive(uniffi::Object)]
pub struct Account {
    pub(crate) inner: Arc<Inner>,
}

#[uniffi::export]
impl Account {
    /// An account from tokens the platform kept (or [`finish_sign_in`] just
    /// returned), scoped to workspace `org_id`. Nothing is asked of the edge
    /// until the first call.
    #[uniffi::constructor]
    pub fn new(
        edge_url: String,
        org_id: String,
        tokens: AccountTokens,
        listener: Arc<dyn AccountListener>,
    ) -> Arc<Self> {
        Arc::new(Account {
            inner: Arc::new(Inner {
                edge_url,
                org_id,
                auth: Auth::WorkOs {
                    tokens: Arc::new(Mutex::new(tokens)),
                    gate: Arc::default(),
                    signed_out: Arc::default(),
                    listener,
                },
                registry: Default::default(),
                relay_noise: Default::default(),
                directory_reads: Default::default(),
                dl_pins: Default::default(),
                lock_pin: Default::default(),
                disconnected: Default::default(),
            }),
        })
    }

    /// An account on a local edge in dev auth (`AUTH_MODE=dev`), where the
    /// bearer is `user@org`: the test rig's (scripts/web/dev-rig.sh).
    #[uniffi::constructor]
    pub fn dev(edge_url: String, user_id: String, org_id: String) -> Arc<Self> {
        Arc::new(Account {
            inner: Arc::new(Inner {
                edge_url,
                auth: Auth::Dev {
                    bearer: format!("{user_id}@{org_id}"),
                },
                org_id,
                registry: Default::default(),
                relay_noise: Default::default(),
                directory_reads: Default::default(),
                dl_pins: Default::default(),
                lock_pin: Default::default(),
                disconnected: Default::default(),
            }),
        })
    }

    pub fn org_id(&self) -> String {
        self.inner.org_id.clone()
    }

    /// Prove the sign-in works for this workspace (one scoped refresh when
    /// the tokens are fresh from [`finish_sign_in`]).
    pub async fn check(&self) -> Result<(), LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move { inner.bearer().await.map(|_| ()) }).await
    }

    /// Connect to one of the account's computers through the relay. Fails
    /// with `Unreachable` when it isn't online. Calls are plaintext to the
    /// edge, so only a Cloud session's machine is reached this way (it has no
    /// Direct Link); every other computer is refused here (WB-1, P6) and
    /// reached with [`crate::connect_computer`].
    pub async fn connect(&self, device_id: String) -> Result<Arc<Link>, LinkError> {
        if !crate::account_directory::takes_plaintext(&device_id)
            || self.inner.is_dl_pinned(&device_id)
        {
            return Err(LinkError::Failed {
                message: crate::account_directory::NOT_SECURE.into(),
            });
        }
        let inner = self.inner.clone();
        on_runtime(async move { inner.relay_link(&device_id, None).await.map(Link::live) }).await
    }

    /// End the sign-in on Halterio's side and at WorkOS (M-04). An edge from
    /// before that route only has the refresh token spent. The platform
    /// deletes what it stored either way.
    pub async fn sign_out(&self) {
        let inner = self.inner.clone();
        let _ = on_runtime(async move {
            if let Auth::WorkOs {
                tokens,
                gate,
                signed_out,
                ..
            } = &inner.auth
            {
                let _gate = gate.lock().await;
                signed_out.store(true, std::sync::atomic::Ordering::Release);
                let refresh_token = lock(tokens).refresh_token.clone();
                let spend = async |path: &str| {
                    send(
                        http()
                            .post(endpoint(&inner.edge_url, path))
                            .json(&serde_json::json!({ "refreshToken": refresh_token })),
                    )
                    .await
                    .map_err(LinkError::from)
                };
                if let Err(LinkError::Refused { code, .. }) = spend("auth/sign-out").await
                    && code == "not_found"
                {
                    let _ = spend("auth/refresh").await;
                }
            }
            Ok(())
        })
        .await;
    }
}

impl Inner {
    /// A link to computer `device_id` through the relay: plaintext `rpc`
    /// frames, or Direct Link (`dl` frames, Noise end to end) with `dialer`
    /// (docs/design/one-connection-model.md §5.1).
    pub(crate) async fn relay_link(
        self: &Arc<Self>,
        device_id: &str,
        dialer: Option<&dyn halterio_rpc::DlDialer>,
    ) -> Result<Link, LinkError> {
        use halterio_rpc::device_room::{DeviceLink, READINESS_PROBE_PARAM, device_room_ws_url};
        let token = self.bearer().await?;
        let conn_id = random_token(12);
        let url = device_room_ws_url(&self.edge_url, device_id, "client", Some(&conn_id), &token);
        let offline = || LinkError::Unreachable {
            message: "it isn’t online".into(),
        };
        let dial = async {
            match dialer {
                Some(dialer) => DeviceLink::connect_dl(&url, device_id, dialer).await,
                None => DeviceLink::connect(&url).await,
            }
        };
        let link = tokio::time::timeout(Duration::from_secs(15), dial)
            .await
            .map_err(|_| offline())?
            .map_err(|err| {
                tracing::debug!(error = %err, "account: relay dial failed");
                match err {
                    halterio_rpc::RpcError::Transport(code)
                        if code == halterio_rpc::device_room::HOST_OFFLINE
                            || code == halterio_rpc::device_room::HOST_CLOSED =>
                    {
                        offline()
                    }
                    // The computer refused the handshake.
                    _ if dialer.is_some() => LinkError::Failed {
                        message: err.to_string(),
                    },
                    _ => offline(),
                }
            })?;
        // The relay takes the socket even with the computer away: only
        // an answer from its engine means connected.
        let client = link.client();
        let probe = client.call(
            halterio_rpc::methods::LIST_HARNESSES,
            serde_json::json!({ READINESS_PROBE_PARAM: true }),
        );
        let asked = std::time::Instant::now();
        match tokio::time::timeout(Duration::from_secs(10), probe).await {
            Ok(Ok(_)) | Ok(Err(halterio_rpc::RpcError::Failed(_))) => {}
            Ok(Err(_)) | Err(_) => return Err(offline()),
        }
        Ok(Link::relay(link, self.edge_url.clone(), asked.elapsed()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_sign_in_carries_a_pkce_challenge_of_its_verifier() {
        let request = begin_sign_in("https://edge.example/".into());
        let (base, query) = request.url.split_once('?').unwrap();
        assert_eq!(base, "https://edge.example/auth/mobile/start");
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(request.verifier.as_bytes()));
        assert_eq!(
            query,
            format!("state={}&challenge={challenge}", request.state)
        );
        // What the edge accepts (edge/src/auth-routes.ts).
        assert_eq!(request.verifier.len(), 43);
        assert_eq!(challenge.len(), 43);
        assert!(request.state.len() >= 16);
        assert_ne!(
            begin_sign_in("https://edge.example".into()).state,
            request.state
        );
    }

    #[test]
    fn the_callback_gives_its_code_only_to_the_sign_in_that_asked() {
        let code = |url: &str| sign_in_code(url.into(), "nonce-1".into());
        assert_eq!(
            code("halterio://auth/callback?state=nonce-1&code=01ABC").unwrap(),
            "01ABC"
        );
        assert!(code("halterio://auth/callback?state=other&code=01ABC").is_err());
        assert!(code("halterio://auth/callback?code=01ABC").is_err());
        assert!(code("halterio://auth/callback?state=nonce-1&error=access_denied").is_err());
        assert!(code("halterio://auth/callback?state=nonce-1").is_err());
        assert!(code("halterio://pair?state=nonce-1&code=01ABC").is_err());
        assert!(code("https://evil.example/auth/callback?state=nonce-1&code=01ABC").is_err());
        assert!(
            sign_in_code(
                "halterio://auth/callback?state=&code=x".into(),
                String::new()
            )
            .is_err()
        );
    }

    fn jwt(claims: serde_json::Value) -> String {
        format!(
            "{}.{}.sig",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"none"}"#),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        )
    }

    #[test]
    fn a_token_is_usable_only_scoped_and_unexpired() {
        let now = 1_000_000;
        let fresh = jwt(serde_json::json!({ "exp": now + 600, "org_id": "org_1" }));
        assert!(usable(&fresh, "org_1", now));
        assert!(!usable(&fresh, "org_2", now));
        // Inside the early-refresh margin.
        assert!(!usable(&fresh, "org_1", now + 560));
        let unscoped = jwt(serde_json::json!({ "exp": now + 600 }));
        assert!(!usable(&unscoped, "org_1", now));
        assert!(!usable("not-a-jwt", "org_1", now));
    }

    /// A raw HTTP/1.1 responder: counts requests, answers each with `body`.
    async fn serve(status: u16, body: String) -> (String, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let counter = counter.clone();
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 8192];
                    let _ = socket.read(&mut buffer).await;
                    counter.fetch_add(1, Ordering::SeqCst);
                    // Slow enough that concurrent callers overlap.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (url, hits)
    }

    #[derive(Default)]
    struct Recorder {
        tokens: Mutex<Vec<AccountTokens>>,
        signed_out: AtomicUsize,
    }

    impl AccountListener for Recorder {
        fn on_tokens(&self, tokens: AccountTokens) {
            lock(&self.tokens).push(tokens);
        }
        fn on_signed_out(&self) {
            self.signed_out.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn account(edge: &str, recorder: &Arc<Recorder>) -> Arc<Account> {
        Account::new(
            edge.into(),
            "org_1".into(),
            AccountTokens {
                // Fresh from sign-in: valid, but not scoped to a workspace.
                access_token: jwt(serde_json::json!({ "exp": 4_000_000_000u64 })),
                refresh_token: "r1".into(),
            },
            recorder.clone(),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_first_use_scopes_the_tokens_once_and_reports_the_new_pair() {
        let scoped = jwt(serde_json::json!({ "exp": 4_000_000_000u64, "org_id": "org_1" }));
        let (edge, hits) = serve(
            200,
            format!(r#"{{"accessToken":"{scoped}","refreshToken":"r2"}}"#),
        )
        .await;
        let recorder = Arc::new(Recorder::default());
        let account = account(&edge, &recorder);
        let (a, b, c) = tokio::join!(
            account.inner.bearer(),
            account.inner.bearer(),
            account.inner.bearer()
        );
        for bearer in [a, b, c] {
            assert_eq!(bearer.unwrap(), scoped);
        }
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "one refresh for three callers"
        );
        let stored = lock(&recorder.tokens).clone();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].refresh_token, "r2");
        // And the scoped token is reused.
        account.inner.bearer().await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_rejected_refresh_signs_out_once() {
        let (edge, hits) = serve(401, r#"{"error":"invalid_grant"}"#.into()).await;
        let recorder = Arc::new(Recorder::default());
        let account = account(&edge, &recorder);
        assert!(matches!(
            account.inner.bearer().await,
            Err(LinkError::SignedOut)
        ));
        assert!(matches!(
            account.inner.bearer().await,
            Err(LinkError::SignedOut)
        ));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "a dead session isn't retried"
        );
        assert_eq!(recorder.signed_out.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edge_outage_does_not_sign_out() {
        let (edge, _) = serve(503, r#"{"error":"unavailable"}"#.into()).await;
        let recorder = Arc::new(Recorder::default());
        let account = account(&edge, &recorder);
        assert!(matches!(
            account.inner.bearer().await,
            Err(LinkError::Unreachable { .. })
        ));
        assert_eq!(recorder.signed_out.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_dev_account_uses_user_at_org() {
        let account = Account::dev(
            "http://127.0.0.1:1".into(),
            "rig-user".into(),
            "rig-org".into(),
        );
        assert_eq!(account.inner.bearer().await.unwrap(), "rig-user@rig-org");
        assert_eq!(account.org_id(), "rig-org");
    }
}
