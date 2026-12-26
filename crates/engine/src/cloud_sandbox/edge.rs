//! The edge's sandbox routes (`/cloud/{org}/sandboxes…`,
//! docs/design/cloud-sandboxes.md "The edge"), behind [`SandboxEdge`] so the
//! manager can be tested against a fake.
//!
//! Who the calls act as is the [`Credential`]: a desktop engine calls with
//! the person's own edge session, as `cloud_client.rs` does for Cloud
//! computers; a Cloud computer's engine has no person's session and will use
//! a narrow credential built on its vault identity
//! ([`cloud_computer_bearer`], filled in by the join pass).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use halterio_proto::cloud_sandbox::{
    CloudSandboxList, SandboxNeeds, SandboxPort, SandboxRunInfo, SandboxView,
};
use halterio_rpc::TokenSource;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// An edge refusal, with its code and body for the cases the manager
/// handles (`sandbox_limit`, `gpu_unavailable`).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeError {
    /// 0 when the edge wasn't reached.
    pub status: u16,
    pub code: Option<String>,
    pub message: String,
    pub body: Value,
}

impl EdgeError {
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            status: 0,
            code: None,
            message: message.into(),
            body: Value::Null,
        }
    }

    pub fn is(&self, code: &str) -> bool {
        self.code.as_deref() == Some(code)
    }

    /// Agents run as many machines as the person lets them, and all are
    /// busy.
    pub fn at_agent_maximum(&self) -> bool {
        self.is(halterio_proto::AGENT_MAXIMUM) || self.body["code"] == halterio_proto::AGENT_MAXIMUM
    }

    /// No cloud provider is connected, and the edge says so
    /// ([`halterio_proto::nothing_connected`]).
    pub fn nothing_connected(&self) -> bool {
        halterio_proto::nothing_connected(self.code.as_deref(), self.body["reason"].as_str())
    }
}

impl std::fmt::Display for EdgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// `POST /cloud/{org}/sandboxes`'s body.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSandbox {
    /// Same key, same sandbox, whatever its state: `<host device>:<chat>`
    /// for a session's first, `<host device>:<chat>:<name>` for a named one.
    pub key: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// One the session adds beside its first (`^[a-z0-9][a-z0-9-]{0,23}$`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub host_device_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs: Option<Value>,
}

impl CreateSandbox {
    pub fn with_needs(mut self, needs: &SandboxNeeds) -> Self {
        if !needs.is_empty() {
            self.needs = Some(needs.edge_body());
        }
        self
    }
}

/// The edge's pairing reply for a sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub link: String,
    pub address: String,
    #[serde(default)]
    pub name: String,
}

/// `POST …/activity`'s body.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<SandboxRunInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<SandboxPort>>,
    /// The host is at work on it (`true`: syncing, a run alive) or done with
    /// it (`false`). At the person's maximum the edge stops one whose host said
    /// `false` 15 s ago to make room for another; one that said `true` only
    /// after 150 s without a post.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busy: Option<bool>,
    /// The host is still here, with nothing to do on it: no use of the
    /// sandbox. Said now and then where the person never lets an idle one
    /// stop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alive: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
}

/// The edge's sandbox routes.
#[async_trait]
pub trait SandboxEdge: Send + Sync {
    async fn list(&self) -> Result<CloudSandboxList, EdgeError>;
    /// Whether there is a cloud provider for this person, to connect or
    /// connected: with none, nobody is sent to connect one.
    async fn offers_provider(&self) -> Result<bool, EdgeError>;
    async fn create(&self, body: &CreateSandbox) -> Result<SandboxView, EdgeError>;
    async fn action(&self, id: &str, action: Action) -> Result<SandboxView, EdgeError>;
    /// `fresh` on the answer says the disk is new.
    async fn resize(&self, id: &str, needs: &SandboxNeeds) -> Result<SandboxView, EdgeError>;
    async fn pair(&self, id: &str, device_id: &str) -> Result<Pairing, EdgeError>;
    async fn activity(&self, id: &str, activity: &Activity) -> Result<(), EdgeError>;
    async fn port(&self, id: &str, port: u16) -> Result<SandboxPort, EdgeError>;
    async fn screen(&self, id: &str, view: &str, theme: Option<&str>) -> Result<Value, EdgeError>;
    async fn delete(&self, id: &str) -> Result<(), EdgeError>;

