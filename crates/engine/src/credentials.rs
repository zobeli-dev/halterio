//! Credential broker — Cloud machines only (docs/design/cloud-device.md,
//! "Engine changes"). Laptops never construct one: their agents use the
//! CLIs' own logins, unchanged.
//!
//! Two modes ([`BrokerMode`]): a Cloud helper or session machine (a runner),
//! and a Cloud computer, whose vault identity is for API keys only
//! ([`crate::computer_vault`]). On a Cloud computer the machine's own login
//! always wins, for both agents, in the account home the run uses; then, for
//! Claude Code, the sign-in its provider put in the login shell
//! ([`crate::shell_logins`]); the vault key fills in only when there is none. Runners keep the order below. Its
//! GitHub access is per repository, for git and `gh` ([`crate::computer_github`]).
//!
//! Right before a harness spawn the host asks the broker to fill
//! [`RunRequest::env`] (serde-skipped, so nothing here can reach the session
//! doc, the journal, or the wire):
//!
//! - **Codex**: an `openai-key` grant (the user's own API key) becomes a
//!   managed `CODEX_HOME` at `{data_dir}/cloud/codex-home` whose `auth.json`
//!   is `{"OPENAI_API_KEY": key}`. Else nothing — codex runs on the machine's
//!   own login (`codex login` on it), or fails with its own error.
//! - **Claude Code**: the machine's own login (`claude auth login` on it, or
//!   an inherited env login) is used as it is; else an `anthropic-key` grant
//!   becomes `ANTHROPIC_API_KEY`, or, when it is a Claude plan token
//!   (`claude setup-token` on the user's computer, [`is_claude_plan_token`]),
//!   `CLAUDE_CODE_OAUTH_TOKEN`; else the run fails, saying where to sign in.
//!
//! Sign-in sessions never come from the vault (docs/design/agent-sign-in.md,
//! rule 2): the one subscription credential it hands out is the plan token
//! above (§3.6), which only Claude Code reads and nothing here refreshes. What
//! an older broker wrote of them — a managed `CODEX_HOME` holding ChatGPT
//! tokens, a vault `claudeAiOauth` (empty refresh token) in Claude Code's
//! `.credentials.json` — is deleted when the broker starts
//! ([`purge_subscription_files`]); a native Claude login it had displaced is
//! put back.
//! - **GitHub**: a `github` grant — a one-hour GitHub App installation token
//!   for the installation on the session repository's owner (the user's own
//!   GitHub token never leaves the vault) — becomes a git credential store at
//!   `{data_dir}/cloud/git-credentials` (0600) wired once via
//!   `git config --global credential.https://github.com.helper`, and
//!   `~/.config/gh/hosts.yml` for `gh` (only when absent or already
//!   Halterio-managed). Refreshed in the background ~10 min before expiry. Never
//!   `GH_TOKEN`/`GITHUB_TOKEN`: a run's environment is fixed at spawn, `gh`
//!   prefers it over hosts.yml, and the token expires within the hour, so a
//!   warm session's `gh` would start failing while `git push` kept working.
//!   Pushes and pull requests therefore act as the App.
//!
//! Grants are cached per provider until 5 min before expiry; a network failure
//! falls back to a cached, still-unexpired grant. A 4xx (`not_authorized`,
//! `not_found`, `needs_reconnect`, revoked, kill switch) means "not connected":
//! the cache entry and any file it backed are dropped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use halterio_proto::{GithubRepo, HarnessId, RunRequest, VaultProvider};

use crate::http_error::describe_http_error;
use crate::runner::{EdgeErrorBody, RunnerIdentity, write_private_atomic};

/// The one error every "no GitHub grant" path reports. The
/// `github_not_connected:` prefix is the machine-readable code (RPC errors
/// carry only a message); the rest is user-facing.
pub const GITHUB_NOT_CONNECTED: &str =
    "github_not_connected: GitHub isn't connected for this device — connect it in Settings → Cloud";

/// A Cloud run of a provider with no login anywhere on the device.
pub const CODEX_NOT_SIGNED_IN: &str = "Codex isn't signed in on this Cloud machine. Run `codex login` \
     in its terminal, or add an OpenAI API key on your Cloud computer's Codex card in Settings → \
     Providers, then send again.";
pub const CLAUDE_NOT_SIGNED_IN: &str = "Claude Code isn't signed in on this Cloud machine. \
     Connect your Claude plan or add an Anthropic API key on Cloud's Claude Code card in \
     Settings → Providers, then send again.";
/// The same on a Cloud computer, where both are on its own card.
pub const COMPUTER_CODEX_NOT_SIGNED_IN: &str = "Codex isn't signed in on this Cloud computer. \
     Add an account or an OpenAI API key on its Codex card in Settings → Providers, then send again.";
pub const COMPUTER_CLAUDE_NOT_SIGNED_IN: &str = "Claude Code isn't signed in on this Cloud \
     computer. Add an account, your Claude plan for every Cloud machine, or an Anthropic API key \
     on its Claude Code card in Settings → Providers, then send again.";

/// A spawn uses a cached grant only while it has at least this much life left.
const GRANT_SLACK: Duration = Duration::from_secs(5 * 60);
/// The background refresher re-grants this far ahead of expiry.
const REFRESH_AHEAD: Duration = Duration::from_secs(10 * 60);
/// A "not connected" answer is reused this long before asking again.
const MISSING_TTL: Duration = Duration::from_secs(30);
/// A run re-asks the vault for a grant older than this, so switching the
/// account in Settings → Providers takes effect on the next turn (grants
/// otherwise live until shortly before they expire — hours).
const RUN_REVALIDATE: Duration = Duration::from_secs(30);
/// Background refresher cadence (wall-clock re-evaluation; sandboxes stop
/// and resume, which tokio's monotonic timers do not see).
const REFRESH_TICK: Duration = Duration::from_secs(60);
/// A Cloud computer re-mints a repository's token while it was used this
/// recently (a clone, a fetch, a run start in it).
const REPO_GRANT_KEEP: Duration = Duration::from_secs(8 * 60 * 60);
/// How often the refresher looks for a GitHub grant that isn't there yet.
const GITHUB_PROBE_EVERY: Duration = Duration::from_secs(5 * 60);
/// Offline fallback only for grants that are still valid this much longer.
const OFFLINE_MIN_VALIDITY: Duration = Duration::from_secs(30);
const GITHUB_MAX_PAGES: usize = 10;
const HOSTS_MARKER: &str =
    "# Managed by Halterio Cloud (GitHub grant) — delete this line to manage gh yourself.";

/// `{data_dir}/cloud/codex-home` — the managed `CODEX_HOME`.
pub fn managed_codex_home(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("codex-home")
}

/// `{data_dir}/cloud/git-credentials` — the git credential store.
pub fn git_credentials_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud").join("git-credentials")
}

/// A vault grant (`POST /vault/{orgId}/grant` reply). `Debug` redacts secrets.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    #[serde(default)]
    pub provider: String,
    pub access_token: String,
    /// Unix ms.
    pub expires_at: i64,
    /// GitHub login / `…abcd` key suffix, for display.
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub generation: i64,
    /// `anthropic-key`: `claude-plan` when the token is a Claude plan token.
    #[serde(default)]
    pub kind: Option<String>,
    /// A plan token's plan (`max`, `pro`, …), when the vault knows it.
    #[serde(default)]
    pub plan: Option<String>,
}

/// A Claude plan token (`claude setup-token`), not a Console API key. Claude
/// Code takes it as `CLAUDE_CODE_OAUTH_TOKEN`; as `ANTHROPIC_API_KEY` the API
/// refuses it.
pub fn is_claude_plan_token(token: &str) -> bool {
    token.starts_with("sk-ant-oat")
}

/// What an `anthropic-key` grant becomes in a Claude Code run's environment:
/// the API key, or a plan token with its plan (without the plan Claude Code
/// hides plan-only models: the token can't read the account's profile).
pub fn claude_grant_env(grant: &Grant) -> Vec<(&'static str, String)> {
    let plan_token =
        grant.kind.as_deref() == Some("claude-plan") || is_claude_plan_token(&grant.access_token);
    if !plan_token {
        return vec![("ANTHROPIC_API_KEY", grant.access_token.clone())];
    }
    let mut env = vec![("CLAUDE_CODE_OAUTH_TOKEN", grant.access_token.clone())];
    if let Some(plan) = grant.plan.as_deref().filter(|plan| {
        !plan.is_empty()
            && plan.len() <= 32
            && plan.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    }) {
        env.push(("CLAUDE_CODE_SUBSCRIPTION_TYPE", plan.to_string()));
    }
    env
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant")
            .field("provider", &self.provider)
            .field("expires_at", &self.expires_at)
            .field("account", &self.account)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Grant {
    fn remaining_ms(&self) -> i64 {
        self.expires_at - crate::now_ms()
    }
}

/// What a grant request resolved to.
#[derive(Debug, Clone)]
pub enum GrantOutcome {
    Granted(Grant),
    /// The vault holds no usable connection of this provider for this device.
    NotConnected(String),
    /// The vault could not be reached and no cached grant is still valid.
    Unavailable(String),
}

enum Cached {
    Granted { grant: Grant, at: Instant },
    Missing { at: Instant, reason: String },
}

/// Which Cloud machine the broker serves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BrokerMode {
    /// A helper or session machine, enrolled as a runner.
    #[default]
    Runner,
    /// A Cloud computer: the person's own machine, with its own sign-ins.
    /// The vault fills in API keys, and GitHub access per repository for
    /// the clones its Cloud chats use ([`crate::computer_github`]).
    Computer,
}

