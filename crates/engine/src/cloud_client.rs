//! Laptop-side Cloud + credential vault calls (docs/design/cloud-device.md,
//! "Engine changes → Laptop side").
//!
//! A session run on Cloud (the checkout picker's Cloud, on a project whose
//! GitHub repository Cloud reaches) gets its own *session device* in its own
//! sandbox; the account's one logical Cloud device id has no engine and is
//! what provider connections are authorized for. This module holds the edge
//! client for the account, its sessions and the vault.
//!
//! Every edge call acts for the signed-in user with their own bearer — the
//! RPCs that reach this module are IPC-only, never routed by `targetDeviceId`.
//! A runtime that cannot use Cloud at all (local-only profile, development
//! without an edge, signed out, no organization) answers the status calls with
//! `available: false` and never touches the network.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use halterio_proto::{
    CloudComputer, CloudComputerScreen, CloudComputers, CloudProviderFlow, CloudProviderFlowState,
    CloudProviderProgress, CloudProviderUse, CloudProviders, CloudSession, CloudSessions,
    CloudStatus, CloudUse, ScreenView, GithubConnectProgress, GithubDeviceFlow, GithubRepo, VaultAccount,
    VaultProvider, VaultStatus,
};

#[derive(Deserialize)]
struct AccountList {
    #[serde(default)]
    accounts: Vec<VaultAccount>,
}
use halterio_rpc::{RpcError, RpcReply, TokenError, TokenSource, methods, parse_params};

use crate::EngineError;
use crate::http_error::describe_http_error;

mod bot_account;

/// Edge calls here are a few DO hops; the vault adds, for GitHub polls and
/// repository listings, a github.com round trip or two.
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Shown when a mutation is attempted on a runtime that can't use Cloud.
pub(crate) const UNAVAILABLE: &str =
    "Cloud needs a signed-in Halterio account with sync on. Sign in from Settings → Account.";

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

/// Lifecycle actions on one session's sandbox
/// (`POST /cloud/{orgId}/sessions/{chatId}/{action}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    Wake,
    Sleep,
}

impl SessionAction {
    fn path(self) -> &'static str {
        match self {
            SessionAction::Wake => "wake",
            SessionAction::Sleep => "sleep",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            SessionAction::Wake => "Wake the Cloud session",
            SessionAction::Sleep => "Put the Cloud session to sleep",
        }
    }
}

/// `POST /cloud/{orgId}/computers/{id}/start|stop|update`, `DELETE …/{id}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerAction {
    Start,
    Stop,
    /// Move a running one to the latest release (HC13).
    Update,
    Delete,
}

/// The edge's pairing reply: the offer and where to dial it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerPairing {
    pub link: String,
    pub address: String,
    pub name: String,
}

/// How often a screen the edge reports `pending` is asked for again, and
/// for how long. A stream comes up in seconds (4 s measured for a first
/// browser stream); one Boat can't start takes it over a minute to say so,
/// which nobody should sit through.
const SCREEN_POLL: Duration = Duration::from_secs(3);
const SCREEN_WAIT: Duration = Duration::from_secs(45);

/// An edge from before the screen route answers its plain 404 ("Not
/// found."), which reads as if the computer were missing. Say what it is:
/// the app is ahead of the servers. An unknown computer has its own message
/// and is left alone.
fn screen_route_missing(error: EngineError) -> EngineError {
    route_missing(error, "show a Cloud computer's screen")
}

/// [`screen_route_missing`] for any route: `what` the servers can't do yet.
fn route_missing(error: EngineError, what: &str) -> EngineError {
    let text = error.to_string();
    if text == "Not found." || text.ends_with(": not found.") {
        return EngineError::Other(format!(
            "Halterio's servers can't {what} yet. They need an update."
        ));
    }
    error
}

/// The edge's screen reply: the page, or nothing yet (`pending`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreenReply {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    expires_at: Option<i64>,
}

/// How long a call waits for a Cloud computer it woke.
const WAKE_TIMEOUT: Duration = Duration::from_secs(180);
/// How long an update is followed: a download, a restart, and retries.
const UPDATE_FOLLOW: Duration = Duration::from_secs(15 * 60);
/// How long "this paired host isn't a Cloud computer" is believed.
const NOT_A_COMPUTER_TTL: Duration = Duration::from_secs(60);

fn not_a_computer_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>> {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> =
        OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn not_a_computer_recently(device_id: &str) -> bool {
    let cache = not_a_computer_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache
        .get(device_id)
        .is_some_and(|at| at.elapsed() < NOT_A_COMPUTER_TTL)
}

fn remember_not_a_computer(device_id: &str) {
    let mut cache = not_a_computer_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|_, at| at.elapsed() < NOT_A_COMPUTER_TTL);
    cache.insert(device_id.to_owned(), std::time::Instant::now());
}

/// This computer's name as the Cloud computer lists its controller: the
/// edge takes letters, digits, spaces and `._-`, up to 63.
pub(crate) fn pairing_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
        .collect();
    let cleaned = cleaned.trim().trim_start_matches(['.', '_', '-', ' ']);
    let cleaned: String = cleaned.chars().take(63).collect();
    if cleaned.is_empty() { "Halterio".into() } else { cleaned }
}

/// Shown for anything forwarded to the logical Cloud device, which has no
/// engine: work happens on a session's own device.
pub const ACCOUNT_DEVICE_HAS_NO_ENGINE: &str = "Cloud itself isn't a machine — open a session";

/// The edge client for one account + organization, or the "unavailable"
/// stand-in. Cheap to clone.
#[derive(Clone)]
pub struct CloudClient {
    target: Option<Arc<Target>>,
}

struct Target {
    edge_url: String,
    org_id: String,
    token: Arc<dyn TokenSource>,
    http: reqwest::Client,
}

/// Why a request produced no value.
enum Failure {
    /// A read the edge can't route (404 / 501: an edge from before Cloud) or
    /// has nothing for (503: no vault binding, or no cloud provider connected
    /// and no machine left, which it says), or a 404 on a delete. Status
    /// reads turn it into `available: false`; anything else shows the error.
    Missing(u16, EngineError),
    /// The edge didn't answer, or is in trouble (any other 5xx, 429): that
    /// says nothing about what was asked, so it is never "not offered".
    Trouble(EngineError),
    Error(EngineError),
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        Failure::Error(error)
    }
}

impl CloudClient {
    /// A runtime that can't use Cloud: status reads answer `available: false`
    /// without a network call; mutations fail with a sign-in hint.
    pub fn unavailable() -> Self {
        Self { target: None }
    }

    /// Calls `{edge_url}/cloud/{org_id}/…` and `{edge_url}/vault/{org_id}/…`
    /// with `token`'s current bearer.
    pub fn new(
        edge_url: impl Into<String>,
        org_id: impl Into<String>,
        token: Arc<dyn TokenSource>,
    ) -> Self {
        Self::with_http(edge_url, org_id, token, http())
    }

    fn with_http(
        edge_url: impl Into<String>,
        org_id: impl Into<String>,
        token: Arc<dyn TokenSource>,
        http: reqwest::Client,
    ) -> Self {
        let org_id = org_id.into();
        if org_id.trim().is_empty() {
            return Self::unavailable();
        }
        Self {
            target: Some(Arc::new(Target {
                edge_url: edge_url.into(),
                org_id,
                token,
                http,
            })),
        }
    }

    pub fn is_available(&self) -> bool {
        self.target.is_some()
    }

    fn target(&self) -> Result<&Target, EngineError> {
        self.target
            .as_deref()
            .ok_or_else(|| EngineError::Other(UNAVAILABLE.into()))
    }

    // ── Cloud device ────────────────────────────────────────────────────────

