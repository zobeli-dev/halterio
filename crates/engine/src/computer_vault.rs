//! A Cloud computer's API keys (docs/design/cloud-device.md, "Cloud computer
//! API keys").
//!
//! A Cloud computer is the person's own machine: a plain Direct Link host
//! with its own device id and its own sign-ins. Its one edge identity is a
//! vault device for API key grants only, enrolled under the account's
//! logical Cloud device, so the Anthropic and OpenAI keys saved for Cloud
//! reach it as they reach helper machines:
//!
//! - **Enrollment.** The edge runs `halterio vault-enroll` on the machine
//!   with a one-time `{orgId}.{userId}.{vaultDeviceId}.{code}`
//!   (`HALTERIO_VAULT_ENROLL`) and the edge to enroll with
//!   (`HALTERIO_VAULT_EDGE`). The command asks the running engine over its
//!   local IPC ([`methods::CLOUD_VAULT_ENROLL`], never relayed), which
//!   enrolls a fresh Ed25519 key and keeps it as `cloud-vault.json` +
//!   `cloud-vault-key` (0600) in its data dir. The engine's own device id
//!   (`device-id`) is untouched, so pairing and Direct Link don't change.
//! - **Use.** With an identity, the engine attaches a [`CredentialBroker`]
//!   in [`BrokerMode::Computer`](crate::credentials::BrokerMode::Computer): a run uses the machine's own login when it
//!   has one, else the vault key, else fails saying where to add one. The
//!   token it asks the vault with (`/runner/token`, scope `vault`) can do
//!   nothing else.
//! - Only that edge-issued enrollment writes the files, so a laptop never
//!   has them and never constructs a broker.
//!
//! [`methods::CLOUD_VAULT_ENROLL`]: halterio_rpc::methods::CLOUD_VAULT_ENROLL

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;

use crate::EngineError;
use crate::credentials::{BrokerConfig, CredentialBroker};
use crate::http_error::describe_http_error;
use crate::registry::HarnessRegistry;
use crate::runner::{EdgeErrorBody, EnrollCode, IdentityFiles, RunnerIdentity};

/// `{data_dir}/cloud-vault.json` — `{orgId, userId, deviceId, edgeUrl}`.
pub const VAULT_FILE: &str = "cloud-vault.json";
/// `{data_dir}/cloud-vault-key` — its Ed25519 key, PKCS#8 DER, 0600.
pub const VAULT_KEY_FILE: &str = "cloud-vault-key";
/// What `halterio vault-enroll` reads.
pub const ENROLL_ENV: &str = "HALTERIO_VAULT_ENROLL";
pub const EDGE_ENV: &str = "HALTERIO_VAULT_EDGE";

const FILES: IdentityFiles = IdentityFiles {
    config: VAULT_FILE,
    key: VAULT_KEY_FILE,
    device_id: false,
};

/// Network failures retried before the command gives up (the edge's
/// workflow retries the command too).
const ENROLL_ATTEMPTS: u32 = 4;
/// A cached token is reused while it has this long left.
const TOKEN_SLACK_MS: i64 = 5 * 60_000;

/// The persisted vault identity, if this engine has one. A broken one is
/// logged and ignored: the machine's own sign-ins still work.
///
/// Every caller in the process gets the same [`RunnerIdentity`] for the same
/// files, so the `vault`, `link` and `sandbox` tokens share one replay fence
/// ([`RunnerIdentity::next_ts`]): the edge refuses a `ts` that isn't greater
/// than the last one this vault device used for any of them.
pub fn load(data_dir: &Path) -> Option<Arc<RunnerIdentity>> {
    match RunnerIdentity::load_files(data_dir, FILES) {
        Ok(Some(identity)) => Some(shared(data_dir, identity)),
        Ok(None) => {
            identities().remove(data_dir);
            None
        }
        Err(error) => {
            tracing::warn!(%error, "cloud computer: unusable vault identity; API keys are off");
            None
        }
    }
}

fn identities() -> std::sync::MutexGuard<
    'static,
    std::collections::HashMap<std::path::PathBuf, Arc<RunnerIdentity>>,