/// Filesystem + endpoint knobs (env-resolved in production, explicit in tests).
#[derive(Debug, Clone)]
pub struct BrokerConfig {
    pub mode: BrokerMode,
    /// Engine data dir (`{data_dir}/cloud/…` holds the managed files).
    pub data_dir: PathBuf,
    /// The sandbox user's home: `git config --global` and `~/.config/gh`.
    pub home: PathBuf,
    /// GitHub REST base (`https://api.github.com`).
    pub github_api: String,
    /// Claude Code's config dir (`$CLAUDE_CONFIG_DIR` or `~/.claude`) —
    /// holds `.credentials.json`.
    pub claude_config_dir: PathBuf,
    /// Claude Code's state file (`~/.claude.json`, or
    /// `$CLAUDE_CONFIG_DIR/.claude.json`).
    pub claude_config_file: PathBuf,
    /// Whether the engine's own environment already carries a Claude login
    /// the CLI inherits (`ANTHROPIC_API_KEY`, `CLAUDE_CODE_OAUTH_TOKEN`, …).
    pub claude_env_login: bool,
    /// Whether the engine's own environment carries an OpenAI / Codex API
    /// key the CLI inherits.
    pub codex_env_login: bool,
    /// `gh`'s own config dir (`$GH_CONFIG_DIR`, `$XDG_CONFIG_HOME/gh`, or
    /// `~/.config/gh`): where a `gh auth login` on the machine lives.
    pub gh_config_dir: PathBuf,
    /// Whether the engine's own environment carries a GitHub token `gh`
    /// inherits (`GH_TOKEN`, `GITHUB_TOKEN`).
    pub gh_env_login: bool,
    /// The session repository as `owner/name`: `github` grants are minted
    /// for its owner's App installation. `None` = no GitHub grant at all.
    pub github_repo: Option<String>,
}

impl BrokerConfig {
    pub fn detect(data_dir: &Path) -> Self {
        let home = crate::repos::home_dir();
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let claude_dir = env("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        Self {
            mode: BrokerMode::Runner,
            data_dir: data_dir.to_path_buf(),
            claude_config_file: claude_dir
                .as_ref()
                .map(|dir| dir.join(".claude.json"))
                .unwrap_or_else(|| home.join(".claude.json")),
            claude_config_dir: claude_dir.unwrap_or_else(|| home.join(".claude")),
            claude_env_login: [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
            ]
            .iter()
            .any(|name| env(name).is_some()),
            codex_env_login: ["OPENAI_API_KEY", "CODEX_API_KEY"]
                .iter()
                .any(|name| env(name).is_some()),
            gh_config_dir: env("GH_CONFIG_DIR")
                .map(PathBuf::from)
                .or_else(|| env("XDG_CONFIG_HOME").map(|dir| PathBuf::from(dir).join("gh")))
                .unwrap_or_else(|| home.join(".config").join("gh")),
            gh_env_login: ["GH_TOKEN", "GITHUB_TOKEN"]
                .iter()
                .any(|name| env(name).is_some()),
            github_api: env("HALTERIO_GITHUB_API_URL")
                .unwrap_or_else(|| "https://api.github.com".into()),
            github_repo: crate::runner::session()
                .and_then(crate::runner::CloudSession::github_repo),
            home,
        }
    }

    /// A Cloud computer's: GitHub per repository only, never the machine-wide
    /// session repository of a runner (its own `gh`/git setup stays its own).
    pub fn computer(data_dir: &Path) -> Self {
        Self {
            mode: BrokerMode::Computer,
            github_repo: None,
            ..Self::detect(data_dir)
        }
    }
}

#[derive(Default)]
struct FileState {
    git_helper_configured: bool,
    last_github_probe: Option<Instant>,
}

struct Inner {
    config: BrokerConfig,
    identity: Arc<RunnerIdentity>,
    tokens: Arc<dyn halterio_rpc::TokenSource>,
    http: reqwest::Client,
    cache: Mutex<HashMap<VaultProvider, Cached>>,
    /// One grant request in flight per device: the vault's replay fence
    /// rejects a `ts` that isn't above the last accepted one, so concurrent
    /// signed requests could race each other into `stale`.
    grant_gate: tokio::sync::Mutex<()>,
    /// Serializes writes of the managed files.
    files: tokio::sync::Mutex<FileState>,
    /// The user's git identity, looked up once per GitHub login.
    git_identity: tokio::sync::Mutex<Option<(String, GitIdentity)>>,
    refresher: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Whether this machine's Codex CLI can start ([`CredentialBroker::ensure_codex_starts`]).
    codex_check: tokio::sync::Mutex<CodexCheck>,
    /// A Cloud computer's per-repository GitHub grants (`owner/name`
    /// lowercased → the grant and when a clone, fetch or run last needed it).
    repo_grants: Mutex<HashMap<String, (Grant, Instant)>>,
    /// A Cloud computer's sign-ins from its provider.
    shell: crate::shell_logins::ShellLogins,
}

/// The Codex install check: done once it passes; a failed repair is retried
/// after [`CODEX_REPAIR_RETRY`] (a network blip mid-install must not leave
/// Codex broken until the machine restarts).
#[derive(Default)]
enum CodexCheck {
    #[default]
    Unchecked,
    Passed,
    FailedAt(Instant),
}

const CODEX_REPAIR_RETRY: Duration = Duration::from_secs(10 * 60);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The runner's credential broker. Cheap to clone.
#[derive(Clone)]
pub struct CredentialBroker {
    inner: Arc<Inner>,
}

impl CredentialBroker {
    /// Also deletes the subscription logins an older broker left on this
    /// machine ([`purge_subscription_files`]) before any run can see them.
    pub fn new(
        config: BrokerConfig,
        identity: Arc<RunnerIdentity>,
        tokens: Arc<dyn halterio_rpc::TokenSource>,
    ) -> Self {
        purge_subscription_files(&config);
        Self {
            inner: Arc::new(Inner {
                config,
                identity,
                tokens,
                http: crate::runner::http_client(),
                cache: Mutex::new(HashMap::new()),
                grant_gate: tokio::sync::Mutex::new(()),
                files: tokio::sync::Mutex::new(FileState::default()),
                git_identity: tokio::sync::Mutex::new(None),
                refresher: Mutex::new(None),
                codex_check: tokio::sync::Mutex::new(CodexCheck::Unchecked),
                repo_grants: Mutex::new(HashMap::new()),
                shell: Default::default(),
            }),
        }
    }

    pub fn config(&self) -> &BrokerConfig {
        &self.inner.config
    }