    /// One sandbox, from the list (the edge has no single read).
    async fn get(&self, id: &str) -> Result<Option<SandboxView>, EdgeError> {
        Ok(self
            .list()
            .await?
            .sandboxes
            .into_iter()
            .find(|s| s.id == id))
    }
}

/// Who the edge calls act as.
#[derive(Clone)]
pub enum Credential {
    /// The signed-in person's own edge session (a desktop engine).
    Person(Arc<dyn TokenSource>),
    /// A Cloud computer's engine: its vault identity.
    CloudComputer(Arc<crate::runner::RunnerIdentity>),
}

/// The bearer a Cloud computer's engine sends on sandbox routes: its
/// `sandbox` token (docs/design/cloud-sandboxes-edge.md, "A Cloud computer's
/// engine: getting the `sandbox` token"). `POST {edge}/runner/token` signed
/// with the vault key, `scope: "sandbox"`; the token's `dev` is the
/// computer's Direct Link id, which is the `hostDeviceId` it creates with and
/// the `deviceId` it pairs with. It shares the replay fence with the `vault`
/// and `link` tokens because every caller holds the same identity
/// ([`crate::computer_vault::load`]).
pub async fn cloud_computer_bearer(
    identity: &Arc<crate::runner::RunnerIdentity>,
) -> Result<String, EdgeError> {
    crate::computer_vault::sandbox_tokens(identity)
        .bearer()
        .await
        .map_err(EdgeError::other)
}

impl Credential {
    async fn bearer(&self) -> Result<String, EdgeError> {
        match self {
            Credential::Person(token) => token.token().await.map_err(|error| match error {
                halterio_rpc::TokenError::SignedOut => {
                    EdgeError::other(crate::cloud_client::UNAVAILABLE)
                }
                other => {
                    EdgeError::other(format!("Couldn’t refresh your Halterio session: {other}"))
                }
            }),
            Credential::CloudComputer(identity) => cloud_computer_bearer(identity).await,
        }
    }
}

fn http() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(HTTP_TIMEOUT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
        .clone()
}

/// The edge over HTTP.
pub struct HttpSandboxEdge {
    edge_url: String,
    org_id: String,
    credential: Credential,
    http: reqwest::Client,
}

impl HttpSandboxEdge {
    pub fn new(
        edge_url: impl Into<String>,
        org_id: impl Into<String>,
        credential: Credential,
    ) -> Self {
        Self {
            edge_url: edge_url.into(),
            org_id: org_id.into(),
            credential,
            http: http(),
        }
    }