> {
    static IDENTITIES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Arc<RunnerIdentity>>>,
    > = std::sync::OnceLock::new();
    IDENTITIES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The process's one identity for `data_dir`: the one already handed out
/// when the files still say the same thing, else `fresh`.
fn shared(data_dir: &Path, fresh: RunnerIdentity) -> Arc<RunnerIdentity> {
    let mut identities = identities();
    if let Some(known) = identities.get(data_dir)
        && known.config() == fresh.config()
        && known.public_key() == fresh.public_key()
    {
        return known.clone();
    }
    let fresh = Arc::new(fresh);
    identities.insert(data_dir.to_path_buf(), fresh.clone());
    fresh
}

/// Attach the API key broker for `identity` to this engine's runs.
pub fn attach(registry: &HarnessRegistry, data_dir: &Path, identity: Arc<RunnerIdentity>) {
    tracing::info!(device = %identity.device_id(), "cloud computer: API keys from the vault");
    let tokens = Arc::new(VaultTokens::new(identity.clone()));
    let broker = CredentialBroker::new(BrokerConfig::computer(data_dir), identity, tokens);
    registry.set_run_environment(Arc::new(broker));
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollParams {
    pub enroll: String,
    pub edge_url: String,
}

/// `CloudVaultEnroll {enroll, edgeUrl}` (local IPC): enroll this machine's
/// vault identity and attach the broker. Idempotent for the enrollment it
/// already holds; a new one (a new vault device) replaces it. Refused on a
/// runner, whose identity is its whole auth.
pub async fn enroll(
    registry: &HarnessRegistry,
    data_dir: &Path,
    params: EnrollParams,
) -> Result<String, EngineError> {
    if matches!(RunnerIdentity::load(data_dir), Ok(Some(_))) {
        return Err(EngineError::Other(
            "this engine is a Cloud runner; its credentials come with its enrollment".into(),
        ));
    }
    let edge = params.edge_url.trim().trim_end_matches('/');
    if !(edge.starts_with("https://") || edge.starts_with("http://")) {
        return Err(EngineError::Other(format!(
            "{EDGE_ENV} must be the edge's URL"
        )));
    }
    let code = EnrollCode::parse(&params.enroll)?;
    if let Some(identity) = load(data_dir)
        && identity.device_id() == code.device_id
        && identity.edge_url() == edge
    {
        attach(registry, data_dir, identity.clone());
        return Ok(identity.device_id().to_string());
    }
    let identity = crate::runner::enroll_with_retry(
        data_dir,
        edge,
        &code,
        &crate::runner::http_client(),
        FILES,
        Some(ENROLL_ATTEMPTS),
    )
    .await?;
    let identity = shared(data_dir, identity);
    attach(registry, data_dir, identity.clone());
    Ok(identity.device_id().to_string())
}

/// The vault bearer: a `/runner/token` signed with the vault key, cached
/// until shortly before it expires.
struct VaultTokens {
    identity: Arc<RunnerIdentity>,
    /// The token's scope: `vault` (grants) when `None`, else this one.
    scope: Option<&'static str>,
    http: reqwest::Client,
    cached: tokio::sync::Mutex<Option<(String, i64)>>,
    /// A scoped token the edge refused (a computer not paired yet, whose
    /// Direct Link id the edge doesn't know): not asked again before this
    /// (unix ms), so the relay's retries don't sign a request every few
    /// seconds.
    refused_until: std::sync::atomic::AtomicI64,
    /// Bumped when a scoped token comes through after a refusal, so the
    /// directory mirror reads at once ([`halterio_rpc::TokenSource::subscribe`]).
    changes: tokio::sync::watch::Sender<u64>,
    /// The edge's last refusal (`{error, message}`), for callers that say
    /// why (a computer not paired yet); cleared by the next token.
    last_refusal: std::sync::Mutex<Option<EdgeErrorBody>>,
}

/// How long a refused link token isn't asked for again.
const REFUSED_FOR_MS: i64 = 60_000;

/// Scope of the token a Cloud computer reads the account device directory
/// and hosts its relay room with (`cloud_computer_link.rs`). The edge gives
/// it nothing else (edge/src/runner-policy.ts).
pub const LINK_SCOPE: &str = "link";

/// The same identity's `link` token: the account directory (read only) and
/// this computer's own device room, as its host. Nothing else at the edge.
pub fn link_tokens(identity: Arc<RunnerIdentity>) -> Arc<dyn halterio_rpc::TokenSource> {
    Arc::new(VaultTokens {
        scope: Some(LINK_SCOPE),
        ..VaultTokens::new(identity)
    })
}

/// Scope of the token a Cloud computer manages the Cloud sandboxes it hosts
/// with (`/cloud/{org}/sandboxes…` for sandboxes whose host is its own Direct
/// Link id; docs/design/cloud-sandboxes-edge.md). Nothing else at the edge.
pub const SANDBOX_SCOPE: &str = "sandbox";

/// The same identity's `sandbox` token source, one per identity in the
/// process so its token is cached between calls.
pub fn sandbox_tokens(identity: &Arc<RunnerIdentity>) -> Arc<SandboxTokens> {
    static SOURCES: std::sync::OnceLock<
        std::sync::Mutex<Vec<(std::sync::Weak<RunnerIdentity>, Arc<SandboxTokens>)>>,
    > = std::sync::OnceLock::new();
    let mut sources = SOURCES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    sources.retain(|(known, _)| known.strong_count() > 0);
    if let Some((_, source)) = sources
        .iter()
        .find(|(known, _)| std::ptr::eq(known.as_ptr(), Arc::as_ptr(identity)))
    {
        return source.clone();
    }
    let source = Arc::new(SandboxTokens(VaultTokens {
        scope: Some(SANDBOX_SCOPE),
        ..VaultTokens::new(identity.clone())
    }));
    sources.push((Arc::downgrade(identity), source.clone()));
    source
}

/// A Cloud computer's `sandbox` token ([`sandbox_tokens`]).
pub struct SandboxTokens(VaultTokens);

impl SandboxTokens {
    /// A bearer for the sandbox routes, or why there is none, in words for
    /// the agent.
    pub async fn bearer(&self) -> Result<String, String> {
        use halterio_rpc::TokenSource;
        match self.0.token().await {
            Ok(token) => Ok(token),
            Err(error) => {
                let refusal = self.0.last_refusal();
                Err(match refusal.as_ref().map(|r| r.error.as_str()) {
                    Some("not_paired") => {
                        "This Cloud computer hasn’t been paired with an app yet, \
                         so Halterio’s servers can’t give it sandboxes. Open it once from the \
                         Halterio app, then try again."
                            .to_string()
                    }
                    Some("revoked") => "This Cloud computer’s Halterio identity was revoked; \
                         sandboxes are off here."
                        .to_string(),
                    _ => match error {
                        halterio_rpc::TokenError::SignedOut => {
                            "Halterio’s servers refused this Cloud computer’s identity; try \
                             again in a minute."
                                .to_string()
                        }
                        other => format!("Couldn’t reach Halterio’s servers: {other}"),
                    },
                })
            }
        }
    }
}

impl VaultTokens {
    fn new(identity: Arc<RunnerIdentity>) -> Self {
        Self {
            identity,
            scope: None,
            http: crate::runner::http_client(),
            cached: tokio::sync::Mutex::new(None),
            refused_until: std::sync::atomic::AtomicI64::new(0),
            changes: tokio::sync::watch::channel(0).0,
            last_refusal: std::sync::Mutex::new(None),
        }
    }

    fn last_refusal(&self) -> Option<EdgeErrorBody> {
        self.last_refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set_refusal(&self, refusal: Option<EdgeErrorBody>) {
        *self
            .last_refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = refusal;
    }

    fn body(&self) -> serde_json::Value {
        let mut body =
            serde_json::to_value(self.identity.token_request()).expect("token request serializes");
        if let Some(scope) = self.scope {
            body["scope"] = scope.into();
        }
        body
    }
}

#[async_trait::async_trait]
impl halterio_rpc::TokenSource for VaultTokens {
    fn subscribe(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.scope.map(|_| self.changes.subscribe())
    }

    async fn token(&self) -> Result<String, halterio_rpc::TokenError> {
        use halterio_rpc::TokenError;
        use std::sync::atomic::Ordering;
        if self.scope.is_some() && crate::now_ms() < self.refused_until.load(Ordering::Relaxed) {
            return Err(TokenError::SignedOut);
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Reply {
            access_token: String,
            #[serde(default)]
            expires_at: Option<i64>,
        }
        let mut cached = self.cached.lock().await;
        if let Some((token, expires_at)) = cached.as_ref()
            && expires_at - crate::now_ms() > TOKEN_SLACK_MS
        {
            return Ok(token.clone());
        }
        let url = format!("{}/runner/token", self.identity.edge_url());
        for attempt in 0..2 {
            let res = self
                .http
                .post(&url)
                .json(&self.body())
                .send()
                .await
                .map_err(|err| TokenError::TemporarilyUnavailable(describe_http_error(err)))?;
            let status = res.status().as_u16();
            if res.status().is_success() {
                let reply: Reply = res.json().await.map_err(|err| {
                    TokenError::TemporarilyUnavailable(format!(
                        "malformed vault token: {}",
                        describe_http_error(err)
                    ))
                })?;
                let expires_at = reply
                    .expires_at
                    .unwrap_or_else(|| crate::now_ms() + 50 * 60_000);
                *cached = Some((reply.access_token.clone(), expires_at));
                self.set_refusal(None);
                if self.scope.is_some() && self.refused_until.swap(0, Ordering::Relaxed) != 0 {
                    self.changes.send_modify(|v| *v = v.wrapping_add(1));
                }
                return Ok(reply.access_token);
            }
            let body = EdgeErrorBody::read(res).await;
            // Replay fence (shared by the vault, link and sandbox tokens): a
            // `ts` another request of this identity just used, or a clock
            // that stepped back. Once, with a fresh ts.
            if matches!(body.error.as_str(), "replay" | "stale") && attempt == 0 {
                continue;
            }
            *cached = None;
            self.set_refusal(Some(body.clone()));
            if (400..500).contains(&status) && !matches!(status, 401 | 408 | 429) {
                tracing::warn!(status, scope = ?self.scope, detail = %body.describe(),
                    "cloud computer: the edge refused this machine's vault identity");
                if self.scope.is_some() {
                    self.refused_until
                        .store(crate::now_ms() + REFUSED_FOR_MS, Ordering::Relaxed);
                }
                return Err(TokenError::SignedOut);
            }
            return Err(TokenError::TemporarilyUnavailable(format!(
                "vault token request failed ({status}): {}",
                body.describe()
            )));
        }
        Err(TokenError::TemporarilyUnavailable(
            "vault token timestamp refused".into(),
        ))
    }
}