    /// Start the background refresher (idempotent): primes the GitHub grant
    /// so terminals can `git push` right after boot, then keeps the GitHub
    /// files fresh ahead of expiry.
    pub fn start(&self) {
        // A Cloud computer has nothing to keep fresh: its keys are asked for
        // per run, and GitHub is the machine's own.
        if self.inner.config.mode == BrokerMode::Computer {
            return;
        }
        let mut slot = lock(&self.inner.refresher);
        if slot.is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        *slot = Some(tokio::spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else { return };
                CredentialBroker { inner }.refresh_due().await;
                tokio::time::sleep(REFRESH_TICK).await;
            }
        }));
    }

    pub fn shutdown(&self) {
        if let Some(task) = lock(&self.inner.refresher).take() {
            task.abort();
        }
    }

    // -- grants -------------------------------------------------------------

    /// A grant valid for at least 5 more minutes (cached or fresh).
    pub async fn grant(&self, provider: VaultProvider) -> GrantOutcome {
        self.grant_within(provider, GRANT_SLACK, None).await
    }

    /// [`Self::grant`] for a run about to start: a cached grant older than
    /// [`RUN_REVALIDATE`] is checked with the vault first, so the run uses
    /// the provider's active account as it is now.
    async fn grant_for_run(&self, provider: VaultProvider) -> GrantOutcome {
        self.grant_within(provider, GRANT_SLACK, Some(RUN_REVALIDATE))
            .await
    }

    async fn grant_within(
        &self,
        provider: VaultProvider,
        min_validity: Duration,
        max_age: Option<Duration>,
    ) -> GrantOutcome {
        if let Some(hit) = self.cached(provider, min_validity, max_age) {
            return hit;
        }
        let _gate = self.inner.grant_gate.lock().await;
        if let Some(hit) = self.cached(provider, min_validity, max_age) {
            return hit;
        }
        match self.fetch(provider).await {
            GrantOutcome::Granted(grant) => {
                tracing::info!(
                    provider = provider.as_str(),
                    generation = grant.generation,
                    expires_in_s = grant.remaining_ms() / 1000,
                    "credentials: vault grant"
                );
                lock(&self.inner.cache).insert(
                    provider,
                    Cached::Granted {
                        grant: grant.clone(),
                        at: Instant::now(),
                    },
                );
                GrantOutcome::Granted(grant)
            }
            GrantOutcome::NotConnected(reason) => {
                tracing::info!(provider = provider.as_str(), %reason, "credentials: provider not connected");
                lock(&self.inner.cache).insert(
                    provider,
                    Cached::Missing {
                        at: Instant::now(),
                        reason: reason.clone(),
                    },
                );
                GrantOutcome::NotConnected(reason)
            }
            GrantOutcome::Unavailable(reason) => {
                // Offline fallback: a cached grant that is still valid keeps
                // working while the vault is unreachable.
                if let Some(Cached::Granted { grant, .. }) = lock(&self.inner.cache).get(&provider)
                    && grant.remaining_ms() > OFFLINE_MIN_VALIDITY.as_millis() as i64
                {
                    tracing::warn!(provider = provider.as_str(), %reason,
                        "credentials: vault unreachable; using the cached grant");
                    return GrantOutcome::Granted(grant.clone());
                }
                tracing::warn!(provider = provider.as_str(), %reason, "credentials: vault unreachable");
                GrantOutcome::Unavailable(reason)
            }
        }
    }

    fn cached(
        &self,
        provider: VaultProvider,
        min_validity: Duration,
        max_age: Option<Duration>,
    ) -> Option<GrantOutcome> {
        match lock(&self.inner.cache).get(&provider)? {
            Cached::Granted { grant, at }
                if grant.remaining_ms() > min_validity.as_millis() as i64
                    && max_age.is_none_or(|max| at.elapsed() < max) =>
            {
                Some(GrantOutcome::Granted(grant.clone()))
            }
            Cached::Missing { at, reason } if at.elapsed() < MISSING_TTL => {
                Some(GrantOutcome::NotConnected(reason.clone()))
            }
            _ => None,
        }
    }

    fn cached_grant(&self, provider: VaultProvider) -> Option<Grant> {
        match lock(&self.inner.cache).get(&provider)? {
            Cached::Granted { grant, .. } => Some(grant.clone()),
            Cached::Missing { .. } => None,
        }
    }

    async fn fetch(&self, provider: VaultProvider) -> GrantOutcome {
        // A GitHub grant is for the session repository's owner: without one
        // there is nothing to ask for.
        let repo = match provider {
            VaultProvider::Github => match self.inner.config.github_repo.as_deref() {
                Some(repo) => Some(repo),
                None => {
                    return GrantOutcome::NotConnected(
                        "this Cloud device has no GitHub repository".into(),
                    );
                }
            },
            _ => None,
        };
        self.fetch_for(provider, repo).await
    }

    async fn fetch_for(&self, provider: VaultProvider, repo: Option<&str>) -> GrantOutcome {
        let bearer = match self.inner.tokens.token().await {
            Ok(token) => token,
            Err(err) => return GrantOutcome::Unavailable(format!("no runner token: {err}")),
        };
        let identity = &self.inner.identity;
        let url = format!("{}/vault/{}/grant", identity.edge_url(), identity.org_id());
        for attempt in 0..2 {
            let body = identity.grant_request(provider.as_str(), repo);
            let res = match self
                .inner
                .http
                .post(&url)
                .bearer_auth(&bearer)
                .json(&body)
                .send()
                .await
            {
                Ok(res) => res,
                Err(err) => return GrantOutcome::Unavailable(describe_http_error(err)),
            };
            let status = res.status().as_u16();
            if res.status().is_success() {
                return match res.json::<Grant>().await {
                    Ok(grant) if !grant.access_token.is_empty() => GrantOutcome::Granted(grant),
                    Ok(_) => GrantOutcome::Unavailable("the vault returned an empty grant".into()),
                    Err(err) => GrantOutcome::Unavailable(format!(
                        "malformed grant: {}",
                        describe_http_error(err)
                    )),
                };
            }
            let body = EdgeErrorBody::read(res).await;
            // Replay fence (per device, across providers): our clock lagged
            // the last accepted ts (e.g. a restart). One retry, fresh ts.
            if body.error == "stale" && attempt == 0 {
                continue;
            }
            return classify_grant_failure(status, &body);
        }
        GrantOutcome::Unavailable("vault grant timestamp refused".into())
    }

    // -- a Cloud computer's GitHub ------------------------------------------

    /// A Cloud computer: let git reach `repo` (`owner/name`) with an App
    /// installation token for it ([`crate::computer_github`]). `Err` says
    /// why there is none (the App isn't installed on the owner, …).
    pub async fn computer_github(&self, repo: &str) -> Result<(), String> {
        if self.inner.config.mode != BrokerMode::Computer {
            return Ok(());
        }
        let grant = self.repo_grant(repo, GRANT_SLACK).await?;
        self.write_repo_token(repo, &grant).await;
        // Commits from the machine are the person's, unless they set an
        // identity of their own there.
        let _ = self.git_identity(&grant).await;
        self.start_repo_refresher();
        Ok(())
    }

    async fn repo_grant(&self, repo: &str, min_validity: Duration) -> Result<Grant, String> {
        let key = repo.to_ascii_lowercase();
        if let Some((grant, used)) = lock(&self.inner.repo_grants).get_mut(&key) {
            *used = Instant::now();
            if grant.remaining_ms() > min_validity.as_millis() as i64 {
                return Ok(grant.clone());
            }
        }
        let _gate = self.inner.grant_gate.lock().await;
        match self.fetch_for(VaultProvider::Github, Some(repo)).await {
            GrantOutcome::Granted(grant) => {
                tracing::info!(repo, "cloud computer: GitHub access granted");
                lock(&self.inner.repo_grants).insert(key, (grant.clone(), Instant::now()));
                Ok(grant)
            }
            GrantOutcome::NotConnected(reason) | GrantOutcome::Unavailable(reason) => {
                tracing::info!(repo, %reason, "cloud computer: no GitHub access");
                Err(reason)
            }
        }
    }

    async fn write_repo_token(&self, repo: &str, grant: &Grant) {
        let mut files = self.inner.files.lock().await;
        let config = &self.inner.config;
        let store = crate::computer_github::store_path(&config.data_dir);
        let existing = std::fs::read_to_string(&store).unwrap_or_default();
        let wanted = crate::computer_github::with_repo_token(&existing, repo, &grant.access_token);
        if wanted != existing
            && let Err(err) = store
                .parent()
                .map_or(Ok(()), private_dir)
                .map_err(crate::EngineError::from)
                .and_then(|()| write_private_atomic(&store, wanted.as_bytes()))
        {
            tracing::warn!(error = %err, "cloud computer: failed to write git credentials");
        }
        if !files.git_helper_configured {
            files.git_helper_configured =
                crate::computer_github::configure_git(&config.home, &store).await;
        }
        // `gh` for the same repository, in a config dir of its own: gh keeps
        // one token per host, and each repository has its own.
        let gh_dir = crate::computer_github::gh_config_dir(&config.data_dir, repo);
        let hosts = gh_dir.join("hosts.yml");
        let body = gh_hosts_body(grant);
        if std::fs::read_to_string(&hosts).ok().as_deref() != Some(body.as_str())
            && let Err(err) = private_dir(&gh_dir)
                .map_err(crate::EngineError::from)
                .and_then(|()| write_private_atomic(&hosts, body.as_bytes()))
        {
            tracing::warn!(error = %err, "cloud computer: failed to write gh hosts.yml");
        }
    }

    /// Whether `gh` is signed in on this machine by the person (a token in
    /// the engine's environment, or `gh auth login`), not by Halterio.
    fn gh_native_login(&self) -> bool {
        let config = &self.inner.config;
        config.gh_env_login
            || std::fs::read_to_string(config.gh_config_dir.join("hosts.yml")).is_ok_and(|raw| {
                raw.lines().next() != Some(HOSTS_MARKER)
                    && raw.lines().any(|line| line.trim_end() == "github.com:")
            })
    }

    /// Keeps the tokens of repositories used in the last
    /// [`REPO_GRANT_KEEP`] fresh, so a long turn can still push.
    fn start_repo_refresher(&self) {
        let mut slot = lock(&self.inner.refresher);
        if slot.is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        *slot = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(REFRESH_TICK).await;
                let Some(inner) = weak.upgrade() else { return };
                let broker = CredentialBroker { inner };
                let due: Vec<String> = {
                    let mut grants = lock(&broker.inner.repo_grants);
                    grants.retain(|_, (_, used)| used.elapsed() < REPO_GRANT_KEEP);
                    grants
                        .iter()
                        .filter(|(_, (grant, _))| {
                            grant.remaining_ms() <= REFRESH_AHEAD.as_millis() as i64
                        })
                        .map(|(repo, _)| repo.clone())
                        .collect()
                };
                for repo in due {
                    let fresh = broker.repo_grant(&repo, REFRESH_AHEAD).await;
                    if let Ok(grant) = fresh {
                        broker.write_repo_token(&repo, &grant).await;
                    }
                }
            }
        }));
    }

    // -- run environment ----------------------------------------------------

    /// Fill `request.env` for a spawn of `harness` on this Cloud device.
    /// `Err` when the provider has no login here at all: the run fails at
    /// once, saying where to sign in, instead of the CLI retrying without
    /// credentials.
    pub async fn prepare(
        &self,
        harness: HarnessId,
        request: &mut RunRequest,
    ) -> Result<(), String> {
        if self.inner.config.mode == BrokerMode::Computer {
            return self.prepare_computer(harness, request).await;
        }
        // GitHub: the credential store and hosts.yml (refreshed in place),
        // never the run's environment (fixed at spawn, outlived by the token).
        // The user's identity does go in the environment: it outranks any
        // git config, so an agent that sets one of its own (the App's bot,
        // which its token belongs to) still commits as the user.
        if let Some(grant) = self.github_grant().await
            && let Some(identity) = self.git_identity(&grant).await
        {
            for (key, value) in identity.env() {
                request.env.insert(key.into(), value);
            }
        }
        if harness == HarnessId::Codex {
            self.ensure_codex_starts().await;
        }
        match harness {
            HarnessId::Codex => match self.codex_home().await {
                Some(home) => {
                    request
                        .env
                        .insert("CODEX_HOME".into(), home.to_string_lossy().into_owned());
                }
                None if self.codex_native_login() => {}
                None => return Err(CODEX_NOT_SIGNED_IN.into()),
            },
            HarnessId::ClaudeCode => match self.claude_grant().await {
                Some(grant) => {
                    for (name, value) in claude_grant_env(&grant) {
                        request.env.insert(name.into(), value);
                    }
                }
                None if self.claude_native_login() => {}
                None => return Err(CLAUDE_NOT_SIGNED_IN.into()),
            },
            _ => {}
        }
        Ok(())
    }

    /// A run on a Cloud computer: the login in the account home the run uses
    /// (the CLI's own, or one Halterio's account switcher picked) wins; else
    /// the vault's API key; else the run fails, saying where to add one.
    async fn prepare_computer(
        &self,
        harness: HarnessId,
        request: &mut RunRequest,
    ) -> Result<(), String> {
        // A checkout of a GitHub repository: a fresh token for the turn.
        // Best-effort; git then says what's wrong.
        // `gh` too (pull requests), unless the person signed it in here
        // themselves: then theirs is used, as it is.
        if let Some(repo) = crate::computer_github::origin_repo(Path::new(&request.cwd)).await {
            match self.computer_github(&repo).await {
                Ok(()) => {
                    let own = ["GH_CONFIG_DIR", "GH_TOKEN", "GITHUB_TOKEN"]
                        .iter()
                        .any(|name| request.env.contains_key(*name));
                    let gh_dir =
                        crate::computer_github::gh_config_dir(&self.inner.config.data_dir, &repo);
                    if !own && !self.gh_native_login() && gh_dir.join("hosts.yml").exists() {
                        request.env.insert(
                            "GH_CONFIG_DIR".into(),
                            gh_dir.to_string_lossy().into_owned(),
                        );
                    }
                }
                Err(reason) => {
                    tracing::debug!(repo, %reason, "cloud computer: run starts without GitHub access");
                }
            }
        }
        match harness {
            HarnessId::Codex => {
                self.ensure_codex_starts().await;
                if self.codex_login_in(request.env.get("CODEX_HOME").map(Path::new)) {
                    return Ok(());
                }
                match self.codex_home().await {
                    Some(home) => {
                        request
                            .env
                            .insert("CODEX_HOME".into(), home.to_string_lossy().into_owned());
                        Ok(())
                    }
                    None => Err(COMPUTER_CODEX_NOT_SIGNED_IN.into()),
                }
            }
            HarnessId::ClaudeCode => {
                if self.claude_login_in(request.env.get("CLAUDE_CONFIG_DIR").map(Path::new)) {
                    return Ok(());
                }
                if let Some(login) = self.provider_claude().await {
                    for (name, value) in login.vars() {
                        request.env.insert(name.into(), value.into());
                    }
                    return Ok(());
                }
                match self.grant_for_run(VaultProvider::AnthropicKey).await {
                    GrantOutcome::Granted(grant) => {
                        for (name, value) in claude_grant_env(&grant) {
                            request.env.insert(name.into(), value);
                        }
                        Ok(())
                    }
                    _ => Err(COMPUTER_CLAUDE_NOT_SIGNED_IN.into()),
                }
            }
            _ => Ok(()),
        }
    }

    /// Claude Code's sign-in from the provider of this Cloud computer.
    async fn provider_claude(&self) -> Option<crate::shell_logins::ClaudeEnv> {
        if self.inner.config.mode != BrokerMode::Computer {
            return None;
        }
        self.inner.shell.claude(&self.inner.config.home).await
    }

    /// A Codex login in `home` (a run's `CODEX_HOME`), else in the default
    /// home, or an API key in the engine's environment.
    fn codex_login_in(&self, home: Option<&Path>) -> bool {
        match home {
            Some(home) => home.join("auth.json").exists() || self.inner.config.codex_env_login,
            None => self.codex_native_login(),
        }
    }

    /// A Claude login in `dir` (a run's `CLAUDE_CONFIG_DIR`, an account home
    /// only the CLI writes to), else in the default config dir, or one in the
    /// engine's environment. A Cloud computer is Linux: the CLI keeps it in
    /// `.credentials.json`.
    fn claude_login_in(&self, dir: Option<&Path>) -> bool {
        let Some(dir) = dir else {
            return self.claude_native_login();
        };
        let token = |oauth: &Value, field: &str| {
            oauth[field]
                .as_str()
                .is_some_and(|token| !token.trim().is_empty())
        };
        self.inner.config.claude_env_login
            || read_json(&dir.join(".credentials.json")).is_some_and(|value| {
                let oauth = &value["claudeAiOauth"];
                token(oauth, "accessToken") || token(oauth, "refreshToken")
            })
    }

    /// Which credential a run of `harness` would use now, in [`Self::prepare`]'s
    /// order (on a runner, Codex: the vault key, then the machine's own login;
    /// Claude Code: the machine's own login, then the vault key; on a Cloud
    /// computer the machine's own login first for both). Keyed by the grant's
    /// generation, so another key reads as different. `None` while the vault
    /// can't be reached: unknown is not a change.
    /// `home` is the account home a run would use (`None`: the CLI's own),
    /// for a Cloud computer, where [`Self::prepare_computer`] looks there.
    pub async fn credential_in(&self, harness: HarnessId, home: Option<&Path>) -> Option<String> {
        let generation = |grant: Grant| format!("{}:{}", grant.provider, grant.generation);
        if self.inner.config.mode == BrokerMode::Computer && harness == HarnessId::Codex {
            if self.codex_login_in(home) {
                return Some("native".into());
            }
            return match self.grant_for_run(VaultProvider::OpenaiKey).await {
                GrantOutcome::Granted(grant) => Some(generation(grant)),
                GrantOutcome::NotConnected(_) => Some("none".into()),
                GrantOutcome::Unavailable(_) => None,
            };
        }
        match harness {
            HarnessId::Codex => match self.grant_for_run(VaultProvider::OpenaiKey).await {
                GrantOutcome::Granted(grant) => Some(generation(grant)),
                GrantOutcome::Unavailable(_) => None,
                GrantOutcome::NotConnected(_) if self.codex_native_login() => {
                    Some("native".into())
                }
                GrantOutcome::NotConnected(_) => Some("none".into()),
            },
            HarnessId::ClaudeCode => {
                let computer = self.inner.config.mode == BrokerMode::Computer;
                if self.claude_login_in(home.filter(|_| computer)) {
                    return Some("native".into());
                }
                if let Some(login) = self.provider_claude().await {
                    return Some(login.fingerprint());
                }
                match self.grant_for_run(VaultProvider::AnthropicKey).await {
                    GrantOutcome::Granted(grant) => Some(generation(grant)),
                    GrantOutcome::NotConnected(_) => Some("none".into()),
                    GrantOutcome::Unavailable(_) => None,
                }
            }
            _ => None,
        }
    }

    /// [`Self::credential_in`] for the CLI's own home.
    pub async fn credential(&self, harness: HarnessId) -> Option<String> {
        self.credential_in(harness, None).await
    }

    /// Before the first Codex run: a machine image whose global npm Codex
    /// lacks its native binary (an optional dependency) fails every spawn,
    /// so reinstall it once. Later runs wait on a repair in progress.
    async fn ensure_codex_starts(&self) {
        let mut check = self.inner.codex_check.lock().await;
        match *check {
            CodexCheck::Passed => return,
            CodexCheck::FailedAt(at) if at.elapsed() < CODEX_REPAIR_RETRY => return,
            _ => {}
        }
        *check = match halterio_harness::codex::npm_repair::repair().await {
            Ok(halterio_harness::codex::npm_repair::Repair::NotNeeded) => CodexCheck::Passed,
            Ok(halterio_harness::codex::npm_repair::Repair::Repaired { version }) => {
                tracing::info!(%version, "reinstalled Codex with its native binary");
                CodexCheck::Passed
            }
            Err(error) => {
                tracing::warn!(%error, "Codex is missing its native binary and the reinstall failed");
                CodexCheck::FailedAt(Instant::now())
            }
        };
    }

    /// A Codex login the sandbox has on its own (`codex login` inside it, or
    /// an API key in the engine's environment).
    fn codex_native_login(&self) -> bool {
        self.inner
            .config
            .home
            .join(".codex")
            .join("auth.json")
            .exists()
            || self.inner.config.codex_env_login
    }

    /// The GitHub token (files synced), or `None` when not connected/unreachable.
    pub async fn github_token(&self) -> Option<String> {
        self.github_grant().await.map(|grant| grant.access_token)
    }

    /// The GitHub grant, its files synced (or cleared when not connected).
    async fn github_grant(&self) -> Option<Grant> {
        match self.grant(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                Some(grant)
            }
            GrantOutcome::NotConnected(_) => {
                self.clear_github_files().await;
                None
            }
            GrantOutcome::Unavailable(_) => None,
        }
    }

    /// Make sure git can authenticate to github.com before a clone (no-op
    /// without a grant: public repositories still clone). `Err` carries why
    /// there is no grant (e.g. the App isn't installed on the owner), for a
    /// clone that then fails.
    pub async fn ensure_git_credentials(&self) -> Result<(), String> {
        match self.grant(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                Ok(())
            }
            GrantOutcome::NotConnected(reason) => {
                self.clear_github_files().await;
                Err(reason)
            }
            GrantOutcome::Unavailable(reason) => Err(reason),
        }
    }

    /// The managed `CODEX_HOME` when the vault has an OpenAI key for Cloud.
    pub async fn codex_home(&self) -> Option<PathBuf> {
        let home = managed_codex_home(&self.inner.config.data_dir);
        let auth_file = home.join("auth.json");
        match self.grant_for_run(VaultProvider::OpenaiKey).await {
            GrantOutcome::Granted(grant) => self
                .write_codex_auth(&home, codex_api_key_auth_json(&grant.access_token))
                .await
                .then_some(home),
            // Offline with nothing cached: the key written last still works.
            GrantOutcome::Unavailable(_) => auth_file.exists().then_some(home),
            GrantOutcome::NotConnected(_) => {
                // Revoked/disconnected: never leave a stale credential behind.
                let _files = self.inner.files.lock().await;
                if auth_file.exists() {
                    let _ = std::fs::remove_file(&auth_file);
                    tracing::info!("credentials: removed the managed Codex login (no grant)");
                }
                None
            }
        }
    }

    /// Resolve Claude Code's credential for a spawn (see the module docs):
    /// the vault's key or plan token to inject, or `None` for the machine's
    /// own login (or nothing at all).
    pub async fn prepare_claude(&self) -> Option<String> {
        self.claude_grant().await.map(|grant| grant.access_token)
    }

    /// [`Self::prepare_claude`] with what the grant is ([`claude_grant_env`]).
    async fn claude_grant(&self) -> Option<Grant> {
        if self.claude_native_login() {
            return None;
        }
        match self.grant_for_run(VaultProvider::AnthropicKey).await {
            GrantOutcome::Granted(grant) => Some(grant),
            _ => None,
        }
    }

    fn claude_credentials_file(&self) -> PathBuf {
        claude_credentials_file(&self.inner.config)
    }

    /// The unmodified CLI's own login (`claude auth login` on the machine
    /// writes `.credentials.json` with a real refresh token), or an inherited
    /// env login. A vault login an older broker wrote (empty refresh token)
    /// is not one, and is deleted at start.
    fn claude_native_login(&self) -> bool {
        self.inner.config.claude_env_login
            || read_json(&self.claude_credentials_file())
                .is_some_and(|value| is_native_claude_oauth(&value["claudeAiOauth"]))
    }

    /// Write `auth.json` (0600, atomic) into the managed home when its
    /// credential differs from `desired`; seeds `config.toml` once. Returns
    /// whether the home is usable.
    async fn write_codex_auth(&self, home: &Path, desired: Value) -> bool {
        let _files = self.inner.files.lock().await;
        if let Err(err) = private_dir(home) {
            tracing::warn!(error = %err, "credentials: cannot create the managed CODEX_HOME");
            return false;
        }
        seed_codex_config(
            home,
            &self.inner.config.home.join(".codex").join("config.toml"),
        );
        let path = home.join("auth.json");
        let current = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
        if current
            .as_ref()
            .is_some_and(|current| same_codex_credential(current, &desired))
        {
            return true;
        }
        let bytes = match serde_json::to_vec_pretty(&desired) {
            Ok(bytes) => bytes,
            Err(_) => return false,
        };
        match write_private_atomic(&path, &bytes) {
            Ok(()) => {
                tracing::info!("credentials: wrote the managed Codex login");
                true
            }
            Err(err) => {
                tracing::warn!(error = %err, "credentials: failed to write the managed Codex login");
                false
            }
        }
    }

    // -- GitHub files -------------------------------------------------------

    async fn sync_github_files(&self, grant: &Grant) {
        let mut files = self.inner.files.lock().await;
        let config = &self.inner.config;
        let store = git_credentials_path(&config.data_dir);
        let line = format!("https://x-access-token:{}@github.com\n", grant.access_token);
        // Rewritten when it differs (a new token, or git's own `erase` after
        // a rejected push emptied the store).
        if std::fs::read_to_string(&store).ok().as_deref() != Some(line.as_str())
            && let Err(err) = store
                .parent()
                .map_or(Ok(()), private_dir)
                .map_err(crate::EngineError::from)
                .and_then(|()| write_private_atomic(&store, line.as_bytes()))
        {
            tracing::warn!(error = %err, "credentials: failed to write git credentials");
        }
        if !files.git_helper_configured {
            files.git_helper_configured = configure_git_helper(&config.home, &store).await;
        }
        write_gh_hosts(&config.home, grant);
    }

    /// The user's git identity from the grant's GitHub login: their name and
    /// GitHub noreply address (`{id}+{login}@users.noreply.github.com`,
    /// which ties a commit to their account whatever their email settings).
    /// Looked up once per login; `None` until GitHub answers. Also stamped as
    /// the machine's global git identity for the user's own terminals, unless
    /// they set their own.
    async fn git_identity(&self, grant: &Grant) -> Option<GitIdentity> {
        let login = grant
            .account
            .as_deref()
            .map(str::trim)
            .filter(|login| is_github_login(login))?;
        let mut cached = self.inner.git_identity.lock().await;
        if let Some((known, identity)) = cached.as_ref()
            && known == login
        {
            return Some(identity.clone());
        }
        let api = self.inner.config.github_api.trim_end_matches('/');
        let user = match github_get(
            &self.inner.http,
            &format!("{api}/users/{login}"),
            &grant.access_token,
        )
        .await
        {
            Ok(user) => user,
            Err(err) => {
                let error = match err {
                    GithubError::Unauthorized => "unauthorized".to_string(),
                    GithubError::Other(error) => error,
                };
                tracing::warn!(%error, login, "credentials: GitHub user lookup failed");
                return None;
            }
        };
        let identity = GitIdentity::from_user(login, &user)?;
        configure_git_identity(&self.inner.config.home, &identity).await;
        *cached = Some((login.to_string(), identity.clone()));
        Some(identity)
    }

    async fn clear_github_files(&self) {
        let _files = self.inner.files.lock().await;
        let store = git_credentials_path(&self.inner.config.data_dir);
        if store.exists() {
            let _ = std::fs::remove_file(&store);
            tracing::info!("credentials: removed git credentials (GitHub not connected)");
        }
        let hosts = gh_hosts_path(&self.inner.config.home);
        if is_managed_hosts(&hosts) {
            let _ = std::fs::remove_file(&hosts);
        }
    }

    /// One background pass (the refresher runs it every minute): GitHub,
    /// probed every few minutes when absent, re-granted ~10 min before expiry.
    pub async fn refresh_due(&self) {
        let github_due = match self.cached_grant(VaultProvider::Github) {
            Some(grant) => grant.remaining_ms() <= REFRESH_AHEAD.as_millis() as i64,
            None => {
                let mut files = self.inner.files.lock().await;
                let due = files
                    .last_github_probe
                    .is_none_or(|at| at.elapsed() >= GITHUB_PROBE_EVERY);
                if due {
                    files.last_github_probe = Some(Instant::now());
                }
                due
            }
        };
        if github_due {
            match self
                .grant_within(VaultProvider::Github, REFRESH_AHEAD, None)
                .await
            {
                GrantOutcome::Granted(grant) => self.sync_github_files(&grant).await,
                GrantOutcome::NotConnected(_) => self.clear_github_files().await,
                GrantOutcome::Unavailable(_) => {}
            }
        }
    }

    // -- GitHub repositories ------------------------------------------------

    /// `ListGithubRepos`: repositories the device's GitHub grant (an App
    /// installation token) can see — the installation's repositories —
    /// filtered by `query` (case-insensitive substring of `owner/name`),
    /// newest push first.
    pub async fn list_github_repos(&self, query: Option<&str>) -> Result<Vec<GithubRepo>, String> {
        let token = match self.grant(VaultProvider::Github).await {
            GrantOutcome::Granted(grant) => {
                self.sync_github_files(&grant).await;
                grant.access_token
            }
            GrantOutcome::NotConnected(_) => return Err(GITHUB_NOT_CONNECTED.into()),
            GrantOutcome::Unavailable(reason) => {
                return Err(format!("Couldn't reach the credential vault: {reason}"));
            }
        };
        let repos =
            match fetch_github_repos(&self.inner.http, &self.inner.config.github_api, &token).await
            {
                Ok(repos) => repos,
                Err(GithubError::Unauthorized) => {
                    // The grant is dead on GitHub's side: drop it so the next
                    // call re-grants instead of reusing it until expiry.
                    lock(&self.inner.cache).remove(&VaultProvider::Github);
                    return Err(
                    "GitHub rejected this device's token — reconnect GitHub in Settings → Cloud"
                        .into(),
                );
                }
                Err(GithubError::Other(message)) => return Err(message),
            };
        Ok(filter_and_sort_repos(repos, query))
    }
}