    /// `{edge}/cloud/{org}/{rest…}`.
    fn url(&self, rest: &[&str]) -> Result<reqwest::Url, EdgeError> {
        let mut url = reqwest::Url::parse(&self.edge_url)
            .map_err(|e| EdgeError::other(format!("invalid edge url: {e}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| EdgeError::other("invalid edge url"))?;
            path.pop_if_empty();
            path.push("cloud");
            path.push(&self.org_id);
            path.extend(rest);
        }
        Ok(url)
    }

    async fn call(
        &self,
        method: reqwest::Method,
        rest: &[&str],
        body: Option<Value>,
    ) -> Result<Value, EdgeError> {
        let is_read = method == reqwest::Method::GET;
        match self
            .send(method, &[&["sandboxes"], rest].concat(), body)
            .await
        {
            Err(error) if error.nothing_connected() && !is_read => {
                let none = self.offers_provider().await == Ok(false);
                Err(if none { not_offered(error) } else { error })
            }
            answer => answer,
        }
    }

    async fn send(
        &self,
        method: reqwest::Method,
        rest: &[&str],
        body: Option<Value>,
    ) -> Result<Value, EdgeError> {
        let url = self.url(rest)?;
        let bearer = self.credential.bearer().await?;
        let mut request = self.http.request(method, url).bearer_auth(bearer);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|e| {
            EdgeError::other(format!(
                "Couldn’t reach Halterio’s servers: {}",
                crate::http_error::describe_http_error(e)
            ))
        })?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(|e| {
            EdgeError::other(format!(
                "The reply was cut off: {}",
                crate::http_error::describe_http_error(e)
            ))
        })?;
        if !(200..300).contains(&status) {
            return Err(refusal(status, &bytes));
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| {
            EdgeError::other(format!("Unexpected reply from Halterio’s servers ({e})"))
        })
    }

    async fn call_as<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        rest: &[&str],
        body: Option<Value>,
    ) -> Result<T, EdgeError> {
        let value = self.call(method, rest, body).await?;
        serde_json::from_value(value).map_err(|e| {
            EdgeError::other(format!("Unexpected reply from Halterio’s servers ({e})"))
        })
    }
}