    /// `GET /cloud/{orgId}`.
    pub async fn status(&self) -> Result<CloudStatus, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(CloudStatus::default());
        };
        match target
            .call::<CloudStatus>(reqwest::Method::GET, &["cloud"], &[], None, "Cloud status")
            .await
        {
            // The edge says whether this account has a Cloud to use (a
            // provider connected, or a machine left): never assumed from a 200.
            Ok(status) => Ok(status),
            // The edge failing for a moment is an error to retry, never "not
            // offered", which would hide Cloud until restart.
            Err(Failure::Missing(..)) => Ok(CloudStatus::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `POST /cloud/{orgId}/enable` with `{}` — instant: mints and registers
    /// the logical Cloud device (sandboxes come per session).
    pub async fn enable(&self) -> Result<CloudStatus, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(CloudStatus::default());
        };
        target
            .call::<CloudStatus>(
                reqwest::Method::POST,
                &["cloud", "enable"],
                &[],
                Some(serde_json::json!({})),
                "Turn on Cloud",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `DELETE /cloud/{orgId}` — explicit, permanent.
    pub async fn delete(&self) -> Result<CloudStatus, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(CloudStatus::default());
        };
        target
            .call::<CloudStatus>(
                reqwest::Method::DELETE,
                &["cloud"],
                &[],
                None,
                "Delete Cloud",
            )
            .await
            .map_err(Failure::into_error)
    }

    // ── Cloud sessions ──────────────────────────────────────────────────────

    /// `GET /cloud/{orgId}/sessions`.
    pub async fn sessions(&self) -> Result<CloudSessions, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(CloudSessions::default());
        };
        match target
            .call::<CloudSessions>(
                reqwest::Method::GET,
                &["cloud", "sessions"],
                &[],
                None,
                "Cloud sessions",
            )
            .await
        {
            Ok(sessions) => Ok(CloudSessions {
                available: true,
                ..sessions
            }),
            Err(Failure::Missing(..)) => Ok(CloudSessions::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `POST /cloud/{orgId}/sessions` with `{chatId, spaceId, repo, branch?}` — idempotent
    /// per chat; mints the session device and starts provisioning.
    pub async fn create_session(
        &self,
        chat_id: &str,
        space_id: &str,
        repo: &GithubRepo,
        branch: Option<&str>,
    ) -> Result<CloudSession, EngineError> {
        let mut body = serde_json::json!({
            "chatId": chat_id,
            "spaceId": space_id,
            "repo": {
                "fullName": repo.full_name,
                "cloneUrl": repo.clone_url,
                "defaultBranch": repo.default_branch,
            },
        });
        if let Some(branch) = branch {
            body["branch"] = serde_json::Value::String(branch.to_owned());
        }
        self.target()?
            .call::<CloudSession>(
                reqwest::Method::POST,
                &["cloud", "sessions"],
                &[],
                Some(body),
                "Start a Cloud session",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `POST /cloud/{orgId}/sessions/{chatId}/{wake|sleep}`.
    pub async fn session_action(
        &self,
        chat_id: &str,
        action: SessionAction,
    ) -> Result<CloudSession, EngineError> {
        require_id(chat_id, "chatId")?;
        self.target()?
            .call::<CloudSession>(
                reqwest::Method::POST,
                &["cloud", "sessions", chat_id, action.path()],
                &[],
                Some(serde_json::json!({})),
                action.verb(),
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `POST /cloud/{orgId}/sessions` from a Cloud machine: a delegate of the
    /// chat it runs (`parent_chat_id`), on a machine of its own, cloning the
    /// parent's repository. The edge writes the delegate's chat row.
    pub async fn create_child_session(
        &self,
        chat_id: &str,
        parent_chat_id: &str,
        branch: Option<&str>,
        config: Option<&halterio_proto::ChatConfig>,
    ) -> Result<CloudSession, EngineError> {
        require_id(chat_id, "chatId")?;
        require_id(parent_chat_id, "parentChatId")?;
        let mut body = serde_json::json!({ "chatId": chat_id, "parentChatId": parent_chat_id });
        if let Some(branch) = branch {
            body["branch"] = serde_json::Value::String(branch.to_owned());
        }
        if let Some(config) = config {
            body["config"] = serde_json::to_value(config)
                .map_err(|e| EngineError::Other(format!("chat config: {e}")))?;
        }
        self.target()?
            .call::<CloudSession>(
                reqwest::Method::POST,
                &["cloud", "sessions"],
                &[],
                Some(body),
                "Start a Cloud session",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `DELETE /cloud/{orgId}/sessions/{chatId}` — the sandbox and anything
    /// uncommitted in it; the transcript stays.
    pub async fn delete_session(&self, chat_id: &str) -> Result<CloudSession, EngineError> {
        require_id(chat_id, "chatId")?;
        self.target()?
            .call::<CloudSession>(
                reqwest::Method::DELETE,
                &["cloud", "sessions", chat_id],
                &[],
                None,
                "Delete the Cloud session",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `GET /vault/{orgId}/github/repos[?q=]` — the vault calls GitHub with
    /// the account's connection; the token never leaves it.
    pub async fn github_repos(&self, query: Option<&str>) -> Result<Vec<GithubRepo>, EngineError> {
        #[derive(Deserialize)]
        struct Repos {
            #[serde(default)]
            repos: Vec<GithubRepo>,
        }
        let query: Vec<(&str, &str)> = query
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| ("q", q))
            .into_iter()
            .collect();
        match self
            .target()?
            .call::<Repos>(
                reqwest::Method::GET,
                &["vault", "github", "repos"],
                &query,
                None,
                "GitHub repositories",
            )
            .await
        {
            Ok(repos) => Ok(repos.repos),
            Err(Failure::Missing(404, _)) => Err(EngineError::Other(
                crate::credentials::GITHUB_NOT_CONNECTED.into(),
            )),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `GET /vault/{orgId}/github/branches?repo=owner/name`: branch names
    /// through the user's GitHub connection (the vault calls GitHub).
    pub async fn github_branches(&self, repo: &str) -> Result<Vec<String>, EngineError> {
        #[derive(Deserialize)]
        struct Branches {
            #[serde(default)]
            branches: Vec<String>,
        }
        match self
            .target()?
            .call::<Branches>(
                reqwest::Method::GET,
                &["vault", "github", "branches"],
                &[("repo", repo)],
                None,
                "GitHub branches",
            )
            .await
        {
            Ok(branches) => Ok(branches.branches),
            Err(failure) => Err(failure.into_error()),
        }
    }

    // ── Cloud providers ─────────────────────────────────────────────────────

    /// `GET /cloud/{orgId}/providers`: the person's own cloud provider
    /// accounts and what can be connected. An edge from before them (404)
    /// reads as `available: false`; one failing for a moment is an error.
    pub async fn providers(&self) -> Result<CloudProviders, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(CloudProviders::default());
        };
        match target
            .call::<CloudProviders>(
                reqwest::Method::GET,
                &["cloud", "providers"],
                &[],
                None,
                "Cloud providers",
            )
            .await
        {
            Ok(list) => Ok(list.from_edge()),
            Err(Failure::Missing(..)) => Ok(CloudProviders::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// What to say where nothing is connected: connect a cloud provider, or
    /// that there is no Cloud where the edge has none to connect.
    pub async fn nothing_connected_text(&self) -> &'static str {
        match self.providers().await {
            Ok(list) if !list.available => halterio_proto::CLOUD_NOT_OFFERED,
            _ => halterio_proto::CLOUD_PROVIDER_NEEDED,
        }
    }

    /// `POST …/providers/{provider}/connect {}`: the provider's sign-in page.
    /// No `returnTo`: the page itself says to go back to Halterio.
    pub async fn provider_connect_start(
        &self,
        provider: &str,
    ) -> Result<CloudProviderFlow, EngineError> {
        require_id(provider, "provider")?;
        self.target()?
            .call::<CloudProviderFlow>(
                reqwest::Method::POST,
                &["cloud", "providers", provider, "connect"],
                &[],
                Some(serde_json::json!({})),
                "Connect the cloud provider",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `GET …/providers/flows/{flowId}`. An edge that doesn't answer or is
    /// in trouble says nothing about the sign-in: still pending. An error
    /// ends it.
    pub async fn provider_connect_poll(
        &self,
        flow_id: &str,
    ) -> Result<CloudProviderProgress, EngineError> {
        require_id(flow_id, "flowId")?;
        match self
            .target()?
            .call::<CloudProviderProgress>(
                reqwest::Method::GET,
                &["cloud", "providers", "flows", flow_id],
                &[],
                None,
                "Connect the cloud provider",
            )
            .await
        {
            Ok(progress) => Ok(progress),
            Err(Failure::Trouble(error)) => {
                tracing::debug!(%error, "cloud: the sign-in is asked about again");
                Ok(CloudProviderProgress {
                    state: CloudProviderFlowState::Pending,
                    error: None,
                })
            }
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `PUT …/providers/{provider} {key}`: the edge checks the key with the
    /// provider and keeps it in the vault, for itself only. It is on no
    /// computer, this one included.
    pub async fn provider_put_key(
        &self,
        provider: &str,
        key: &str,
    ) -> Result<CloudProviders, EngineError> {
        require_id(provider, "provider")?;
        let key = pasted_key(key)?;
        self.target()?
            .call::<CloudProviders>(
                reqwest::Method::PUT,
                &["cloud", "providers", provider],
                &[],
                Some(serde_json::json!({ "key": key })),
                "Connect the cloud provider",
            )
            .await
            .map(CloudProviders::from_edge)
            .map_err(Failure::into_error)
    }

    /// `POST …/providers/default {use, connectionId}`.
    pub async fn provider_default(
        &self,
        what: CloudProviderUse,
        connection_id: &str,
    ) -> Result<CloudProviders, EngineError> {
        require_id(connection_id, "connectionId")?;
        self.target()?
            .call::<CloudProviders>(
                reqwest::Method::POST,
                &["cloud", "providers", "default"],
                &[],
                Some(serde_json::json!({ "use": what, "connectionId": connection_id })),
                "Choose the cloud provider",
            )
            .await
            .map(CloudProviders::from_edge)
            .map_err(Failure::into_error)
    }

    /// `DELETE …/providers/{provider}[?forget=1]`. Refused while Halterio has
    /// machines there, unless `forget`.
    pub async fn provider_disconnect(
        &self,
        provider: &str,
        forget: bool,
    ) -> Result<CloudProviders, EngineError> {
        require_id(provider, "provider")?;
        let query: &[(&str, &str)] = if forget { &[("forget", "1")] } else { &[] };
        self.target()?
            .call::<CloudProviders>(
                reqwest::Method::DELETE,
                &["cloud", "providers", provider],
                query,
                None,
                "Disconnect the cloud provider",
            )
            .await
            .map(CloudProviders::from_edge)
            .map_err(Failure::into_error)
    }

    /// `PUT /cloud/{orgId}/use`: how the person wants agents to use Cloud.
    /// Any fields of the setting; the answer is all of it.
    pub async fn set_use(&self, change: &serde_json::Value) -> Result<CloudUse, EngineError> {
        let body = halterio_proto::cloud_use_change(change).map_err(EngineError::Other)?;
        self.target()?
            .call::<CloudUse>(
                reqwest::Method::PUT,
                &["cloud", "use"],
                &[],
                Some(body),
                "Change how agents use Cloud",
            )
            .await
            .map_err(Failure::into_error)
    }

    // ── Cloud computers ─────────────────────────────────────────────────────

    /// `GET /cloud/{orgId}/computers`. With nothing connected and no machine
    /// left, or an edge without them, `available: false`; the edge failing
    /// for a moment is an error, never an empty list.
    pub async fn computers(&self) -> Result<CloudComputers, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(CloudComputers::default());
        };
        match target
            .call::<CloudComputers>(
                reqwest::Method::GET,
                &["cloud", "computers"],
                &[],
                None,
                "Cloud computers",
            )
            .await
        {
            Ok(list) => Ok(CloudComputers {
                available: true,
                ..list
            }),
            Err(Failure::Missing(..)) => Ok(CloudComputers::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `POST /cloud/{orgId}/computers {machine?, provider?}`: without a
    /// provider, on the default one.
    pub async fn add_computer(
        &self,
        machine: Option<&str>,
        provider: Option<&str>,
    ) -> Result<CloudComputer, EngineError> {
        let mut body = serde_json::json!({});
        if let Some(machine) = machine {
            body["machine"] = serde_json::json!(machine);
        }
        if let Some(provider) = provider {
            body["provider"] = serde_json::json!(provider);
        }
        self.target()?
            .call::<CloudComputer>(
                reqwest::Method::POST,
                &["cloud", "computers"],
                &[],
                Some(body),
                "Add a Cloud computer",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `POST …/computers/{id}/start|stop` or `DELETE …/computers/{id}`.
    pub async fn computer_action(
        &self,
        id: &str,
        action: ComputerAction,
    ) -> Result<CloudComputer, EngineError> {
        require_id(id, "computer id")?;
        let target = self.target()?;
        let result = match action {
            ComputerAction::Delete => {
                target
                    .call::<CloudComputer>(
                        reqwest::Method::DELETE,
                        &["cloud", "computers", id],
                        &[],
                        None,
                        "Delete the Cloud computer",
                    )
                    .await
            }
            ComputerAction::Start | ComputerAction::Stop | ComputerAction::Update => {
                let (path, what) = match action {
                    ComputerAction::Start => ("start", "Start the Cloud computer"),
                    ComputerAction::Stop => ("stop", "Stop the Cloud computer"),
                    _ => ("update", "Update the Cloud computer"),
                };
                target
                    .call::<CloudComputer>(
                        reqwest::Method::POST,
                        &["cloud", "computers", id, path],
                        &[],
                        Some(serde_json::json!({})),
                        what,
                    )
                    .await
            }
        };
        result.map_err(Failure::into_error)
    }

    /// Follow an update (`ComputerAction::Update`) until the computer leaves
    /// `updating`, reading the list every `poll`: its state then, or `None`
    /// when it's gone or the edge didn't answer before [`UPDATE_FOLLOW`].
    pub async fn await_update(&self, id: &str, poll: Duration) -> Option<CloudComputer> {
        let deadline = tokio::time::Instant::now() + UPDATE_FOLLOW;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(poll).await;
            let Ok(list) = self.computers().await else {
                continue;
            };
            let computer = list.computers.into_iter().find(|c| c.id == id)?;
            if computer.state != "updating" {
                return Some(computer);
            }
        }
        None
    }

    /// `POST …/computers/{id}/pair {name, deviceId}` → a one-time offer for
    /// this engine. `device_id` is this engine's id in the account device
    /// directory: the edge binds the offer to the key listed there (D-05).
    pub async fn pair_computer(
        &self,
        id: &str,
        name: &str,
        device_id: &str,
    ) -> Result<ComputerPairing, EngineError> {
        require_id(id, "computer id")?;
        self.target()?
            .call::<ComputerPairing>(
                reqwest::Method::POST,
                &["cloud", "computers", id, "pair"],
                &[],
                Some(serde_json::json!({ "name": pairing_name(name), "deviceId": device_id })),
                "Connect the Cloud computer",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `POST …/computers/{device_id}/repos {repo}`: let the Cloud computer
    /// whose engine is `device_id` reach the GitHub repository `repo`
    /// (`owner/name`). It gets tokens for no other (C-02), so this goes out
    /// before it is asked to work there.
    pub async fn allow_computer_repo(
        &self,
        device_id: &str,
        repo: &str,
    ) -> Result<(), EngineError> {
        require_id(device_id, "device id")?;
        self.target()?
            .call_raw(
                reqwest::Method::POST,
                &["cloud", "computers", device_id, "repos"],
                &[],
                Some(serde_json::json!({ "repo": repo })),
                "Give the Cloud computer access to the repository",
            )
            .await
            .map(drop)
            .map_err(Failure::into_error)
    }

    /// `POST …/computers/{id}/screen {view, theme}` → a page that plays the
    /// running computer's screen. The edge answers `pending` while the
    /// machine's host is still preparing the stream (the first one after a
    /// start can take a while): asked again every [`SCREEN_POLL`] for up to
    /// [`SCREEN_WAIT`]. Refused for anything but an `https` page: it goes
    /// straight into a web view.
    pub async fn computer_screen(
        &self,
        id: &str,
        view: ScreenView,
        dark: bool,
    ) -> Result<CloudComputerScreen, EngineError> {
        self.computer_screen_within(id, view, dark, SCREEN_POLL, SCREEN_WAIT)
            .await
    }

    /// `POST …/computers/{id}/open {url}`: open `url` in the browser the
    /// `browser` view streams. The edge checks the address and refuses while
    /// that browser isn't running.
    pub async fn computer_open_link(&self, id: &str, url: &str) -> Result<(), EngineError> {
        require_id(id, "computer id")?;
        self.target()?
            .call_raw(
                reqwest::Method::POST,
                &["cloud", "computers", id, "open"],
                &[],
                Some(serde_json::json!({ "url": url })),
                "Open the link in the Cloud browser",
            )
            .await
            .map(drop)
            .map_err(Failure::into_error)
            .map_err(|error| route_missing(error, "open links in the Cloud browser"))
    }

    async fn computer_screen_within(
        &self,
        id: &str,
        view: ScreenView,
        dark: bool,
        poll: Duration,
        wait: Duration,
    ) -> Result<CloudComputerScreen, EngineError> {
        require_id(id, "computer id")?;
        let target = self.target()?;
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let reply = target
                .call::<ScreenReply>(
                    reqwest::Method::POST,
                    &["cloud", "computers", id, "screen"],
                    &[],
                    Some(serde_json::json!({
                        "view": view.as_str(),
                        "theme": if dark { "dark" } else { "light" },
                    })),
                    "Show the Cloud computer's screen",
                )
                .await
                .map_err(Failure::into_error)
                .map_err(screen_route_missing)?;
            if let (Some(url), Some(expires_at)) = (reply.url, reply.expires_at) {
                if !url.starts_with("https://") {
                    return Err(EngineError::Other(
                        "The Cloud computer's screen came back without a secure address".into(),
                    ));
                }
                return Ok(CloudComputerScreen {
                    view,
                    url,
                    expires_at,
                });
            }
            if tokio::time::Instant::now() + poll > deadline {
                return Err(EngineError::Other(
                    "The stream didn't start in time. Try again in a minute.".into(),
                ));
            }
            tokio::time::sleep(poll).await;
        }
    }

    /// The paired host `device_id` is one of the user's Cloud computers that
    /// isn't running: start it through the edge and wait until it runs
    /// (`Ok(true)`). `Ok(false)` when it isn't a Cloud computer (or the
    /// runtime can't use Cloud). Remembered for a minute, so an offline
    /// ordinary host doesn't ask the edge on every call.
    pub async fn wake_computer_of_device(&self, device_id: &str) -> Result<bool, EngineError> {
        if self.target.is_none() || not_a_computer_recently(device_id) {
            return Ok(false);
        }
        let deadline = tokio::time::Instant::now() + WAKE_TIMEOUT;
        let mut started = false;
        loop {
            let list = self.computers().await?;
            let Some(computer) = list
                .computers
                .into_iter()
                .find(|c| c.device_id.as_deref() == Some(device_id))
            else {
                remember_not_a_computer(device_id);
                return Ok(false);
            };
            match computer.state.as_str() {
                "ready" => return Ok(true),
                "stopped" | "error" if !started => {
                    started = true;
                    tracing::info!(device_id, computer = %computer.id, "waking the Cloud computer for a call");
                    self.computer_action(&computer.id, ComputerAction::Start).await?;
                }
                "deleting" => {
                    return Err(EngineError::Other(format!("{} is being deleted", computer.name)));
                }
                "error" => {
                    return Err(EngineError::Other(format!(
                        "{} didn't start: {}",
                        computer.name,
                        computer.error.as_deref().unwrap_or("unknown error")
                    )));
                }
                _ => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(EngineError::Other(format!(
                    "{} didn't start in time; try again in a minute",
                    computer.name
                )));
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    // ── Credential vault ────────────────────────────────────────────────────

    /// `GET /vault/{orgId}`. A vault binding that isn't deployed (404 / 501 /
    /// 503) reads as `available: false`, like a signed-out runtime.
    pub async fn vault_status(&self) -> Result<VaultStatus, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(VaultStatus::default());
        };
        match target
            .call::<VaultStatus>(reqwest::Method::GET, &["vault"], &[], None, "Vault status")
            .await
        {
            Ok(status) => Ok(available_vault(status)),
            Err(Failure::Missing(..)) => Ok(VaultStatus::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `PUT /vault/{orgId}/credentials/{provider}` with
    /// `{material: {key}, authorizedDevices}` — the user's own API key.
    pub async fn put_api_key(
        &self,
        provider: VaultProvider,
        key: &str,
        authorized_devices: Vec<String>,
    ) -> Result<VaultStatus, EngineError> {
        if !matches!(
            provider,
            VaultProvider::AnthropicKey | VaultProvider::OpenaiKey
        ) {
            return Err(EngineError::Other(format!(
                "{} is not an API-key provider (use anthropic-key or openai-key)",
                provider.as_str()
            )));
        }
        let key = pasted_key(key)?;
        self.put_credential(
            provider,
            serde_json::json!({ "key": key }),
            authorized_devices,
        )
        .await
    }

    /// `PUT /vault/{orgId}/credentials/anthropic-key` with
    /// `{material: {key, plan?}, authorizedDevices}`: a Claude plan token
    /// (`claude setup-token` on the user's computer) and the plan that
    /// computer's Claude login has. Cloud machines give it to Claude Code as
    /// `CLAUDE_CODE_OAUTH_TOKEN` (docs/design/agent-sign-in.md §3.6).
    pub async fn put_claude_plan_token(
        &self,
        token: &str,
        plan: Option<&str>,
        authorized_devices: Vec<String>,
    ) -> Result<VaultStatus, EngineError> {
        let token = token.trim();
        if !crate::credentials::is_claude_plan_token(token)
            || token.chars().any(char::is_whitespace)
        {
            return Err(EngineError::Other(
                "That isn't a Claude plan token (`claude setup-token` prints one).".into(),
            ));
        }
        let mut material = serde_json::json!({ "key": token });
        if let Some(plan) = plan {
            material["plan"] = serde_json::json!(plan);
        }
        self.put_credential(VaultProvider::AnthropicKey, material, authorized_devices)
            .await
    }

    async fn put_credential(
        &self,
        provider: VaultProvider,
        material: serde_json::Value,
        authorized_devices: Vec<String>,
    ) -> Result<VaultStatus, EngineError> {
        let body = serde_json::json!({
            "material": material,
            "authorizedDevices": authorized_devices,
        });
        self.target()?
            .call::<VaultStatus>(
                reqwest::Method::PUT,
                &["vault", "credentials", provider.as_str()],
                &[],
                Some(body),
                "Save credential",
            )
            .await
            .map(available_vault)
            .map_err(Failure::into_error)
    }

    /// `GET /vault/{orgId}/accounts/{provider}` — every stored login.
    pub async fn vault_accounts(
        &self,
        provider: VaultProvider,
    ) -> Result<Vec<VaultAccount>, EngineError> {
        self.target()?
            .call::<AccountList>(
                reqwest::Method::GET,
                &["vault", "accounts", provider.as_str()],
                &[],
                None,
                "Cloud accounts",
            )
            .await
            .map(|list| list.accounts)
            .map_err(Failure::into_error)
    }

    /// `POST /vault/{orgId}/accounts/{provider}/active {slot}` — the login
    /// Cloud uses (`None`: none of this provider's).
    pub async fn vault_activate(
        &self,
        provider: VaultProvider,
        slot: Option<&str>,
    ) -> Result<Vec<VaultAccount>, EngineError> {
        self.target()?
            .call::<AccountList>(
                reqwest::Method::POST,
                &["vault", "accounts", provider.as_str(), "active"],
                &[],
                Some(serde_json::json!({ "slot": slot })),
                "Switch the Cloud account",
            )
            .await
            .map(|list| list.accounts)
            .map_err(Failure::into_error)
    }

    /// `DELETE /vault/{orgId}/accounts/{provider}/{slot}`.
    pub async fn vault_forget(
        &self,
        provider: VaultProvider,
        slot: &str,
    ) -> Result<Vec<VaultAccount>, EngineError> {
        self.target()?
            .call::<AccountList>(
                reqwest::Method::DELETE,
                &["vault", "accounts", provider.as_str(), slot],
                &[],
                None,
                "Remove the Cloud account",
            )
            .await
            .map(|list| list.accounts)
            .map_err(Failure::into_error)
    }

    /// `PATCH /vault/{orgId}/credentials/{provider}` with `{authorizedDevices}`.
    pub async fn authorize(
        &self,
        provider: VaultProvider,
        authorized_devices: Vec<String>,
    ) -> Result<VaultStatus, EngineError> {
        self.target()?
            .call::<VaultStatus>(
                reqwest::Method::PATCH,
                &["vault", "credentials", provider.as_str()],
                &[],
                Some(serde_json::json!({ "authorizedDevices": authorized_devices })),
                "Update devices",
            )
            .await
            .map(available_vault)
            .map_err(Failure::into_error)
    }

    /// `DELETE /vault/{orgId}/credentials/{provider}`.
    pub async fn disconnect(&self, provider: VaultProvider) -> Result<VaultStatus, EngineError> {
        self.target()?
            .call::<VaultStatus>(
                reqwest::Method::DELETE,
                &["vault", "credentials", provider.as_str()],
                &[],
                None,
                "Disconnect",
            )
            .await
            .map(available_vault)
            .map_err(Failure::into_error)
    }

    /// `POST /vault/{orgId}/devices/{deviceId}/revoke`.
    pub async fn revoke_device(&self, device_id: &str) -> Result<VaultStatus, EngineError> {
        if device_id.trim().is_empty() {
            return Err(EngineError::Other("deviceId is required".into()));
        }
        self.target()?
            .call::<VaultStatus>(
                reqwest::Method::POST,
                &["vault", "devices", device_id, "revoke"],
                &[],
                Some(serde_json::json!({})),
                "Revoke device",
            )
            .await
            .map(available_vault)
            .map_err(Failure::into_error)
    }

    /// `POST /vault/{orgId}/github/device` with `{authorizedDevices}`.
    pub async fn github_start(
        &self,
        authorized_devices: Vec<String>,
    ) -> Result<GithubDeviceFlow, EngineError> {
        self.target()?
            .call::<GithubDeviceFlow>(
                reqwest::Method::POST,
                &["vault", "github", "device"],
                &[],
                Some(serde_json::json!({ "authorizedDevices": authorized_devices })),
                "Connect GitHub",
            )
            .await
            .map_err(Failure::into_error)
    }

    /// `POST /vault/{orgId}/github/device/{flowId}`.
    pub async fn github_poll(&self, flow_id: &str) -> Result<GithubConnectProgress, EngineError> {
        if flow_id.trim().is_empty() {
            return Err(EngineError::Other("flowId is required".into()));
        }
        self.target()?
            .call::<GithubConnectProgress>(
                reqwest::Method::POST,
                &["vault", "github", "device", flow_id],
                &[],
                Some(serde_json::json!({})),
                "Connect GitHub",
            )
            .await
            .map_err(Failure::into_error)
    }
}

// ── RPC surface ─────────────────────────────────────────────────────────────

/// The IPC-only methods this module answers (none are in `forwardable`).
pub(crate) fn handles(method: &str) -> bool {
    bot_account::handles(method) || matches!(
        method,
        methods::CLOUD_STATUS
            | methods::CLOUD_ENABLE
            | methods::CLOUD_DELETE
            | methods::CLOUD_PROVIDERS
            | methods::CLOUD_PROVIDER_CONNECT_START
            | methods::CLOUD_PROVIDER_CONNECT_POLL
            | methods::CLOUD_PROVIDER_PUT_KEY
            | methods::CLOUD_PROVIDER_DEFAULT
            | methods::CLOUD_PROVIDER_DISCONNECT
            | methods::SET_CLOUD_USE
            | methods::CLOUD_SESSIONS
            | methods::CLOUD_SESSION_WAKE
            | methods::CLOUD_SESSION_SLEEP
            | methods::CLOUD_SESSION_DELETE
            | methods::VAULT_STATUS
            | methods::VAULT_PUT_API_KEY
            | methods::VAULT_AUTHORIZE
            | methods::VAULT_DISCONNECT
            | methods::VAULT_REVOKE_DEVICE
            | methods::GITHUB_CONNECT_START
            | methods::GITHUB_CONNECT_POLL
            | methods::CLOUD_COMPUTERS
            | methods::CLOUD_COMPUTER_ADD
            | methods::CLOUD_COMPUTER_START
            | methods::CLOUD_COMPUTER_STOP
            | methods::CLOUD_COMPUTER_DELETE
            | methods::CLOUD_COMPUTER_SCREEN
            | methods::CLOUD_COMPUTER_OPEN_LINK
    )
}

/// Whether answering `method` may have changed what Cloud machines run on
/// (a poll connects the provider when the person finished signing in) or how
/// many of them agents may run, so what this engine remembers of the
/// account is stale.
pub(crate) fn changes_providers(method: &str) -> bool {
    matches!(
        method,
        methods::CLOUD_PROVIDER_CONNECT_POLL
            | methods::CLOUD_PROVIDER_PUT_KEY
            | methods::CLOUD_PROVIDER_DEFAULT
            | methods::CLOUD_PROVIDER_DISCONNECT
            | methods::SET_CLOUD_USE
    )
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AddComputerParams {
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    provider: Option<String>,
}

/// A cloud provider by its id, and `CloudProviderDisconnect`'s switch.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloudProviderParams {
    provider: String,
    #[serde(default)]
    forget: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloudProviderKeyParams {
    provider: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloudProviderDefaultParams {
    r#use: CloudProviderUse,
    connection_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComputerParams {
    pub(crate) id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenLinkParams {
    id: String,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreenParams {
    id: String,
    view: ScreenView,
    /// `light` or `dark` (the default), to match the app around the page.
    #[serde(default)]
    theme: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevicesParams {
    #[serde(default)]
    authorized_devices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PutKeyParams {
    provider: VaultProvider,
    key: String,
    #[serde(default)]
    authorized_devices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderParams {
    provider: VaultProvider,
    #[serde(default)]
    authorized_devices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceParams {
    device_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlowParams {
    flow_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatParams {
    chat_id: String,
}

/// Ids interpolated into an edge path: the edge's own id charset, so a value
/// can never add a path segment or query.
fn require_id(value: &str, what: &str) -> Result<(), EngineError> {
    let ok = !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(EngineError::Other(format!("malformed {what}")))
    }
}

/// An API key as pasted, checked before it goes anywhere.
fn pasted_key(key: &str) -> Result<&str, EngineError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(EngineError::Other("Paste an API key first.".into()));
    }
    if key.chars().any(char::is_whitespace) {
        return Err(EngineError::Other(
            "That doesn't look like an API key (it contains spaces).".into(),
        ));
    }
    Ok(key)
}

/// `{}`-shaped params may arrive as `null` (the frame omits them).
fn params<T: DeserializeOwned>(params: serde_json::Value) -> Result<T, RpcError> {
    parse_params(if params.is_null() {
        serde_json::json!({})
    } else {
        params
    })
}

fn failed(error: EngineError) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// Answer one Cloud / vault method for this runtime's user.
pub(crate) async fn dispatch(
    cloud: CloudClient,
    method: &str,
    raw: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    if bot_account::handles(method) {
        return bot_account::dispatch(&cloud, method, raw).await;
    }
    match method {
        methods::CLOUD_STATUS => RpcReply::value(&cloud.status().await.map_err(failed)?),
        methods::CLOUD_ENABLE => RpcReply::value(&cloud.enable().await.map_err(failed)?),
        methods::CLOUD_DELETE => RpcReply::value(&cloud.delete().await.map_err(failed)?),
        methods::CLOUD_SESSIONS => RpcReply::value(&cloud.sessions().await.map_err(failed)?),
        methods::CLOUD_SESSION_WAKE => {
            let p: ChatParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .session_action(&p.chat_id, SessionAction::Wake)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_SESSION_SLEEP => {
            let p: ChatParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .session_action(&p.chat_id, SessionAction::Sleep)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_SESSION_DELETE => {
            let p: ChatParams = params(raw)?;
            RpcReply::value(&cloud.delete_session(&p.chat_id).await.map_err(failed)?)
        }
        methods::CLOUD_PROVIDERS => RpcReply::value(&cloud.providers().await.map_err(failed)?),
        methods::CLOUD_PROVIDER_CONNECT_START => {
            let p: CloudProviderParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .provider_connect_start(&p.provider)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_PROVIDER_CONNECT_POLL => {
            let p: FlowParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .provider_connect_poll(&p.flow_id)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_PROVIDER_PUT_KEY => {
            let p: CloudProviderKeyParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .provider_put_key(&p.provider, &p.key)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_PROVIDER_DEFAULT => {
            let p: CloudProviderDefaultParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .provider_default(p.r#use, &p.connection_id)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_PROVIDER_DISCONNECT => {
            let p: CloudProviderParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .provider_disconnect(&p.provider, p.forget)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::SET_CLOUD_USE => RpcReply::value(&cloud.set_use(&raw).await.map_err(failed)?),
        methods::CLOUD_COMPUTERS => RpcReply::value(&cloud.computers().await.map_err(failed)?),
        methods::CLOUD_COMPUTER_ADD => {
            let p: AddComputerParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .add_computer(p.machine.as_deref(), p.provider.as_deref())
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_COMPUTER_START | methods::CLOUD_COMPUTER_STOP | methods::CLOUD_COMPUTER_DELETE => {
            let p: ComputerParams = params(raw)?;
            let action = match method {
                methods::CLOUD_COMPUTER_START => ComputerAction::Start,
                methods::CLOUD_COMPUTER_STOP => ComputerAction::Stop,
                _ => ComputerAction::Delete,
            };
            RpcReply::value(&cloud.computer_action(&p.id, action).await.map_err(failed)?)
        }
        methods::CLOUD_COMPUTER_SCREEN => {
            let p: ScreenParams = params(raw)?;
            let dark = p.theme.as_deref() != Some("light");
            RpcReply::value(
                &cloud
                    .computer_screen(&p.id, p.view, dark)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::CLOUD_COMPUTER_OPEN_LINK => {
            let p: OpenLinkParams = params(raw)?;
            cloud
                .computer_open_link(&p.id, &p.url)
                .await
                .map_err(failed)?;
            RpcReply::value(&serde_json::json!({ "ok": true }))
        }
        methods::VAULT_STATUS => RpcReply::value(&cloud.vault_status().await.map_err(failed)?),
        methods::VAULT_PUT_API_KEY => {
            let p: PutKeyParams = params(raw)?;
            // A new key becomes the one Cloud uses (the vault activates it).
            RpcReply::value(
                &cloud
                    .put_api_key(p.provider, &p.key, p.authorized_devices)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::VAULT_AUTHORIZE => {
            let p: ProviderParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .authorize(p.provider, p.authorized_devices)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::VAULT_DISCONNECT => {
            let p: ProviderParams = params(raw)?;
            RpcReply::value(&cloud.disconnect(p.provider).await.map_err(failed)?)
        }
        methods::VAULT_REVOKE_DEVICE => {
            let p: DeviceParams = params(raw)?;
            RpcReply::value(&cloud.revoke_device(&p.device_id).await.map_err(failed)?)
        }
        methods::GITHUB_CONNECT_START => {
            let p: DevicesParams = params(raw)?;
            RpcReply::value(
                &cloud
                    .github_start(p.authorized_devices)
                    .await
                    .map_err(failed)?,
            )
        }
        methods::GITHUB_CONNECT_POLL => {
            let p: FlowParams = params(raw)?;
            RpcReply::value(&cloud.github_poll(&p.flow_id).await.map_err(failed)?)
        }
        other => Err(RpcError::UnknownMethod(other.to_string())),
    }
}

impl Failure {
    fn into_error(self) -> EngineError {
        match self {
            Failure::Missing(_, error) | Failure::Trouble(error) | Failure::Error(error) => error,
        }
    }
}

impl Target {
    /// `{edge}/{root}/{orgId}/{rest…}` — every segment percent-encoded.
    fn url(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<reqwest::Url, EngineError> {
        let mut url = reqwest::Url::parse(&self.edge_url)
            .map_err(|e| EngineError::Other(format!("invalid edge url: {e}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| EngineError::Other("invalid edge url".into()))?;
            path.pop_if_empty();
            let (root, rest) = segments.split_first().expect("a route root");
            path.push(root);
            path.push(&self.org_id);
            path.extend(rest);
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        segments: &[&str],
        query: &[(&str, &str)],
        body: Option<serde_json::Value>,
        what: &str,
    ) -> Result<T, Failure> {
        let bytes = self.call_raw(method, segments, query, body, what).await?;
        serde_json::from_slice::<T>(&bytes).map_err(|e| {
            Failure::Error(EngineError::Other(format!(
                "{what}: unexpected reply from Halterio's servers ({e})"
            )))
        })
    }

    async fn call_raw(
        &self,
        method: reqwest::Method,
        segments: &[&str],
        query: &[(&str, &str)],
        body: Option<serde_json::Value>,
        what: &str,
    ) -> Result<Vec<u8>, Failure> {
        let url = self.url(segments, query)?;
        self.send(method, url, body, what).await
    }

    /// One request to `url` with the account bearer; the reply's bytes, or
    /// the edge's refusal as a [`Failure`].
    async fn send(
        &self,
        method: reqwest::Method,
        url: reqwest::Url,
        body: Option<serde_json::Value>,
        what: &str,
    ) -> Result<Vec<u8>, Failure> {
        let is_read = method == reqwest::Method::GET;
        let is_delete = method == reqwest::Method::DELETE;
        let vault = url.path_segments().is_some_and(|mut all| all.any(|part| part == "vault"));
        let (status, bytes) = self.request(method, url, body, what).await?;
        if (200..300).contains(&status) {
            return Ok(bytes);
        }
        let refusal = serde_json::from_slice::<EdgeErrorBody>(&bytes).unwrap_or_default();
        let nothing_connected = halterio_proto::nothing_connected(
            refusal.error.as_deref(),
            refusal.reason.as_deref(),
        );
        // Refused for want of a provider where there is none to connect:
        // nobody is sent to connect one.
        let error = if nothing_connected && !is_read && self.offers_no_provider().await {
            EngineError::Other(halterio_proto::CLOUD_NOT_OFFERED.into())
        } else {
            edge_error(status, refusal, what)
        };
        // A read the edge can't route, or has nothing for, is "not offered
        // here", not a failure to show.
        let nothing_there = match status {
            404 => is_read || is_delete,
            501 => is_read,
            503 => is_read && (nothing_connected || vault),
            _ => false,
        };
        Err(match status {
            _ if nothing_there => Failure::Missing(status, error),
            429 | 500.. => Failure::Trouble(error),
            _ => Failure::Error(error),
        })
    }

    /// Whether the edge has no cloud provider for this person, to connect or
    /// connected. No when it doesn't say.
    async fn offers_no_provider(&self) -> bool {
        let Ok(url) = self.url(&["cloud", "providers"], &[]) else {
            return false;
        };
        let read = self.request(reqwest::Method::GET, url, None, "Cloud providers");
        matches!(read.await, Ok((200, bytes))
            if serde_json::from_slice::<CloudProviders>(&bytes)
                .is_ok_and(|list| !list.from_edge().available))
    }

    /// One request: the status and the body of whatever the edge answered.
    async fn request(
        &self,
        method: reqwest::Method,
        url: reqwest::Url,
        body: Option<serde_json::Value>,
        what: &str,
    ) -> Result<(u16, Vec<u8>), Failure> {
        let token = self.token.token().await.map_err(token_error)?;
        let mut request = self.http.request(method, url).bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|e| {
            Failure::Trouble(EngineError::Other(format!(
                "Couldn't reach Halterio's servers: {}",
                describe_http_error(e)
            )))
        })?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(|e| {
            Failure::Trouble(EngineError::Other(format!(
                "{what}: the reply was cut off: {}",
                describe_http_error(e)
            )))
        })?;
        Ok((status, bytes.to_vec()))
    }
}

fn available_vault(status: VaultStatus) -> VaultStatus {
    VaultStatus {
        available: true,
        ..status
    }
}

fn token_error(error: TokenError) -> Failure {
    match error {
        TokenError::SignedOut => Failure::Error(EngineError::Other(UNAVAILABLE.into())),
        other => Failure::Trouble(EngineError::Other(format!(
            "Couldn't refresh your Halterio session: {other}"
        ))),
    }
}

/// The edge's `{error, message}` body, and what some answers say beside it.
#[derive(Default, Deserialize)]
struct EdgeErrorBody {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    message: Option<String>,
    /// Why `/computers` and `/sandboxes` have nothing
    /// ([`halterio_proto::nothing_connected`]).
    #[serde(default)]
    reason: Option<String>,
}

/// Turn an edge error reply into text a person can act on. The edge's own
/// `message` is written for users and wins; the code and the status only fill
/// in when it is missing. A cloud provider's refusal also gets the words the
/// apps know it by ([`halterio_proto::provider_refusal`]).
fn edge_error(status: u16, body: EdgeErrorBody, what: &str) -> EngineError {
    let message = body
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    let code = body.error;
    let refused = code
        .as_deref()
        .and_then(|code| halterio_proto::provider_refusal(code, message.as_deref()));
    let text = refused.or(message).unwrap_or_else(|| match (code.as_deref(), status) {
        (Some("disabled"), _) => "The credential vault is turned off for this account.".into(),
        (Some("needs_reconnect"), _) => {
            "The provider rejected the stored sign-in — connect it again from this device.".into()
        }
        (Some("device_revoked"), _) => "That device's access was revoked.".into(),
        (Some("not_authorized"), _) => "That device isn't allowed to use this credential.".into(),
        (Some("upstream"), _) => "The provider didn't answer — try again in a moment.".into(),
        (_, 400) => format!("{what}: the request was rejected."),
        (_, 401) => "Your Halterio session expired — sign in again.".into(),
        (_, 403) => "This account can't manage Cloud for this workspace.".into(),
        (_, 404) => format!("{what}: not found."),
        (_, 409) => "Cloud is busy with another change — try again in a moment.".into(),
        (_, 429) => "Too many requests — try again in a moment.".into(),
        (_, 501 | 503) => "Cloud isn't available on this Halterio server yet.".into(),
        (_, status) if status >= 500 => {
            format!("{what} failed on Halterio's servers ({status}) — try again.")
        }
        (_, status) => format!("{what} failed ({status})."),
    });
    tracing::warn!(status, code = code.as_deref().unwrap_or(""), %what, "cloud: edge refused");
    EngineError::Other(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use halterio_proto::{CloudState, GithubConnectState, VaultConnectionStatus};

    #[derive(Debug, Clone)]
    pub(super) struct Recorded {
        pub(super) method: String,
        pub(super) target: String,
        pub(super) authorization: Option<String>,
        pub(super) body: serde_json::Value,
    }

    pub(super) type Route = fn(&str, &str, &serde_json::Value) -> (u16, serde_json::Value);

    /// A tiny HTTP/1.1 edge: one request per connection, answered by `route`.
    pub(super) struct MockEdge {
        url: String,
        requests: Arc<Mutex<Vec<Recorded>>>,
    }

    impl MockEdge {
        pub(super) async fn start(route: Route) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let log = requests.clone();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let log = log.clone();
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        let mut chunk = [0u8; 4096];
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
                        let mut request_line = lines.next().unwrap_or("").split_whitespace();
                        let method = request_line.next().unwrap_or("").to_string();
                        let target = request_line.next().unwrap_or("").to_string();
                        let mut length = 0usize;
                        let mut authorization = None;
                        for line in lines {
                            if let Some((name, value)) = line.split_once(':') {
                                let value = value.trim();
                                if name.eq_ignore_ascii_case("content-length") {
                                    length = value.parse().unwrap_or(0);
                                } else if name.eq_ignore_ascii_case("authorization") {
                                    authorization = Some(value.to_string());
                                }
                            }
                        }
                        while raw.len() < header_end + length {
                            let Ok(n) = stream.read(&mut chunk).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&chunk[..n]);
                        }
                        let body = serde_json::from_slice(&raw[header_end..])
                            .unwrap_or(serde_json::Value::Null);
                        let (status, reply) = route(&method, &target, &body);
                        log.lock().unwrap().push(Recorded {
                            method,
                            target,
                            authorization,
                            body,
                        });
                        let reply = reply.to_string();
                        let response = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                             content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                            reply.len()
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    });
                }
            });
            Self { url, requests }
        }

        pub(super) fn client(&self, org: &str) -> CloudClient {
            CloudClient::new(
                self.url.clone(),
                org,
                Arc::new(halterio_rpc::StaticToken("user-bearer".into())),
            )
        }

        pub(super) fn requests(&self) -> Vec<Recorded> {
            self.requests.lock().unwrap().clone()
        }
    }

    fn vault_view() -> serde_json::Value {
        serde_json::json!({
            "connections": [{
                "provider": "anthropic-key",
                "status": "connected",
                "authorizedDevices": ["cloud-1"],
                "account": "…abcd",
                "updatedAt": 1_700_000_000_000_i64
            }, {
                // A vault from before SI3 still lists a subscription login:
                // skipped, never an unreadable status.
                "provider": "claude",
                "status": "connected",
                "authorizedDevices": ["cloud-1"],
                "updatedAt": 1_700_000_000_002_i64
            }, {
                "provider": "openai-key",
                "status": "needsReconnect",
                "authorizedDevices": [],
                "updatedAt": 1_700_000_000_001_i64
            }],
            "devices": [{"deviceId": "cloud-1", "kind": "cloud", "enrolledAt": 1}],
            "available": true
        })
    }

    fn edge(method: &str, target: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        match (method, target) {
            ("GET", "/cloud/org_1") => (
                200,
                serde_json::json!({"state": "ready", "deviceId": "cloud-1", "lastActiveAt": 5,
                    "awakeSessions": 1, "maxAwakeSessions": 5, "available": true}),
            ),
            // Nothing connected and no machine left: the edge says no.
            ("GET", "/cloud/org_off") => (
                200,
                serde_json::json!({"state": "off", "awakeSessions": 0, "maxAwakeSessions": 0, "available": false, "provider": "none"}),
            ),
            // The edge failing for a moment.
            ("GET", "/cloud/org_down" | "/cloud/org_down/computers" | "/cloud/org_down/sessions") => (
                503,
                serde_json::json!({"error": "unavailable", "message": "Cloud is temporarily unavailable; try again."}),
            ),
            // The same 503 with nothing connected and no machine left: it
            // says so.
            ("GET", "/cloud/org_off/computers") => (
                503,
                serde_json::json!({"error": "unavailable", "message": "Connect a cloud provider in Halterio’s settings.",
                    "reason": "provider_not_connected"}),
            ),
            ("POST", "/cloud/org_1/enable") => (
                200,
                serde_json::json!({"state": "ready", "deviceId": "cloud-1", "available": true}),
            ),
            ("GET", "/cloud/org_1/sessions") => (
                200,
                serde_json::json!({"sessions": [{"chatId": "chat-1", "deviceId": "cloud-s1",
                    "spaceId": "sp-1", "state": "sleeping", "createdAt": 3}]}),
            ),
            ("POST", "/cloud/org_1/sessions") => {
                assert_eq!(body["chatId"], "chat-2");
                assert_eq!(body["branch"], "feature/x");
                assert_eq!(body["repo"]["fullName"], "acme/app");
                assert_eq!(body["repo"]["defaultBranch"], "main");
                (
                    200,
                    serde_json::json!({"chatId": "chat-2", "deviceId": "cloud-s2",
                        "spaceId": body["spaceId"], "state": "provisioning", "createdAt": 4}),
                )
            }
            ("POST", "/cloud/org_1/sessions/chat-1/wake") => (
                409,
                serde_json::json!({"error": "too_many_awake", "message": "All 5 of your Cloud sessions that may run at once are busy."}),
            ),
            ("POST", "/cloud/org_1/sessions/chat-1/sleep") => (500, serde_json::json!({})),
            ("DELETE", "/cloud/org_1/sessions/chat-1") => (
                200,
                serde_json::json!({"chatId": "chat-1", "deviceId": "cloud-s1",
                    "spaceId": "sp-1", "state": "deleting", "createdAt": 3}),
            ),
            ("DELETE", "/cloud/org_1") => (200, serde_json::json!({"state": "off", "available": true})),
            ("GET", "/vault/org_1") => (200, vault_view()),
            ("PUT", "/vault/org_1/credentials/anthropic-key") => {
                assert_eq!(body["material"]["key"], "sk-ant-secret");
                (200, vault_view())
            }
            ("PUT", "/vault/org_1/credentials/openai-key") => (
                400,
                serde_json::json!({"error": "bad_request", "message": "That key was rejected by OpenAI."}),
            ),
            ("PATCH", "/vault/org_1/credentials/openai-key") => {
                (403, serde_json::json!({"error": "forbidden"}))
            }
            ("POST", "/vault/org_1/devices/cloud-1/revoke") => (200, vault_view()),
            ("POST", "/vault/org_1/github/device") => (
                200,
                serde_json::json!({"flowId": "f1", "userCode": "ABCD-1234",
                    "verificationUri": "https://github.com/login/device",
                    "intervalSecs": 5, "expiresAt": 99}),
            ),
            ("POST", "/vault/org_1/github/device/f1") => (
                200,
                serde_json::json!({"state": "connected", "account": "octocat"}),
            ),
            // An edge without the vault binding / cloud routes.
            ("GET", "/vault/org_2") => (503, serde_json::json!({})),
            ("GET", "/cloud/org_2") => (404, serde_json::json!({})),
            _ => (
                404,
                serde_json::json!({"error": "not_found", "message": "no route"}),
            ),
        }
    }

    #[tokio::test]
    async fn cloud_lifecycle_against_the_edge() {
        let edge = MockEdge::start(edge).await;
        let client = edge.client("org_1");

        let status = client.status().await.unwrap();
        assert_eq!(status.state, CloudState::Ready);
        assert_eq!(status.device_id.as_deref(), Some("cloud-1"));
        assert_eq!(status.last_active_at, Some(5));
        assert_eq!((status.awake_sessions, status.max_awake_sessions), (1, 5));
        assert!(status.available, "edge replies are available");

        let enabled = client.enable().await.unwrap();
        assert_eq!(enabled.state, CloudState::Ready);
        assert!(enabled.available);

        let sessions = client.sessions().await.unwrap();
        assert_eq!(sessions.sessions[0].device_id, "cloud-s1");
        assert_eq!(sessions.sessions[0].state, CloudState::Sleeping);
        let created = client
            .create_session(
                "chat-2",
                "sp-1",
                &GithubRepo {
                    full_name: "acme/app".into(),
                    clone_url: "https://github.com/acme/app.git".into(),
                    default_branch: "main".into(),
                    private: true,
                    description: None,
                    pushed_at: 0,
                },
                Some("feature/x"),
            )
            .await
            .unwrap();
        assert_eq!(created.device_id, "cloud-s2");
        assert_eq!(created.state, CloudState::Provisioning);

        // Edge `{error, message}` → the edge's own user-facing message.
        let busy = client
            .session_action("chat-1", SessionAction::Wake)
            .await
            .unwrap_err();
        assert_eq!(
            busy.to_string(),
            "All 5 of your Cloud sessions that may run at once are busy."
        );
        // A malformed chat id never reaches the edge.
        assert!(
            client
                .session_action("chat/../x", SessionAction::Wake)
                .await
                .is_err()
        );
        // No message → status-derived text, never a bare code.
        let failed = client
            .session_action("chat-1", SessionAction::Sleep)
            .await
            .unwrap_err();
        assert!(
            failed.to_string().contains("(500)"),
            "{}",
            failed.to_string()
        );

        let deleting = client.delete_session("chat-1").await.unwrap();
        assert_eq!(deleting.state, CloudState::Deleting);
        let deleted = client.delete().await.unwrap();
        assert_eq!(deleted.state, CloudState::Off);
        assert!(deleted.available);

        // Only our calls: a local dev-server scan (a running app's preview
        // discovery) may probe this port too.
        let requests: Vec<_> = edge
            .requests()
            .into_iter()
            .filter(|r| r.target.starts_with("/cloud/"))
            .collect();
        assert!(
            requests
                .iter()
                .all(|r| r.authorization.as_deref() == Some("Bearer user-bearer")),
            "every call carries the user's bearer: {requests:?}"
        );
        let enable = requests
            .iter()
            .find(|r| r.target == "/cloud/org_1/enable")
            .unwrap();
        assert_eq!(enable.method, "POST");
        assert_eq!(enable.body, serde_json::json!({}));
        assert!(
            requests
                .iter()
                .any(|r| r.method == "DELETE" && r.target == "/cloud/org_1")
        );
    }

    #[tokio::test]
    async fn cloud_status_is_the_edges_word_and_a_503_is_an_error_to_retry() {
        let edge = MockEdge::start(edge).await;
        // Nothing connected: not available, whatever the 200 says otherwise.
        let off = edge.client("org_off").status().await.unwrap();
        assert!(!off.available);
        assert_eq!(off.provider, Some(halterio_proto::CloudProviderState::None));
        // Down for a moment: an error (retried), never "not offered", nor
        // no computers.
        let down = edge.client("org_down");
        assert!(down.status().await.is_err());
        assert!(down.sessions().await.is_err());
        let trouble = down.computers().await.unwrap_err().to_string();
        assert!(trouble.contains("temporarily unavailable"), "{trouble}");
        assert!(down.wake_computer_of_device("dev-any").await.is_err());
        assert!(!not_a_computer_recently("dev-any"));
        // The same status with the reason is an answer.
        assert!(!edge.client("org_off").computers().await.unwrap().available);
    }

    /// The edge's words (`machinesLeft`, `stillMaking` in
    /// edge/src/cloud/connections.ts).
    const MACHINES_LEFT: &str = "Halterio still has machines in your Boat account (ada@example.com). Delete them first, or disconnect and keep them there: running ones keep running, and Boat bills you for them.";
    const BUSY: &str = "A machine is being made in your Boat account. Try again in a minute.";

    fn providers_edge(method: &str, target: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        let connected = |default: &str| {
            serde_json::json!({
                "providers": [{"id": "boat", "name": "Boat", "uses": ["computers", "sandboxes"],
                    "connect": ["browser", "key"], "about": "Linux machines."}],
                "connections": [{"id": default, "provider": "boat", "account": "ada@example.com",
                    "kind": "key", "status": "connected", "connectedAt": 5, "computers": 1, "sandboxes": 0,
                    "machines": []}],
                "defaults": {"computers": default}
            })
        };
        match (method, target) {
            ("GET", "/cloud/org_1/providers") => (200, connected("cx-1")),
            ("GET", "/cloud/org_down/providers" | "/cloud/org_down/providers/flows/f-1") => {
                (503, serde_json::json!({"error": "unavailable", "message": "Try again."}))
            }
            // Production until a provider passed its live check: none
            // offered, none connected.
            ("GET", "/cloud/org_none/providers") => (200, serde_json::json!({"providers": [], "connections": [], "defaults": {}})),
            ("POST", "/cloud/org_none/computers" | "/cloud/org_some/computers") => (
                402,
                serde_json::json!({"error": "provider_not_connected", "message": "Cloud runs in your own account. Connect a cloud provider."}),
            ),
            ("GET", "/cloud/org_some/providers") => (200, serde_json::json!({
                "providers": [{"id": "boat", "name": "Boat"}], "connections": [], "defaults": {}
            })),
            // Another account while machines are left in the first, and while
            // one is being made.
            ("PUT", "/cloud/org_1/providers/boat") if body["key"] == "boat_other" => (
                409,
                serde_json::json!({"error": "machines_left", "message": MACHINES_LEFT, "computers": 1, "sandboxes": 0}),
            ),
            ("PUT", "/cloud/org_1/providers/boat") if body["key"] == "boat_early" => (
                409,
                serde_json::json!({"error": "busy", "message": BUSY}),
            ),
            ("DELETE", "/cloud/org_some/providers/boat?forget=1") => (
                409,
                serde_json::json!({"error": "busy", "message": BUSY}),
            ),
            ("PUT", "/cloud/org_1/providers/boat") if body["key"] == "boat_bad" => (
                400,
                serde_json::json!({"error": "key_rejected", "message": "Boat doesn’t accept that key: it can’t create machines."}),
            ),
            ("PUT", "/cloud/org_1/providers/boat") => {
                assert_eq!(*body, serde_json::json!({"key": "boat_secret"}));
                (200, connected("cx-2"))
            }
            ("POST", "/cloud/org_1/providers/boat/connect") => (
                200,
                serde_json::json!({"flowId": "f-1", "url": "https://boat.test/authorize", "intervalSecs": 2, "expiresAt": 9}),
            ),
            ("GET", "/cloud/org_1/providers/flows/f-1") => (
                200,
                serde_json::json!({"state": "failed", "error": "You didn’t allow creating machines."}),
            ),
            ("POST", "/cloud/org_1/providers/default") => {
                assert_eq!(*body, serde_json::json!({"use": "sandboxes", "connectionId": "cx-2"}));
                (200, connected("cx-2"))
            }
            // An edge checks for itself too, and names the field.
            ("PUT", "/cloud/org_1/use") if body["sandboxIdleMinutes"] == 7 => (
                400,
                serde_json::json!({"error": "bad_request", "message": "sandboxIdleMinutes is a number from 5 to 1440, or null."}),
            ),
            ("PUT", "/cloud/org_1/use") => {
                assert_eq!(*body, serde_json::json!({"maxRunning": 4, "warnAt": null}));
                (
                    200,
                    serde_json::json!({"maxRunning": 4, "warnAt": null, "computerIdleMinutes": 30,
                        "sandboxIdleMinutes": 15, "deleteStoppedDays": 7}),
                )
            }
            ("DELETE", "/cloud/org_1/providers/boat") => (
                409,
                serde_json::json!({"error": "machines_left", "message": MACHINES_LEFT,
                    "computers": 1, "sandboxes": 0}),
            ),
            ("DELETE", "/cloud/org_1/providers/boat?forget=1") => (200, serde_json::json!({"providers": [], "connections": []})),
            ("POST", "/cloud/org_1/computers") => (
                402,
                serde_json::json!({"error": "provider_refused", "message": "Boat: payment required (401 unauthorized).",
                    "billingUrl": "https://boat.test/billing"}),
            ),
            _ => (404, serde_json::json!({"error": "not_found"})),
        }
    }

    #[tokio::test]
    async fn cloud_providers_against_the_edge() {
        use halterio_proto::{CloudProviderFlowState, CloudProviderProblem, cloud_provider_problem};
        let edge = MockEdge::start(providers_edge).await;
        let client = edge.client("org_1");

        let list = client.providers().await.unwrap();
        assert!(list.available);
        assert_eq!(list.default_for(CloudProviderUse::Computers).unwrap().computers, 1);
        // The edge failing for a moment never reads as nothing connected.
        assert!(edge.client("org_down").providers().await.is_err());

        // A key: trimmed, checked before it is sent, and the edge's words
        // when the provider refuses it.
        let saved = client.provider_put_key("boat", " boat_secret\n").await.unwrap();
        assert!(saved.available && saved.connection("boat").is_some());
        let before = edge.requests().len();
        for (provider, key) in [("boat", "  "), ("boat", "a b"), ("../vault", "k"), ("", "k")] {
            assert!(client.provider_put_key(provider, key).await.is_err(), "{provider:?} {key:?}");
        }
        assert_eq!(edge.requests().len(), before);
        let rejected = client.provider_put_key("boat", "boat_bad").await.unwrap_err();
        assert_eq!(rejected.to_string(), "Boat doesn’t accept that key: it can’t create machines.");

        for (key, says) in [("boat_other", MACHINES_LEFT), ("boat_early", BUSY)] {
            let refused = client.provider_put_key("boat", key).await.unwrap_err().to_string();
            assert_eq!(refused, says);
            assert_eq!(cloud_provider_problem(&refused), None);
        }

        // Signing in on the provider's page.
        let flow = client.provider_connect_start("boat").await.unwrap();
        assert_eq!((flow.url.as_str(), flow.interval_secs), ("https://boat.test/authorize", 2));
        let progress = client.provider_connect_poll(&flow.flow_id).await.unwrap();
        assert_eq!(progress.state, CloudProviderFlowState::Failed);
        assert_eq!(progress.error.as_deref(), Some("You didn’t allow creating machines."));
        // An edge in trouble says nothing about it; a flow that is over does.
        let pending = edge.client("org_down").provider_connect_poll("f-1").await.unwrap();
        assert_eq!(pending.state, CloudProviderFlowState::Pending);
        assert!(client.provider_connect_poll("f-gone").await.is_err());

        client.provider_default(CloudProviderUse::Sandboxes, "cx-2").await.unwrap();

        // Machines left there: refused, unless they're forgotten.
        let left = client.provider_disconnect("boat", false).await.unwrap_err();
        assert_eq!(left.to_string(), MACHINES_LEFT);
        assert!(halterio_proto::provider_machines_left(&left.to_string()));
        // While one is being made, not even then.
        let busy = edge.client("org_some").provider_disconnect("boat", true).await.unwrap_err();
        assert_eq!(busy.to_string(), BUSY);
        assert!(!halterio_proto::provider_machines_left(BUSY));
        assert!(client.provider_disconnect("boat", true).await.unwrap().connections.is_empty());

        // The provider saying no to a start is told apart from the rest.
        let refused = client.add_computer(None, None).await.unwrap_err().to_string();
        assert_eq!(cloud_provider_problem(&refused), Some(CloudProviderProblem::Refused), "{refused}");
        assert!(refused.contains("Boat: payment required"), "{refused}");
    }

    /// How agents use Cloud: any fields of the setting, all of it back. What
    /// can't be sent isn't.
    #[tokio::test]
    async fn the_use_setting_against_the_edge() {
        let edge = MockEdge::start(providers_edge).await;
        let client = edge.client("org_1");
        let set = client
            .set_use(&serde_json::json!({"maxRunning": 4, "warnAt": null}))
            .await
            .unwrap();
        assert_eq!((set.max_running, set.warn_at), (Some(4), None));
        assert_eq!(set.delete_stopped_days, Some(7));

        let refused = client
            .set_use(&serde_json::json!({"sandboxIdleMinutes": 7}))
            .await
            .unwrap_err();
        assert!(refused.to_string().starts_with("sandboxIdleMinutes"), "{refused}");

        for bad in [
            serde_json::json!({"warnAt": 0}),
            serde_json::json!({"maxRunning": "4"}),
            serde_json::json!({}),
        ] {
            assert!(client.set_use(&bad).await.is_err(), "{bad}");
        }
        let puts = edge
            .requests()
            .into_iter()
            .filter(|r| r.target == "/cloud/org_1/use")
            .count();
        assert_eq!(puts, 2, "a value out of bounds never reaches the edge");
    }

    /// Where the edge offers no provider and none is connected, nothing the
    /// engine says asks to connect one.
    #[tokio::test]
    async fn an_edge_with_no_provider_to_offer_invites_nobody() {
        let edge = MockEdge::start(providers_edge).await;
        let none = edge.client("org_none");
        assert!(!none.providers().await.unwrap().available);
        assert_eq!(none.nothing_connected_text().await, halterio_proto::CLOUD_NOT_OFFERED);
        let refused = none.add_computer(None, None).await.unwrap_err();
        assert_eq!(refused.to_string(), halterio_proto::CLOUD_NOT_OFFERED);

        let some = edge.client("org_some");
        assert!(some.providers().await.unwrap().available);
        assert_eq!(some.nothing_connected_text().await, halterio_proto::CLOUD_PROVIDER_NEEDED);
        let refused = some.add_computer(None, None).await.unwrap_err();
        assert!(halterio_proto::needs_cloud_provider(&refused.to_string()), "{refused}");
        // An edge that doesn't say offers what it always did.
        assert_eq!(
            edge.client("org_down").nothing_connected_text().await,
            halterio_proto::CLOUD_PROVIDER_NEEDED
        );
    }

    static COMPUTER_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// List reads that still answer `updating` after an update began.
    static UPDATE_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// Screen asks still answered `pending`.
    static SCREEN_PENDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn computers_edge(method: &str, target: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        use std::sync::atomic::Ordering;
        let computer = |state: &str| {
            serde_json::json!({"id": "cc-1", "name": "Cloud computer", "state": state, "machine": "default",
                "createdAt": 1, "address": "wss://m-28655.on.boat.test", "deviceId": "dev-cc"})
        };
        match (method, target) {
            ("GET", "/cloud/org_1/computers") => {
                let updating = UPDATE_READS
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok();
                let state = if updating {
                    "updating"
                } else if COMPUTER_STARTED.load(Ordering::SeqCst) {
                    "ready"
                } else {
                    "stopped"
                };
                let mut row = computer(state);
                row["version"] = serde_json::json!(if updating { "0.4.0" } else { "0.5.0" });
                if state == "stopped" {
                    row["stoppedAt"] = serde_json::json!(1_790_000_000_000_i64);
                }
                (200, serde_json::json!({"computers": [row], "limit": 4, "latestVersion": "0.5.0"}))
            }
            ("POST", "/cloud/org_1/computers/cc-1/update") => {
                UPDATE_READS.store(2, Ordering::SeqCst);
                (200, computer("updating"))
            }
            ("POST", "/cloud/org_1/computers") => {
                // The size and the provider go along only when picked.
                let picked = serde_json::json!({"machine": "large", "provider": "boat"});
                assert!(*body == picked || *body == serde_json::json!({}), "{body}");
                (200, computer("provisioning"))
            }
            ("POST", "/cloud/org_1/computers/cc-1/start") => {
                COMPUTER_STARTED.store(true, Ordering::SeqCst);
                (200, computer("starting"))
            }
            ("POST", "/cloud/org_1/computers/cc-1/stop") => (
                409,
                serde_json::json!({"error": "busy", "message": "This Cloud computer is starting. Try again when that's done."}),
            ),
            ("DELETE", "/cloud/org_1/computers/cc-1") => (200, computer("deleting")),
            ("POST", "/cloud/org_1/computers/cc-1/screen") => {
                let view = body["view"].as_str().unwrap().to_owned();
                let theme = body["theme"].as_str().unwrap().to_owned();
                // The edge is believed about everything but the scheme.
                // A stream still being prepared: asked for again.
                if SCREEN_PENDING
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
                {
                    return (200, serde_json::json!({"view": view, "pending": true}));
                }
                let scheme = if view == "browser" { "http" } else { "https" };
                (200, serde_json::json!({
                    "view": view,
                    "url": format!("{scheme}://m-{view}.on.boat.test/stream.html?theme={theme}&overlay=0#token=s3cret"),
                    "expiresAt": 1_800_000_000_000_i64,
                }))
            }
            ("POST", "/cloud/org_1/computers/cc-1/open") => {
                if body["url"] == "http://localhost:5173/a?b=1#c" {
                    (200, serde_json::json!({"ok": true}))
                } else {
                    (409, serde_json::json!({"error": "browser_not_ready", "message": "The Cloud browser isn't running yet. Open it, then try again."}))
                }
            }
            ("POST", "/cloud/org_1/computers/cc-1/pair") => {
                assert_eq!(body["name"], "Daniels MacBook Pro");
                assert_eq!(body["deviceId"], "mac-1");
                (200, serde_json::json!({"link": "halterio://pair?v=1&d=dev-cc", "address": "wss://m-28655.on.boat.test", "name": "Cloud computer"}))
            }
            _ => (404, serde_json::json!({"error": "not_found"})),
        }
    }

    #[tokio::test]
    async fn cloud_computers_against_the_edge() {
        let edge = MockEdge::start(computers_edge).await;
        let client = edge.client("org_1");
        let list = client.computers().await.unwrap();
        assert!(list.available);
        assert_eq!(list.limit, 4);
        assert_eq!(list.computers[0].device_id.as_deref(), Some("dev-cc"));
        // Since when a stopped one is stopped (HC5), passed on to the apps.
        assert_eq!(
            list.computers[0].stopped_at,
            (list.computers[0].state == "stopped").then_some(1_790_000_000_000)
        );
        for (machine, provider) in [(Some("large"), Some("boat")), (None, None)] {
            assert_eq!(client.add_computer(machine, provider).await.unwrap().state, "provisioning");
        }
        let busy = client.computer_action("cc-1", ComputerAction::Stop).await.unwrap_err();
        assert!(busy.to_string().contains("is starting"), "{busy}");
        assert_eq!(
            client.computer_action("cc-1", ComputerAction::Delete).await.unwrap().state,
            "deleting"
        );
        assert!(client.computer_action("../x", ComputerAction::Start).await.is_err());
        let pairing = client.pair_computer("cc-1", "Daniel's MacBook Pro", "mac-1").await.unwrap();
        assert_eq!(pairing.address, "wss://m-28655.on.boat.test");

        // Its screen: the page for the side pane, in the app's theme.
        let screen = client.computer_screen("cc-1", ScreenView::Desktop, false).await.unwrap();
        assert_eq!(
            screen.url,
            "https://m-desktop.on.boat.test/stream.html?theme=light&overlay=0#token=s3cret"
        );
        assert_eq!((screen.view, screen.expires_at), (ScreenView::Desktop, 1_800_000_000_000));
        assert!(!format!("{screen:?}").contains("s3cret"), "the URL is a secret");
        // An edge without the route says so, instead of "Not found.".
        let behind = client.computer_screen("cc-9", ScreenView::Desktop, true).await.unwrap_err();
        assert_eq!(
            behind.to_string(),
            "Halterio's servers can't show a Cloud computer's screen yet. They need an update."
        );
        assert_eq!(
            screen_route_missing(EngineError::Other("Not found.".into())).to_string(),
            behind.to_string()
        );
        // A computer the edge doesn't know keeps the edge's own words.
        assert_eq!(
            screen_route_missing(EngineError::Other("No such Cloud computer.".into())).to_string(),
            "No such Cloud computer."
        );

        // A stream the host is still preparing is waited for, not failed.
        SCREEN_PENDING.store(2, std::sync::atomic::Ordering::SeqCst);
        let waited = client
            .computer_screen_within("cc-1", ScreenView::Desktop, true, Duration::from_millis(5), Duration::from_secs(5))
            .await
            .unwrap();
        assert!(waited.url.contains("theme=dark"));
        assert_eq!(SCREEN_PENDING.load(std::sync::atomic::Ordering::SeqCst), 0);
        // But not for ever.
        SCREEN_PENDING.store(1_000, std::sync::atomic::Ordering::SeqCst);
        let never = client
            .computer_screen_within("cc-1", ScreenView::Browser, true, Duration::from_millis(5), Duration::from_millis(30))
            .await
            .unwrap_err();
        assert!(never.to_string().contains("didn't start in time"), "{never}");
        SCREEN_PENDING.store(0, std::sync::atomic::Ordering::SeqCst);
        // Only an https page ever reaches a web view.
        let insecure = client.computer_screen("cc-1", ScreenView::Browser, true).await.unwrap_err();
        assert!(insecure.to_string().contains("secure address"), "{insecure}");
        assert!(client.computer_screen("../x", ScreenView::Desktop, true).await.is_err());

        // A link for the streamed browser goes over whole; a refusal keeps
        // the edge's words, and an older edge is named as such.
        client.computer_open_link("cc-1", "http://localhost:5173/a?b=1#c").await.unwrap();
        let closed = client.computer_open_link("cc-1", "http://localhost:1/").await.unwrap_err();
        assert!(closed.to_string().contains("isn't running yet"), "{closed}");
        let behind = client.computer_open_link("cc-9", "http://localhost:1/").await.unwrap_err();
        assert_eq!(
            behind.to_string(),
            "Halterio's servers can't open links in the Cloud browser yet. They need an update."
        );
        assert!(client.computer_open_link("../x", "http://localhost:1/").await.is_err());

        // A stopped Cloud computer behind a paired host: started, then ready.
        assert!(client.wake_computer_of_device("dev-cc").await.unwrap());
        assert!(COMPUTER_STARTED.load(std::sync::atomic::Ordering::SeqCst));
        // Any other host isn't one, and that's remembered.
        assert!(!client.wake_computer_of_device("dev-laptop").await.unwrap());
        assert!(not_a_computer_recently("dev-laptop"));
        assert!(!CloudClient::unavailable().wake_computer_of_device("dev-cc").await.unwrap());

        // An update: followed until it reads ready on the new release.
        assert_eq!(list.latest_version.as_deref(), Some("0.5.0"));
        let updating = client.computer_action("cc-1", ComputerAction::Update).await.unwrap();
        assert_eq!(updating.state, "updating");
        let done = client
            .await_update("cc-1", Duration::from_millis(5))
            .await
            .expect("the update ends");
        assert_eq!((done.state.as_str(), done.version.as_deref()), ("ready", Some("0.5.0")));
        assert_eq!(UPDATE_READS.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(client.await_update("cc-gone", Duration::from_millis(1)).await.is_none());
    }

    #[test]
    fn pairing_names_fit_the_edge() {
        assert_eq!(pairing_name("Daniel's MacBook Pro"), "Daniels MacBook Pro");
        assert_eq!(pairing_name("  -💻- "), "Halterio");
        assert_eq!(pairing_name(&"x".repeat(80)).len(), 63);
    }

    #[tokio::test]
    async fn vault_status_keys_and_github_against_the_edge() {
        let edge = MockEdge::start(edge).await;
        let client = edge.client("org_1");

        let status = client.vault_status().await.unwrap();
        assert!(status.available);
        assert_eq!(status.connections.len(), 2);
        assert_eq!(status.connections[0].provider, VaultProvider::AnthropicKey);
        assert_eq!(status.connections[1].provider, VaultProvider::OpenaiKey);
        assert_eq!(
            status.connections[1].status,
            VaultConnectionStatus::NeedsReconnect
        );
        assert_eq!(status.devices[0].device_id, "cloud-1");

        let saved = client
            .put_api_key(
                VaultProvider::AnthropicKey,
                "  sk-ant-secret\n",
                vec!["cloud-1".into()],
            )
            .await
            .unwrap();
        assert!(saved.available);
        let put = edge
            .requests()
            .into_iter()
            .find(|r| r.method == "PUT")
            .unwrap();
        assert_eq!(
            put.body,
            serde_json::json!({
                "material": {"key": "sk-ant-secret"},
                "authorizedDevices": ["cloud-1"]
            })
        );

        // Validation happens before any network call.
        let before = edge.requests().len();
        for (provider, key) in [
            (VaultProvider::Github, "ghp_1"),
            (VaultProvider::AnthropicKey, "   "),
            (VaultProvider::OpenaiKey, "sk 1"),
        ] {
            assert!(
                client.put_api_key(provider, key, vec![]).await.is_err(),
                "{provider:?} {key:?} must be refused"
            );
        }
        assert_eq!(edge.requests().len(), before);

        // Error mapping: edge message, then code/status fallbacks.
        let rejected = client
            .put_api_key(VaultProvider::OpenaiKey, "sk-bad", vec![])
            .await
            .unwrap_err();
        assert_eq!(rejected.to_string(), "That key was rejected by OpenAI.");
        let forbidden = client
            .authorize(VaultProvider::OpenaiKey, vec!["cloud-1".into()])
            .await
            .unwrap_err();
        assert_eq!(
            forbidden.to_string(),
            "This account can't manage Cloud for this workspace."
        );

        assert!(client.revoke_device("cloud-1").await.unwrap().available);

        let flow = client.github_start(vec!["cloud-1".into()]).await.unwrap();
        assert_eq!(flow.flow_id, "f1");
        assert_eq!(flow.user_code, "ABCD-1234");
        assert_eq!(flow.interval_secs, 5);
        let progress = client.github_poll("f1").await.unwrap();
        assert_eq!(progress.state, GithubConnectState::Connected);
        assert_eq!(progress.account.as_deref(), Some("octocat"));
        let start = edge
            .requests()
            .into_iter()
            .find(|r| r.target == "/vault/org_1/github/device")
            .unwrap();
        assert_eq!(
            start.body,
            serde_json::json!({"authorizedDevices": ["cloud-1"]})
        );
    }

    #[tokio::test]
    async fn missing_routes_and_unavailable_runtimes_read_as_unavailable() {
        let edge = MockEdge::start(edge).await;
        // Vault binding / cloud routes not deployed on this edge.
        let missing = edge.client("org_2");
        assert!(!missing.vault_status().await.unwrap().available);
        assert!(!missing.status().await.unwrap().available);
        assert!(!missing.providers().await.unwrap().available);

        // No edge, signed out, no org: no network call at all.
        let calls = edge.requests().len();
        for client in [
            CloudClient::unavailable(),
            CloudClient::new(
                edge.url.clone(),
                "  ",
                Arc::new(halterio_rpc::StaticToken("t".into())),
            ),
        ] {
            assert!(!client.is_available());
            let status = client.status().await.unwrap();
            assert_eq!(status.state, CloudState::Off);
            assert!(!status.available);
            assert!(!client.enable().await.unwrap().available);
            assert!(!client.sessions().await.unwrap().available);
            assert!(!client.delete().await.unwrap().available);
            assert!(!client.providers().await.unwrap().available);
            assert!(client.provider_put_key("boat", "k").await.is_err());
            assert!(!client.vault_status().await.unwrap().available);
            let error = client
                .put_api_key(VaultProvider::AnthropicKey, "sk-1", vec![])
                .await
                .unwrap_err();
            assert!(error.to_string().contains("sign"), "{error}");
            assert!(client.github_start(vec![]).await.is_err());
        }
        assert_eq!(edge.requests().len(), calls);
    }
}