/// Vault failure → outcome. Only transient failures (502 `upstream`, 503
/// `unavailable`, 408/429, and the runner bearer itself being refused) keep a
/// cached grant alive; 403 (`device_unknown`/`device_revoked`/
/// `not_authorized`/`forbidden`/`disabled`), 409 `needs_reconnect`, a bad
/// signature, and either kill switch (`disabled`, even as a 503) drop it.
fn classify_grant_failure(status: u16, body: &EdgeErrorBody) -> GrantOutcome {
    let detail = body.describe();
    let error = body.error.as_str();
    if error == "disabled" || error == "bad_signature" {
        return GrantOutcome::NotConnected(detail);
    }
    if status >= 500 || matches!(status, 401 | 408 | 429) {
        return GrantOutcome::Unavailable(format!("vault grant failed ({status}): {detail}"));
    }
    GrantOutcome::NotConnected(detail)
}

#[async_trait::async_trait]
impl crate::registry::RunEnvironment for CredentialBroker {
    async fn prepare(&self, harness: HarnessId, request: &mut RunRequest) -> Result<(), String> {
        CredentialBroker::prepare(self, harness, request).await
    }

    async fn credential(&self, harness: HarnessId, home: Option<&Path>) -> Option<String> {
        self.credential_in(harness, home).await
    }