/// An edge error reply as [`EdgeError`]: the edge's own `message` is written
/// for people and wins. A cloud provider's refusal also gets the words the
/// apps know it by ([`halterio_proto::provider_refusal`]).
pub fn refusal(status: u16, body: &[u8]) -> EdgeError {
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let code = body["error"].as_str().map(str::to_owned);
    let message = body["message"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    let message = code
        .as_deref()
        .and_then(|code| halterio_proto::provider_refusal(code, message.as_deref()))
        .or(message)
        .unwrap_or_else(|| match (code.as_deref(), status) {
            (Some("gpu_unavailable"), _) => "No GPU machines are available yet.".into(),
            (Some("sandbox_limit"), _) => "Your Cloud sandboxes are all running.".into(),
            (_, 401) => "Your Halterio session expired. Sign in again.".into(),
            (_, 402) => halterio_proto::CLOUD_PROVIDER_NEEDED.into(),
            (_, 403) => "This account can’t use sandboxes here.".into(),
            (_, 404) => {
                "Halterio’s servers don’t know that sandbox, or don’t offer sandboxes yet.".into()
            }
            (_, 429) => "Too many requests. Try again in a moment.".into(),
            (_, 501 | 503) => "Sandboxes aren’t available on Halterio’s servers yet.".into(),
            (_, status) => format!("Halterio’s servers refused ({status})."),
        });
    tracing::warn!(
        status,
        code = code.as_deref().unwrap_or(""),
        "cloud sandbox: edge refused"
    );
    EdgeError {
        status,
        code,
        message,
        body,
    }
}

/// `error`, for a person there is no cloud provider to connect for.
fn not_offered(error: EdgeError) -> EdgeError {
    EdgeError {
        message: halterio_proto::CLOUD_NOT_OFFERED.into(),
        ..error
    }
}

#[async_trait]
impl SandboxEdge for HttpSandboxEdge {
    async fn list(&self) -> Result<CloudSandboxList, EdgeError> {
        let list: CloudSandboxList = self.call_as(reqwest::Method::GET, &[], None).await?;
        Ok(CloudSandboxList {
            available: true,
            ..list
        })
    }

    async fn offers_provider(&self) -> Result<bool, EdgeError> {
        let list = self
            .send(reqwest::Method::GET, &["providers"], None)
            .await?;
        let list: halterio_proto::CloudProviders = serde_json::from_value(list).map_err(|e| {
            EdgeError::other(format!("Unexpected reply from Halterio’s servers ({e})"))
        })?;
        Ok(list.from_edge().available)
    }

    async fn create(&self, body: &CreateSandbox) -> Result<SandboxView, EdgeError> {
        let body = serde_json::to_value(body).unwrap_or_default();
        self.call_as(reqwest::Method::POST, &[], Some(body)).await
    }

    async fn action(&self, id: &str, action: Action) -> Result<SandboxView, EdgeError> {
        let path = match action {
            Action::Start => "start",
            Action::Stop => "stop",
        };
        self.call_as(reqwest::Method::POST, &[id, path], Some(json!({})))
            .await
    }

    async fn resize(&self, id: &str, needs: &SandboxNeeds) -> Result<SandboxView, EdgeError> {
        self.call_as(
            reqwest::Method::POST,
            &[id, "resize"],
            Some(json!({ "needs": needs.edge_body() })),
        )
        .await
    }

    async fn pair(&self, id: &str, device_id: &str) -> Result<Pairing, EdgeError> {
        self.call_as(
            reqwest::Method::POST,
            &[id, "pair"],
            Some(json!({ "deviceId": device_id })),
        )
        .await
    }

    async fn activity(&self, id: &str, activity: &Activity) -> Result<(), EdgeError> {
        let body = serde_json::to_value(activity).unwrap_or_default();
        self.call(reqwest::Method::POST, &[id, "activity"], Some(body))
            .await
            .map(|_| ())
    }

    async fn port(&self, id: &str, port: u16) -> Result<SandboxPort, EdgeError> {
        self.call_as(
            reqwest::Method::POST,
            &[id, "port"],
            Some(json!({ "port": port })),
        )
        .await
    }

    async fn screen(&self, id: &str, view: &str, theme: Option<&str>) -> Result<Value, EdgeError> {
        let mut body = json!({ "view": view });
        if let Some(theme) = theme {
            body["theme"] = json!(theme);
        }
        self.call(reqwest::Method::POST, &[id, "screen"], Some(body))
            .await
    }

    async fn delete(&self, id: &str) -> Result<(), EdgeError> {
        match self.call(reqwest::Method::DELETE, &[id], None).await {
            Ok(_) => Ok(()),
            // Already gone is gone.
            Err(error) if error.status == 404 => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// The sessions behind an edge's `running` list. Empty where it only counts
/// them.
pub(super) fn running_sessions(error: &EdgeError) -> Vec<String> {
    error.body["running"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let text = |key: &str| entry[key].as_str().map(str::trim).filter(|t| !t.is_empty());
            let mut one = match text("sessionTitle") {
                Some(title) => format!("“{title}”"),
                None => "another session".to_string(),
            };
            if let Some(name) = text("name") {
                one.push_str(&format!(" (sandbox {name})"));
            }
            if let Some(host) = text("hostName") {
                one.push_str(&format!(" on {host}"));
            }
            one
        })
        .collect()
}

/// The message an older edge's `409 sandbox_limit` becomes (a newer one has
/// no limit of its own: `maximum`). It answers it only when
/// every sandbox that may run is busy (an idle one would have given way),
/// so it says which sessions hold them (no ids: the agent can't act on
/// those) and what the agent can do instead.
pub fn limit_message(error: &EdgeError) -> String {
    let limit = error.body["limit"].as_u64();
    let running = running_sessions(error);
    let head = match limit {
        Some(1) => "The 1 sandbox that may run at once is busy".to_string(),
        Some(limit) => format!("The {limit} sandboxes that may run at once are all busy"),
        None => "Every sandbox that may run at once is busy".to_string(),
    };
    let list = if running.is_empty() {
        String::new()
    } else {
        format!(": {}", running.join(", "))
    };
    format!(
        "{head}{list}. Run the command on this computer instead, wait for one of them to finish \
         and try again, or ask the user to stop one in Settings → Cloud."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake edge for a Cloud computer: `/runner/token` as
    /// edge/src/cloud/cloud-account.ts answers it (one replay fence for
    /// every scope, the signature over the exact message), and the sandbox
    /// list, which checks the bearer.
    mod computer {
        use std::sync::Mutex;

        use base64::Engine as _;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
        use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        use super::*;

        #[derive(Default)]
        pub struct State {
            pub public_key: Vec<u8>,
            pub last_ts: i64,
            /// Token requests, in order: (scope, ts).
            pub tokens: Vec<(String, i64)>,
            /// Answer the next token request `401 replay`.
            pub replay_next: bool,
            /// The computer hasn't been paired: `sandbox`/`link` are 409.
            pub unpaired: bool,
            pub bearers: Vec<String>,
        }

        fn reply(status: u16, body: Value) -> (u16, Value) {
            (status, body)
        }

        fn route(
            state: &Mutex<State>,
            method: &str,
            path: &str,
            auth: Option<&str>,
            body: &Value,
        ) -> (u16, Value) {
            let mut state = state.lock().unwrap();
            match (method, path) {
                ("POST", "/runner/token") => {
                    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
                    let scope = body["scope"].as_str().unwrap_or("vault").to_string();
                    let mut expected = vec!["deviceId", "orgId", "sig", "ts", "userId"];
                    if body.get("scope").is_some() {
                        expected.push("scope");
                        expected.sort();
                    }
                    assert_eq!(keys, expected, "the exact body");
                    assert_eq!(body["orgId"], "org_1");
                    assert_eq!(body["userId"], "user_1");
                    // The VAULT device id, not the computer's Direct Link id.
                    assert_eq!(body["deviceId"], "cloud-vault-1");
                    let ts = body["ts"].as_i64().expect("ts is an integer");
                    let message =
                        format!("halterio-runner-token\norg_1\nuser_1\ncloud-vault-1\n{ts}");
                    let sig = B64URL.decode(body["sig"].as_str().unwrap()).unwrap();
                    if UnparsedPublicKey::new(&ED25519, &state.public_key)
                        .verify(message.as_bytes(), &sig)
                        .is_err()
                    {
                        return reply(
                            401,
                            json!({"error": "bad_signature", "message": "Bad signature."}),
                        );
                    }
                    if (scope == "sandbox" || scope == "link") && state.unpaired {
                        return reply(
                            409,
                            json!({"error": "not_paired", "message": "This Cloud computer hasn't reported its Direct Link identity yet."}),
                        );
                    }
                    state.tokens.push((scope.clone(), ts));
                    if std::mem::take(&mut state.replay_next) || ts <= state.last_ts {
                        return reply(
                            401,
                            json!({"error": "replay", "message": "Timestamp replayed."}),
                        );
                    }
                    state.last_ts = ts;
                    reply(
                        200,
                        json!({
                            "accessToken": format!("{scope}-token-{ts}"),
                            "expiresAt": crate::now_ms() + 3_600_000,
                        }),
                    )
                }
                ("GET", "/cloud/org_1/sandboxes") => {
                    let bearer = auth.unwrap_or("").trim_start_matches("Bearer ").to_string();
                    state.bearers.push(bearer.clone());
                    if !bearer.starts_with("sandbox-token-") {
                        return reply(403, json!({"error": "forbidden", "message": "no"}));
                    }
                    reply(
                        200,
                        json!({"sandboxes": [], "limit": 2, "running": 0, "machines": [], "gpu": false}),
                    )
                }
                _ => reply(404, json!({"error": "not_found"})),
            }
        }

        pub async fn start(state: Arc<Mutex<State>>) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let state = state.clone();
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let end = loop {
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
                        let head = String::from_utf8_lossy(&raw[..end]).to_string();
                        let mut lines = head.lines();
                        let mut first = lines.next().unwrap_or("").split_whitespace();
                        let method = first.next().unwrap_or("").to_string();
                        let path = first.next().unwrap_or("").to_string();
                        let (mut length, mut auth) = (0usize, None);
                        for line in lines {
                            if let Some((name, value)) = line.split_once(':') {
                                if name.eq_ignore_ascii_case("content-length") {
                                    length = value.trim().parse().unwrap_or(0);
                                } else if name.eq_ignore_ascii_case("authorization") {
                                    auth = Some(value.trim().to_string());
                                }
                            }
                        }
                        while raw.len() < end + length {
                            let Ok(n) = stream.read(&mut chunk).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&chunk[..n]);
                        }
                        let body: Value =
                            serde_json::from_slice(&raw[end..]).unwrap_or(Value::Null);
                        let (status, answer) =
                            route(&state, &method, &path, auth.as_deref(), &body);
                        let answer = answer.to_string();
                        let out = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                            answer.len()
                        );
                        let _ = stream.write_all(out.as_bytes()).await;
                    });
                }
            });
            url
        }

        /// A Cloud computer's data dir with a vault identity for `edge`.
        pub fn data_dir(edge: &str, state: &Mutex<State>) -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
            let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
            state.lock().unwrap().public_key = pair.public_key().as_ref().to_vec();
            std::fs::write(
                dir.path().join(crate::computer_vault::VAULT_FILE),
                json!({"orgId": "org_1", "userId": "user_1", "deviceId": "cloud-vault-1", "edgeUrl": edge}).to_string(),
            )
            .unwrap();
            std::fs::write(
                dir.path().join(crate::computer_vault::VAULT_KEY_FILE),
                pkcs8.as_ref(),
            )
            .unwrap();
            dir
        }
    }

    #[tokio::test]
    async fn a_cloud_computer_asks_for_its_sandbox_token_on_the_shared_fence() {
        use halterio_rpc::TokenSource as _;
        let state = Arc::new(std::sync::Mutex::new(computer::State::default()));
        let url = computer::start(state.clone()).await;
        let dir = computer::data_dir(&url, &state);

        // Everyone in the process holds the same identity, so one fence.
        let identity = crate::computer_vault::load(dir.path()).unwrap();
        assert!(Arc::ptr_eq(
            &identity,
            &crate::computer_vault::load(dir.path()).unwrap()
        ));

        // The link token first, then the sandbox token, which the edge
        // answers `401 replay` once: retried with a newer ts.
        let link = crate::computer_vault::link_tokens(identity.clone());
        assert!(link.token().await.unwrap().starts_with("link-token-"));
        state.lock().unwrap().replay_next = true;
        let edge = HttpSandboxEdge::new(
            url.clone(),
            "org_1",
            Credential::CloudComputer(identity.clone()),
        );
        let list = edge.list().await.unwrap();
        assert_eq!(list.limit, 2);
        // Cached: a second call asks for no new token.
        edge.list().await.unwrap();
        {
            let state = state.lock().unwrap();
            let scopes: Vec<&str> = state.tokens.iter().map(|(s, _)| s.as_str()).collect();
            assert_eq!(scopes, ["link", "sandbox", "sandbox"]);
            assert!(
                state.tokens.windows(2).all(|w| w[1].1 > w[0].1),
                "ts only goes up: {:?}",
                state.tokens
            );
            assert_eq!(state.bearers.len(), 2);
            assert!(state.bearers.iter().all(|b| b == &state.bearers[0]));
        }
    }

    #[tokio::test]
    async fn a_computer_never_paired_says_so() {
        let state = Arc::new(std::sync::Mutex::new(computer::State {
            unpaired: true,
            ..Default::default()
        }));
        let url = computer::start(state.clone()).await;
        let dir = computer::data_dir(&url, &state);
        let identity = crate::computer_vault::load(dir.path()).unwrap();
        let error = cloud_computer_bearer(&identity).await.unwrap_err();
        assert!(
            error.message.contains("hasn’t been paired"),
            "{}",
            error.message
        );
    }

    #[test]
    fn refusals_keep_the_edges_words_and_codes() {
        let error = refusal(
            409,
            br#"{"error":"sandbox_limit","message":"","limit":2,"running":[{"id":"sb-1","sessionTitle":"Fix CI","hostName":"MacBook"},{"id":"sb-2","sessionTitle":"Docs","name":"tests"},{"id":"sb-3","sessionTitle":null}]}"#,
        );
        assert!(error.is("sandbox_limit"));
        let text = limit_message(&error);
        assert!(
            text.starts_with("The 2 sandboxes that may run at once are all busy: “Fix CI” on MacBook, “Docs” (sandbox tests), another session."),
            "{text}"
        );
        assert!(!text.contains("sb-"), "no ids: {text}");
        assert!(
            text.contains("on this computer instead")
                && text.contains("wait for one of them to finish")
                && text.contains("Settings → Cloud"),
            "{text}"
        );

        let gpu = refusal(
            422,
            br#"{"error":"gpu_unavailable","message":"No GPU machines are available yet."}"#,
        );
        assert_eq!(gpu.message, "No GPU machines are available yet.");
        // The provider's own words, marked as the provider's.
        let refused = refusal(
            402,
            br#"{"error":"provider_refused","message":"Boat needs a payment method.","billingUrl":"https://boat.dev/billing"}"#,
        );
        assert_eq!(
            halterio_proto::cloud_provider_problem(&refused.message),
            Some(halterio_proto::CloudProviderProblem::Refused)
        );
        assert!(refused.message.ends_with("Boat needs a payment method."));
        assert_eq!(refusal(503, b"oops").code, None);
        assert!(!refused.nothing_connected());

        // Nothing connected: a create (402), and a list with no machine left
        // (503, with the reason). Any other 503 says nothing about it.
        for (status, body, nothing) in [
            (402, r#"{"error":"provider_not_connected"}"#, true),
            (
                503,
                r#"{"error":"unavailable","reason":"provider_not_connected"}"#,
                true,
            ),
            (503, r#"{"error":"unavailable"}"#, false),
        ] {
            let error = refusal(status, body.as_bytes());
            assert_eq!(error.nothing_connected(), nothing, "{body}");
        }
    }

    /// An edge with no provider to offer: its refusal of a create doesn't
    /// send the person to connect one.
    #[tokio::test]
    async fn a_create_with_no_provider_to_connect_says_there_is_no_cloud() {
        let refused = |url: String| async move {
            HttpSandboxEdge::new(
                url,
                "org",
                Credential::Person(Arc::new(halterio_rpc::StaticToken("t".into()))),
            )
            .create(&CreateSandbox::default())
            .await
            .unwrap_err()
        };
        let none = refused(answers(r#"{"providers":[],"connections":[]}"#).await).await;
        assert_eq!(none.message, halterio_proto::CLOUD_NOT_OFFERED);
        assert!(none.nothing_connected() && none.status == 402);
        let some = refused(answers(r#"{"providers":[{"id":"boat","name":"Boat"}]}"#).await).await;
        assert!(halterio_proto::needs_cloud_provider(&some.message));
    }

    /// An edge that refuses a create for want of a provider, with this
    /// provider list.
    async fn answers(providers: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut head = vec![0u8; 8192];
                let read = stream.read(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..read]).to_string();
                let (status, body) = if head.starts_with("GET /cloud/org/providers ") {
                    (200, providers)
                } else {
                    (
                        402,
                        r#"{"error":"provider_not_connected","message":"Connect a cloud provider."}"#,
                    )
                };
                let out = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(out.as_bytes()).await;
            }
        });
        url
    }

    #[test]
    fn activity_says_busy_only_when_told() {
        let quiet = serde_json::to_value(Activity::default()).unwrap();
        assert!(quiet.get("busy").is_none());
        let done = serde_json::to_value(Activity {
            busy: Some(false),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(done["busy"], false);
    }

    #[test]
    fn create_carries_needs_only_when_there_are_some() {
        let body = CreateSandbox {
            key: "mac:c1".into(),
            session_id: "c1".into(),
            host_device_id: "mac".into(),
            ..Default::default()
        };
        let plain =
            serde_json::to_value(body.clone().with_needs(&SandboxNeeds::default())).unwrap();
        assert!(plain.get("needs").is_none());
        let big = body.with_needs(&SandboxNeeds {
            cores: Some(8),
            ..Default::default()
        });
        assert_eq!(
            serde_json::to_value(big).unwrap()["needs"],
            json!({"vcpu": 8})
        );
    }
}