    async fn github_access(&self, repo: &str) -> Result<(), String> {
        self.computer_github(repo).await
    }

    async fn add_accounts(
        &self,
        accounts: &mut Vec<halterio_proto::AgentAccount>,
        claude_home: Option<&Path>,
    ) {
        if let Some(login) = self.provider_claude().await {
            // As a run decides it ([`Self::prepare_computer`]), so the row
            // in use is the one runs use.
            let in_use = !self.claude_login_in(claude_home);
            if in_use {
                for account in accounts.iter_mut() {
                    account.active &= account.harness != HarnessId::ClaudeCode;
                }
            }
            accounts.push(login.account(in_use));
        }
    }
}

// ---------------------------------------------------------------------------
// Codex auth.json
// ---------------------------------------------------------------------------

/// `auth.json` for the user's own OpenAI API key.
pub fn codex_api_key_auth_json(key: &str) -> Value {
    json!({ "OPENAI_API_KEY": key })
}

/// Same credential (ignoring `last_refresh`, which we restamp).
fn same_codex_credential(current: &Value, desired: &Value) -> bool {
    current.get("OPENAI_API_KEY") == desired.get("OPENAI_API_KEY")
        && current.get("tokens") == desired.get("tokens")
}

/// Seed the managed home's `config.toml` once: a copy of the user's
/// `~/.codex/config.toml` when present, pinned to file-based credentials.
fn seed_codex_config(home: &Path, user_config: &Path) {
    let path = home.join("config.toml");
    if path.exists() {
        return;
    }
    let user = std::fs::read_to_string(user_config).unwrap_or_default();
    let mut seeded = String::new();
    if !user.contains("cli_auth_credentials_store") {
        // Top-level key first (before any [table]): the managed auth.json is
        // the credential, never a keyring entry.
        seeded.push_str("cli_auth_credentials_store = \"file\"\n");
    }
    seeded.push_str(&user);
    if let Err(err) = std::fs::write(&path, seeded) {
        tracing::warn!(error = %err, "credentials: failed to seed the managed codex config.toml");
    }
}

// ---------------------------------------------------------------------------
// Claude Code credentials
// ---------------------------------------------------------------------------

fn claude_credentials_file(config: &BrokerConfig) -> PathBuf {
    config.claude_config_dir.join(".credentials.json")
}

fn claude_native_backup(config: &BrokerConfig) -> PathBuf {
    config
        .data_dir
        .join("cloud")
        .join("claude-native-credentials.json")
}

/// Drop a vault `claudeAiOauth` an older broker wrote (empty refresh token),
/// restoring the native login it had backed up, if any; a native login is
/// untouched.
fn clear_managed_claude(config: &BrokerConfig) {
    let path = claude_credentials_file(config);
    let Ok(Some(mut value)) = read_json_guarded(&path) else {
        return;
    };
    let Some(map) = value.as_object_mut() else {
        return;
    };
    let managed = map
        .get("claudeAiOauth")
        .is_some_and(|oauth| oauth.is_object() && !is_native_claude_oauth(oauth));
    if !managed {
        return;
    }
    let backup = claude_native_backup(config);
    match read_json(&backup) {
        Some(native) => {
            map.insert("claudeAiOauth".into(), native);
        }
        None => {
            map.remove("claudeAiOauth");
        }
    }
    let result = serde_json::to_vec_pretty(&value)
        .map_err(|err| crate::EngineError::Other(err.to_string()))
        .and_then(|bytes| write_private_atomic(&path, &bytes));
    match result {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            tracing::info!("credentials: deleted a Claude login the vault had written");
        }
        Err(err) => tracing::warn!(error = %err, "credentials: failed to clear the Claude login"),
    }
}

/// Delete the subscription logins an older broker wrote on this machine
/// (SI3, docs/design/agent-sign-in.md §3.4): a managed `CODEX_HOME` whose
/// `auth.json` holds ChatGPT tokens, and a vault `claudeAiOauth` (empty
/// refresh token) in Claude Code's `.credentials.json` — putting back the
/// native login it displaced. An API key in the managed home, a native login
/// and everything else stay. Idempotent; runs whenever a broker is made.
pub fn purge_subscription_files(config: &BrokerConfig) {
    let auth = managed_codex_home(&config.data_dir).join("auth.json");
    if read_json(&auth).is_some_and(|value| value.get("tokens").is_some()) {
        // Zeroed first, so the tokens aren't left in the freed blocks of a
        // file a crash interrupted halfway.
        if let Ok(len) = std::fs::metadata(&auth).map(|m| m.len()) {
            let _ = std::fs::write(&auth, vec![0u8; len as usize]);
        }
        match std::fs::remove_file(&auth) {
            Ok(()) => tracing::info!("credentials: deleted a ChatGPT login the vault had written"),
            Err(err) => tracing::warn!(error = %err, "credentials: failed to delete the managed ChatGPT login"),
        }
    }
    clear_managed_claude(config);
}

/// Scrub every credential file a broker manages — a copied (forked /
/// template) runner identity is being discarded. User files, repositories,
/// and a native Claude login (real refresh token) are left alone.
pub fn discard_managed_credentials(config: &BrokerConfig) {
    let codex = managed_codex_home(&config.data_dir);
    if codex.exists() {
        match std::fs::remove_dir_all(&codex) {
            Ok(()) => tracing::info!("credentials: discarded a previous managed CODEX_HOME"),
            Err(err) => {
                tracing::warn!(error = %err, "credentials: failed to remove the managed CODEX_HOME")
            }
        }
    }
    if std::fs::remove_file(git_credentials_path(&config.data_dir)).is_ok() {
        tracing::info!("credentials: discarded previous git credentials");
    }
    let hosts = gh_hosts_path(&config.home);
    if is_managed_hosts(&hosts) {
        let _ = std::fs::remove_file(&hosts);
    }
    clear_managed_claude(config);
}

/// A login written by the CLI itself carries a real refresh token.
fn is_native_claude_oauth(oauth: &Value) -> bool {
    oauth["refreshToken"]
        .as_str()
        .is_some_and(|token| !token.trim().is_empty())
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// `Ok(None)` = missing; `Err` = present but not a JSON object (never
/// overwrite a file we can't parse — it may hold the user's own state).
fn read_json_guarded(path: &Path) -> Result<Option<Value>, ()> {
    match std::fs::read(path) {
        Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
            Ok(value) if value.is_object() => Ok(Some(value)),
            _ => Err(()),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

// ---------------------------------------------------------------------------
// git + gh
// ---------------------------------------------------------------------------

/// `git config --global credential.https://github.com.helper "store --file=…"`
/// (only when it differs). `HOME` is pinned so the "global" config is the
/// broker's home. Returns whether the helper is in place.
/// Wire the store as git's helper for github.com. An empty helper comes
/// first: it resets the helper list, so a helper from the system config
/// (Apple git's `osxkeychain`, a distro's libsecret or cache) never also
/// stores — or prompts to store — the short-lived App token.
async fn configure_git_helper(home: &Path, store: &Path) -> bool {
    let key = "credential.https://github.com.helper";
    let value = format!("store --file=\"{}\"", store.display());
    let git = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(args)
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        cmd
    };
    let wanted = format!("\n{value}\n");
    if let Ok(out) = git(&["config", "--global", "--get-all", key])
        .output()
        .await
        && out.status.success()
        && String::from_utf8_lossy(&out.stdout) == wanted
    {
        return true;
    }
    let run = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&args).output().await
    };
    let steps = [
        vec![
            "config".into(),
            "--global".into(),
            "--replace-all".into(),
            key.into(),
            String::new(),
        ],
        vec![
            "config".into(),
            "--global".into(),
            "--add".into(),
            key.into(),
            value.clone(),
        ],
    ];
    for step in steps {
        match run(step).await {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                tracing::warn!(stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                    "credentials: git config failed");
                return false;
            }
            Err(err) => {
                tracing::warn!(error = %err, "credentials: git is not runnable");
                return false;
            }
        }
    }
    tracing::info!("credentials: git credential helper configured for github.com");
    true
}

fn gh_hosts_path(home: &Path) -> PathBuf {
    home.join(".config").join("gh").join("hosts.yml")
}

fn is_managed_hosts(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| raw.lines().next() == Some(HOSTS_MARKER))
}

/// A `hosts.yml` signing `gh` in to github.com with `grant`'s token.
fn gh_hosts_body(grant: &Grant) -> String {
    let user = grant
        .account
        .clone()
        .filter(|login| !login.trim().is_empty() && !login.contains(['\n', ':', '"']))
        .unwrap_or_else(|| "x-access-token".into());
    let token = &grant.access_token;
    format!(
        "{HOSTS_MARKER}\ngithub.com:\n    users:\n        {user}:\n            oauth_token: {token}\n    git_protocol: https\n    oauth_token: {token}\n    user: {user}\n"
    )
}

/// `~/.config/gh/hosts.yml` for interactive terminals — written only when
/// absent or already Halterio-managed (a user's own `gh auth login` wins).
fn write_gh_hosts(home: &Path, grant: &Grant) {
    let path = gh_hosts_path(home);
    if path.exists() && !is_managed_hosts(&path) {
        return;
    }
    let body = gh_hosts_body(grant);
    if std::fs::read_to_string(&path).ok().as_deref() == Some(body.as_str()) {
        return;
    }
    if let Some(dir) = path.parent()
        && let Err(err) = std::fs::create_dir_all(dir)
    {
        tracing::warn!(error = %err, "credentials: cannot create the gh config dir");
        return;
    }
    if let Err(err) = write_private_atomic(&path, body.as_bytes()) {
        tracing::warn!(error = %err, "credentials: failed to write gh hosts.yml");
    }
}

/// Who a Cloud machine's commits are by: the signed-in GitHub user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitIdentity {
    pub name: String,
    pub email: String,
}

impl GitIdentity {
    /// From `GET /users/{login}`: the profile name (else the login) and the
    /// noreply address keyed by the account id.
    fn from_user(login: &str, user: &Value) -> Option<Self> {
        let id = user["id"].as_u64()?;
        let login = user["login"]
            .as_str()
            .filter(|l| is_github_login(l))
            .unwrap_or(login);
        let name = user["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.contains(['\n', '<', '>']))
            .unwrap_or(login);
        Some(Self {
            name: name.to_string(),
            email: format!("{id}+{login}@users.noreply.github.com"),
        })
    }

    fn env(&self) -> [(&'static str, String); 4] {
        [
            ("GIT_AUTHOR_NAME", self.name.clone()),
            ("GIT_AUTHOR_EMAIL", self.email.clone()),
            ("GIT_COMMITTER_NAME", self.name.clone()),
            ("GIT_COMMITTER_EMAIL", self.email.clone()),
        ]
    }
}

fn is_github_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The machine's global git identity, for the user's own terminals: set
/// when there is none, or when it's a bot's (an agent that configured the
/// App it pushes as). An identity the user chose stays.
async fn configure_git_identity(home: &Path, identity: &GitIdentity) {
    let git = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(args)
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        cmd
    };
    let current = match git(&["config", "--global", "user.email"]).output().await {
        Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        Err(_) => return,
    };
    if !current.is_empty() && !current.contains("[bot]") {
        return;
    }
    for (key, value) in [
        ("user.name", &identity.name),
        ("user.email", &identity.email),
    ] {
        if let Err(err) = git(&["config", "--global", key, value]).output().await {
            tracing::warn!(error = %err, "credentials: setting the git identity failed");
            return;
        }
    }
}

/// `dir` created and made owner-only (0700 on Unix).
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// GitHub REST
// ---------------------------------------------------------------------------

enum GithubError {
    Unauthorized,
    Other(String),
}

async fn github_get(http: &reqwest::Client, url: &str, token: &str) -> Result<Value, GithubError> {
    let res = http
        .get(url)
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|err| {
            GithubError::Other(format!(
                "GitHub is unreachable: {}",
                describe_http_error(err)
            ))
        })?;
    let status = res.status().as_u16();
    if status == 401 {
        return Err(GithubError::Unauthorized);
    }
    if !res.status().is_success() {
        return Err(GithubError::Other(format!(
            "GitHub request failed ({status})"
        )));
    }
    res.json::<Value>().await.map_err(|err| {
        GithubError::Other(format!(
            "malformed GitHub reply: {}",
            describe_http_error(err)
        ))
    })
}

/// Paginate `{url}&page=N` (100 per page) collecting `items(reply)`.
async fn github_pages(
    http: &reqwest::Client,
    url: &str,
    token: &str,
    items: impl Fn(&Value) -> Vec<Value>,
) -> Result<Vec<Value>, GithubError> {
    let mut out = Vec::new();
    for page in 1..=GITHUB_MAX_PAGES {
        let reply = github_get(http, &format!("{url}&page={page}"), token).await?;
        let batch = items(&reply);
        let full = batch.len() >= 100;
        out.extend(batch);
        if !full {
            break;
        }
    }
    Ok(out)
}

/// An installation token sees exactly its installation's repositories.
async fn fetch_github_repos(
    http: &reqwest::Client,
    api: &str,
    token: &str,
) -> Result<Vec<GithubRepo>, GithubError> {
    let api = api.trim_end_matches('/');
    let raw = github_pages(
        http,
        &format!("{api}/installation/repositories?per_page=100"),
        token,
        |reply| {
            reply["repositories"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        },
    )
    .await?;
    Ok(raw.iter().filter_map(parse_github_repo).collect())
}

fn parse_github_repo(value: &Value) -> Option<GithubRepo> {
    let full_name = value["full_name"].as_str()?.to_owned();
    Some(GithubRepo {
        clone_url: value["clone_url"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://github.com/{full_name}.git")),
        default_branch: value["default_branch"]
            .as_str()
            .unwrap_or("main")
            .to_owned(),
        private: value["private"].as_bool().unwrap_or(false),
        description: value["description"]
            .as_str()
            .filter(|d| !d.trim().is_empty())
            .map(str::to_owned),
        pushed_at: value["pushed_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis())
            .unwrap_or(0),
        full_name,
    })
}

/// Dedupe by `owner/name`, keep `query` matches (case-insensitive substring),
/// newest push first.
pub fn filter_and_sort_repos(repos: Vec<GithubRepo>, query: Option<&str>) -> Vec<GithubRepo> {
    let needle = query
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<GithubRepo> = repos
        .into_iter()
        .filter(|repo| seen.insert(repo.full_name.to_lowercase()))
        .filter(|repo| {
            needle
                .as_deref()
                .is_none_or(|needle| repo.full_name.to_lowercase().contains(needle))
        })
        .collect();
    out.sort_by(|a, b| {
        b.pushed_at
            .cmp(&a.pushed_at)
            .then_with(|| a.full_name.cmp(&b.full_name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::{GitIdentity, configure_git_identity};

    #[tokio::test]
    async fn the_machine_identity_never_overrides_the_users_own() {
        let home = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .env("HOME", home.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let user = GitIdentity {
            name: "Octo Cat".into(),
            email: "583231+octo@users.noreply.github.com".into(),
        };
        // A bot identity an agent configured is replaced.
        git(&[
            "config",
            "--global",
            "user.email",
            "354519665+halterio[bot]@users.noreply.github.com",
        ]);
        configure_git_identity(home.path(), &user).await;
        assert_eq!(git(&["config", "--global", "user.email"]), user.email);
        // One the user chose stays.
        git(&["config", "--global", "user.email", "me@example.com"]);
        configure_git_identity(home.path(), &user).await;
        assert_eq!(git(&["config", "--global", "user.email"]), "me@example.com");
    }

    #[test]
    fn identity_comes_from_the_github_profile() {
        let user = serde_json::json!({"login": "octo", "id": 7, "name": "  "});
        let identity = GitIdentity::from_user("octo", &user).unwrap();
        assert_eq!(
            identity.name, "octo",
            "a blank name falls back to the login"
        );
        assert_eq!(identity.email, "7+octo@users.noreply.github.com");
        assert!(GitIdentity::from_user("octo", &serde_json::json!({"login": "octo"})).is_none());
    }
    use super::*;

    fn grant(access_token: &str) -> Grant {
        Grant {
            provider: "openai-key".into(),
            access_token: access_token.into(),
            expires_at: crate::now_ms() + 3_600_000,
            account: Some("…abcd".into()),
            generation: 3,
            kind: None,
            plan: None,
        }
    }

    #[test]
    fn a_plan_token_goes_to_claude_code_as_its_oauth_token_never_as_an_api_key() {
        let key = grant("sk-ant-api03-key");
        assert_eq!(
            claude_grant_env(&key),
            vec![("ANTHROPIC_API_KEY", "sk-ant-api03-key".to_string())]
        );

        // By its prefix alone (a vault that doesn't say what it holds yet).
        let token = grant("sk-ant-oat01-token");
        assert_eq!(
            claude_grant_env(&token),
            vec![("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-token".to_string())]
        );

        // With its plan, so Claude Code offers the plan's models.
        let with_plan = Grant {
            kind: Some("claude-plan".into()),
            plan: Some("max".into()),
            ..grant("sk-ant-oat01-token")
        };
        assert_eq!(
            claude_grant_env(&with_plan),
            vec![
                ("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-token".to_string()),
                ("CLAUDE_CODE_SUBSCRIPTION_TYPE", "max".to_string()),
            ]
        );

        // A plan that isn't a plain word never reaches the environment.
        let odd = Grant {
            plan: Some("Max; rm -rf".into()),
            ..grant("sk-ant-oat01-token")
        };
        assert_eq!(claude_grant_env(&odd).len(), 1);
    }

    #[test]
    fn codex_api_key_auth_json_holds_only_the_key() {
        assert_eq!(
            codex_api_key_auth_json("sk-x"),
            json!({ "OPENAI_API_KEY": "sk-x" })
        );
        let a = codex_api_key_auth_json("sk-x");
        let mut b = a.clone();
        b["last_refresh"] = json!("1999-01-01T00:00:00Z");
        assert!(same_codex_credential(&a, &b));
        assert!(!same_codex_credential(&a, &codex_api_key_auth_json("sk-y")));
    }

    fn broker_config(root: &Path) -> BrokerConfig {
        BrokerConfig {
            mode: BrokerMode::Runner,
            data_dir: root.join("data"),
            home: root.join("home"),
            github_api: "http://127.0.0.1:9".into(),
            claude_config_dir: root.join("home/.claude"),
            claude_config_file: root.join("home/.claude.json"),
            claude_env_login: false,
            codex_env_login: false,
            gh_config_dir: root.join("home/.config/gh"),
            gh_env_login: false,
            github_repo: None,
        }
    }

    fn write(path: &Path, value: &Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }

    /// SI3: what an older broker wrote of subscription logins is deleted; an
    /// API key and native logins stay.
    #[test]
    fn subscription_files_an_older_broker_wrote_are_purged() {
        let tmp = tempfile::tempdir().unwrap();
        let config = broker_config(tmp.path());
        let codex_auth = managed_codex_home(&config.data_dir).join("auth.json");
        let claude_file = claude_credentials_file(&config);
        let backup = claude_native_backup(&config);
        let native = json!({"accessToken": "sk-ant-oat01-native", "refreshToken": "sk-ant-ort01-native", "expiresAt": 1});

        // The vault's ChatGPT login in the managed home; the vault's Claude
        // login (empty refresh token) over a backed-up native one.
        write(
            &codex_auth,
            &json!({"OPENAI_API_KEY": null, "tokens": {"id_token": "i", "access_token": "chatgpt-at", "refresh_token": "", "account_id": "a"}}),
        );
        write(
            &claude_file,
            &json!({
                "claudeAiOauth": {"accessToken": "sk-ant-oat01-vault", "refreshToken": "", "expiresAt": 1},
                "mcpOAuth": {"kept": true}
            }),
        );
        write(&backup, &native);

        purge_subscription_files(&config);
        assert!(!codex_auth.exists(), "the ChatGPT login is gone");
        let claude = read_json(&claude_file).unwrap();
        assert_eq!(claude["claudeAiOauth"], native, "the native login is back");
        assert_eq!(claude["mcpOAuth"], json!({"kept": true}));
        assert!(!backup.exists());
        let text = std::fs::read_to_string(&claude_file).unwrap();
        assert!(!text.contains("sk-ant-oat01-vault"));

        // Idempotent, and never touches what the machine owns: a native
        // login and an API key in the managed home stay as they are.
        write(&codex_auth, &codex_api_key_auth_json("sk-proj-kept"));
        purge_subscription_files(&config);
        assert_eq!(read_json(&claude_file).unwrap()["claudeAiOauth"], native);
        assert_eq!(read_json(&codex_auth).unwrap(), codex_api_key_auth_json("sk-proj-kept"));

        // A vault Claude login with nothing to restore is removed outright.
        write(
            &claude_file,
            &json!({"claudeAiOauth": {"accessToken": "sk-ant-oat01-vault", "refreshToken": "", "expiresAt": 1}}),
        );
        purge_subscription_files(&config);
        assert_eq!(read_json(&claude_file).unwrap(), json!({}));
    }

    #[test]
    fn vault_failures_classify_per_the_contract() {
        let body = |error: &str| EdgeErrorBody {
            error: error.into(),
            message: String::new(),
        };
        let not_connected = |status, error: &str| {
            matches!(
                classify_grant_failure(status, &body(error)),
                GrantOutcome::NotConnected(_)
            )
        };
        let unavailable = |status, error: &str| {
            matches!(
                classify_grant_failure(status, &body(error)),
                GrantOutcome::Unavailable(_)
            )
        };
        for error in [
            "device_unknown",
            "device_revoked",
            "not_authorized",
            "forbidden",
            "disabled",
        ] {
            assert!(not_connected(403, error), "{error}");
        }
        assert!(not_connected(409, "needs_reconnect"));
        assert!(not_connected(404, "not_found"));
        assert!(not_connected(401, "bad_signature"));
        // The global kill switch drops cached grants too.
        assert!(not_connected(503, "disabled"));
        assert!(unavailable(502, "upstream"));
        assert!(unavailable(503, "unavailable"));
        assert!(unavailable(429, ""));
        assert!(unavailable(401, "stale"));
        assert!(unavailable(401, "unauthorized"));
    }

    #[test]
    fn grant_debug_never_prints_secrets() {
        let printed = format!("{:?}", grant("super-secret-access"));
        assert!(!printed.contains("super-secret-access"));
    }

    #[test]
    fn repos_dedupe_filter_and_sort_newest_first() {
        let repo = |name: &str, pushed_at: i64| GithubRepo {
            full_name: name.into(),
            clone_url: format!("https://github.com/{name}.git"),
            default_branch: "main".into(),
            private: false,
            description: None,
            pushed_at,
        };
        let repos = vec![
            repo("acme/old", 1),
            repo("acme/New-App", 30),
            repo("other/thing", 20),
            repo("acme/new-app", 30),
        ];
        let all = filter_and_sort_repos(repos.clone(), None);
        assert_eq!(
            all.iter().map(|r| r.full_name.as_str()).collect::<Vec<_>>(),
            ["acme/New-App", "other/thing", "acme/old"]
        );
        let filtered = filter_and_sort_repos(repos, Some(" ACME/ "));
        assert_eq!(
            filtered
                .iter()
                .map(|r| r.full_name.as_str())
                .collect::<Vec<_>>(),
            ["acme/New-App", "acme/old"]
        );
    }

    #[test]
    fn github_repo_parsing_tolerates_missing_fields() {
        let parsed = parse_github_repo(&json!({
            "full_name": "acme/app",
            "private": true,
            "description": "",
            "pushed_at": "2026-09-01T00:00:00Z",
        }))
        .unwrap();
        assert_eq!(parsed.clone_url, "https://github.com/acme/app.git");
        assert_eq!(parsed.default_branch, "main");
        assert!(parsed.private);
        assert_eq!(parsed.description, None);
        assert!(parsed.pushed_at > 0);
        assert!(parse_github_repo(&json!({"name": "x"})).is_none());
    }

    #[test]
    fn config_seed_pins_file_credentials_and_keeps_the_users_config() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user-config.toml");
        std::fs::write(
            &user,
            "model = \"gpt-6\"\n[mcp_servers.x]\ncommand = \"y\"\n",
        )
        .unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        seed_codex_config(&home, &user);
        let seeded = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(seeded.starts_with("cli_auth_credentials_store = \"file\"\n"));
        assert!(seeded.contains("[mcp_servers.x]"));
        assert!(seeded.parse::<toml::Table>().is_ok(), "{seeded}");
        // Kept afterwards (never clobbered).
        std::fs::write(home.join("config.toml"), "model = \"mine\"\n").unwrap();
        seed_codex_config(&home, &user);
        assert_eq!(
            std::fs::read_to_string(home.join("config.toml")).unwrap(),
            "model = \"mine\"\n"
        );
    }
}
