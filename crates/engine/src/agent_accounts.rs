//! AgentAccounts — the logins of every agent CLI on this device that has one
//! (feature-inventory §3.7 "Agent accounts"; port of halterio's
//! `agent-accounts.ts`).
//!
//! Grok, Devin, OpenCode, Pi and Hermes live in [`stores`] (credential
//! formats and detection), [`oauth`] (the sign-ins the engine drives itself)
//! and [`usage`] (their quota probes); each module documents per provider
//! what is supported and why. In short:
//!
//! | agent    | detect | switch | add account                    | usage |
//! |----------|--------|--------|--------------------------------|-------|
//! | Grok     | yes    | yes    | `grok login --device-auth`     | yes   |
//! | Devin    | yes    | yes    | ACP `authenticate` (loopback)  | yes   |
//! | OpenCode | yes    | yes    | ChatGPT loopback, Copilot code | yes   |
//! | Pi       | yes    | yes    | ChatGPT loopback               | yes   |
//! | Hermes   | yes    | no¹    | `hermes auth add` (device code) | yes  |
//!
//! ¹ Hermes keeps every account in its own credential pool and rotates
//! through it itself; halterio lists the pool and adds to it through Hermes'
//! own CLI, but never rewrites it.
//!
//! **Claude Code** and **Codex** keep each account in its own config home,
//! signed in by the CLI itself; Halterio never copies or refreshes their
//! logins (see [`claude_homes`], [`codex_homes`]), and runs on several of
//! them can go at once ([`run_accounts`], Q11). Codex's home holds
//! `auth.json`: a ChatGPT OAuth token set (identity inside the `id_token`
//! JWT) or a raw API key. The other original providers each store exactly
//! one live login:
//!
//! - **Cursor** — `~/.cursor/sdk/auth.json`: the Cursor SDK's credential store
//!   (`StoredSdkCredentials`) holding the named, expiring user API key its
//!   browser login mints. Deliberately SEPARATE from `cursor-agent login`'s
//!   whole-account session tokens, which halterio never reads.
//! - **Antigravity** — Google's CLI keeps one login, in the OS keyring (or
//!   its own file store) under names it does not document, plus the method
//!   in `antigravity-cli/settings.json`. Halterio never reads it: the login
//!   is listed from the method and the CLI's own answer (`agy models`),
//!   active and unswitchable. The standalone server that preceded the CLI
//!   kept a Keychain item (service `gemini`) or `antigravity-acp/acp_token.json`;
//!   for it the token's PRESENCE is the login.
//! - **Copilot** — the Copilot CLI keeps its token in the OS credential store
//!   (or, when there is none and the user agreed, a plain-text file) and names
//!   the signed-in user in `$COPILOT_HOME/config.json` (`lastLoggedInUser`,
//!   `loggedInUsers`). Halterio lists that user, active and unswitchable, and
//!   signs in through `copilot login --device-code`; it never reads the token.
//!
//! Slot mechanics (every agent but Claude Code, Codex and Hermes):
//!
//! 1. **Detect** the live login of each CLI and auto-snapshot it into a slot
//!    under `{data_dir}/agent-accounts/{harness}/{slotId}.json` — the current
//!    session is always backed up before any swap, and refreshed tokens stay
//!    current.
//! 2. **Swap** (`activate`): overwrite the CLI's credential store with a
//!    saved slot.
//! 3. **Add** (`start_login`…): drive a sign-in for a NEW account without
//!    touching the live one (unless it re-signs the live account in, or there
//!    is no live login) — the way each CLI signs in itself: the browser
//!    redirects to a loopback callback that finishes the login unattended.
//!    Claude runs `claude auth login` into the account's config home
//!    ([`claude_cli`]); Codex spawns `codex login` against a throwaway
//!    `CODEX_HOME`, polls until its loopback callback lands, and keeps that
//!    home as the account's ([`codex_homes`]); Antigravity
//!    runs its server's `authenticate`. A login run for ANOTHER device
//!    (`requester`) publishes its callback port to
//!    [`halterio_preview::login`], so the requester can forward its own
//!    loopback to it over the P2P link.
//!
//! Usage probes: all three providers expose the rate-limit view their own CLIs render
//! (`/usage` in Claude Code, `/status` in Codex; Cursor's key has no quota view,
//! so the probe exchanges it for a dashboard session and reads the
//! `GetCurrentPeriodUsage` call the Cursor app itself makes). Usage is
//! stale-while-revalidate: every list serves each account's last good probe
//! (persisted to `agent-accounts/usage-cache.json`, so it survives restarts)
//! with its fetch time; only `force_usage` hits the network, probing all
//! accounts concurrently. The UI paints from a plain list, then forces one to
//! update in place. A failed probe keeps the last good windows, records why
//! (shown instead of "Usage unavailable"), and backs off — honouring
//! `Retry-After` — before that account is probed again. Only 401/403 counts
//! as a rejected token.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use halterio_proto::{
    AgentAccount, AgentAccountWarning, AgentAccountsSnapshot, AgentAuthKind, AgentLoginMode,
    AgentLoginPoll, AgentLoginStart, AgentLoginStatus, AgentUsageWindow, HarnessId,
};

use crate::repos::home_dir;
use crate::{EngineError, new_id, now_ms};

/// What a relayed sign-in callback answered ([`AgentAccounts::relay_callback`]):
/// the device that caught the browser redirect answers the browser alike.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayedCallback {
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

mod claude_cli;
mod claude_homes;
mod claude_plan_token;
pub use claude_plan_token::PlanTokenSave;
mod codex_homes;
mod keyed_cli;
#[cfg(test)]
mod provider_tests;
mod run_accounts;
mod stores;
mod usage;

const CLAUDE_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
/// The Cursor dashboard's current-period usage RPC (Connect-style POST).
const CURSOR_CURRENT_PERIOD_USAGE: &str = "aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const CURSOR_DEFAULT_BACKEND: &str = "https://api2.cursor.sh";

/// A forced list re-probes an account only when its last attempt is older
/// than this — the page's paint-then-refresh pair and Refresh mashing must
/// not multiply provider calls (Anthropic's usage endpoint 429s eagerly).
const FORCED_MIN_INTERVAL: Duration = Duration::from_secs(30);
/// An abandoned login flow (dialog dismissed without Cancel) is reaped past this.
const FLOW_TTL: Duration = Duration::from_secs(15 * 60);
/// The loopback port of every ChatGPT browser sign-in (`codex login`,
/// OpenCode's, Pi's): fixed by the client registration, so they can't
/// overlap and a new one supersedes any holding it.
const OPENAI_LOOPBACK_PORT: u16 = 1455;
const HTTP_TIMEOUT: Duration = Duration::from_secs(8);

/// A failed identity lookup is retried no sooner than this — an offline
/// device must not call the profile endpoint on every list.
const IDENTITY_RETRY: Duration = Duration::from_secs(5 * 60);

/// A remembered identity lookup (see `Inner::identities`).
#[derive(Clone)]
enum IdentityLookup {
    Known(String, SlotProfile),
    Failed(Instant),
}

/// Filesystem knobs — env-resolved in production ([`AgentAccountsConfig::detect`]),
/// explicit in tests.
#[derive(Debug, Clone)]
pub struct AgentAccountsConfig {
    /// Engine data dir; slots live under `{data_dir}/agent-accounts/`.
    pub data_dir: PathBuf,
    /// Claude config dir (`$CLAUDE_CONFIG_DIR` or `~/.claude`) — holds `.credentials.json`.
    pub claude_config_dir: PathBuf,
    /// Claude identity file (`~/.claude.json`, or `$CLAUDE_CONFIG_DIR/.claude.json`).
    pub claude_config_file: PathBuf,
    /// The engine's own `$CLAUDE_CONFIG_DIR`, when set: the CLI is pointed at
    /// the device's own login with it, and with nothing when it is `None`
    /// (the CLI's default home). See [`claude_homes`].
    pub claude_config_env: Option<PathBuf>,
    /// Codex home (`$CODEX_HOME` or `~/.codex`) — holds `auth.json`.
    pub codex_home: PathBuf,
    /// The Cursor SDK's credential store (`~/.cursor/sdk/auth.json`): the
    /// named, expiring API key minted by its browser login. SEPARATE from
    /// `cursor-agent login`'s session tokens — deliberately never read.
    pub cursor_sdk_auth_file: PathBuf,
    /// macOS Keychain service holding Claude Code's credentials, or `None`
    /// to use `.credentials.json` only (tests — a temp config must never
    /// read or write the real login). See [`claude_keychain_service`].
    pub claude_keychain_service: Option<String>,
    /// Antigravity's `GEMINI_HOME` (`None`: unresolvable — no Antigravity row).
    pub antigravity_home: Option<PathBuf>,
    /// Whether Antigravity's Keychain token counts (macOS production); tests
    /// look at the temp token files only.
    pub antigravity_keychain: bool,
    /// Whether the login is read from the runtime a launch would use, so the
    /// CLI can answer for itself (production); tests read the temp server
    /// files only.
    pub antigravity_runtime: bool,
    /// Grok's `GROK_HOME` (default `~/.grok`) — holds `auth.json`.
    pub grok_home: PathBuf,
    /// Devin's `credentials.toml` (`$XDG_DATA_HOME/devin/`, default
    /// `~/.local/share/devin/`).
    pub devin_credentials_file: PathBuf,
    /// OpenCode's `auth.json` (`$XDG_DATA_HOME/opencode/`, default
    /// `~/.local/share/opencode/`).
    pub opencode_auth_file: PathBuf,
    /// Pi's agent dir (`$PI_CODING_AGENT_DIR`, default `~/.pi/agent`) —
    /// holds `auth.json`.
    pub pi_agent_dir: PathBuf,
    /// Hermes' `HERMES_HOME` (default `~/.hermes`) — holds `auth.json`.
    pub hermes_home: PathBuf,
    /// Copilot's `COPILOT_HOME` (default `~/.copilot`) — its `config.json`
    /// names the signed-in user.
    pub copilot_home: PathBuf,
}

impl AgentAccountsConfig {
    /// Production resolution: `CLAUDE_CONFIG_DIR` relocates both the Claude config
    /// json and the credentials file; `CODEX_HOME` relocates the Codex auth file.
    pub fn detect(data_dir: &Path) -> Self {
        let env_dir = |name: &str| {
            std::env::var_os(name)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };
        let claude_dir = env_dir("CLAUDE_CONFIG_DIR");
        let claude_config_file = match &claude_dir {
            Some(dir) => dir.join(".claude.json"),
            None => home_dir().join(".claude.json"),
        };
        // A Cloud device's logins are files the credential broker writes;
        // it never has (or prompts for) a keychain.
        let keychain = cfg!(target_os = "macos") && !crate::runner::is_cloud_platform();
        Self {
            data_dir: data_dir.to_path_buf(),
            claude_keychain_service: keychain
                .then(|| claude_keychain_service(claude_dir.as_deref())),
            claude_config_env: claude_dir.clone(),
            claude_config_dir: claude_dir.unwrap_or_else(|| home_dir().join(".claude")),
            claude_config_file,
            codex_home: env_dir("CODEX_HOME").unwrap_or_else(|| home_dir().join(".codex")),
            cursor_sdk_auth_file: home_dir().join(".cursor").join("sdk").join("auth.json"),
            antigravity_home: halterio_harness::acp::antigravity_home().ok(),
            antigravity_keychain: keychain
                && std::env::var_os("AGY_ACP_FORCE_FILE_STORAGE")
                    .is_none_or(|v| !matches!(v.to_str(), Some("1" | "true"))),
            antigravity_runtime: true,
            grok_home: stores::default_grok_home(),
            devin_credentials_file: stores::default_devin_credentials_file(),
            opencode_auth_file: stores::default_opencode_auth_file(),
            pi_agent_dir: stores::default_pi_agent_dir(),
            hermes_home: stores::default_hermes_home(),
            copilot_home: env_dir("COPILOT_HOME").unwrap_or_else(|| home_dir().join(".copilot")),
        }
    }

    /// Every provider pointed into `root` — never a real login or the
    /// Keychain. For tests. Claude's own login is the config home
    /// `root/claude`, as an engine with `$CLAUDE_CONFIG_DIR` set sees it.
    #[doc(hidden)]
    pub fn isolated(root: &Path) -> Self {
        Self {
            data_dir: root.join("data"),
            claude_config_dir: root.join("claude"),
            claude_config_file: root.join("claude").join(".claude.json"),
            claude_config_env: Some(root.join("claude")),
            codex_home: root.join("codex"),
            cursor_sdk_auth_file: root.join("cursor-sdk").join("auth.json"),
            claude_keychain_service: None,
            antigravity_home: Some(root.join("gemini")),
            antigravity_keychain: false,
            antigravity_runtime: false,
            grok_home: root.join("grok"),
            devin_credentials_file: root.join("devin").join("credentials.toml"),
            opencode_auth_file: root.join("opencode").join("auth.json"),
            pi_agent_dir: root.join("pi"),
            hermes_home: root.join("hermes"),
            copilot_home: root.join("copilot"),
        }
    }

    #[cfg(test)]
    fn claude_creds_file(&self) -> PathBuf {
        self.claude_config_dir.join(".credentials.json")
    }

    fn codex_auth_file(&self) -> PathBuf {
        self.codex_home.join("auth.json")
    }

    fn root_dir(&self) -> PathBuf {
        self.data_dir.join("agent-accounts")
    }

    /// [`Self::root_dir`], created (or tightened) owner-only — it holds slot
    /// files and every throwaway sign-in home.
    fn private_root(&self) -> std::io::Result<PathBuf> {
        let root = self.root_dir();
        private_dir(&root)?;
        Ok(root)
    }

    fn usage_cache_file(&self) -> PathBuf {
        self.root_dir().join("usage-cache.json")
    }
}

/// `dir` created (parents as needed) and itself made owner-only — 0700 on
/// Unix, an existing looser dir included. Sign-in homes hold whatever a CLI
/// writes there (fresh tokens, in modes the CLI picks), so the directory is
/// the boundary that keeps other local users out.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(err) => return Err(err),
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Claude Code's Keychain service name (2.1.x `CL()`): `Claude Code-credentials`,
/// suffixed with the first 8 hex of sha256(config dir) when `CLAUDE_CONFIG_DIR`
/// relocates the config — each config dir is its own login.
fn claude_keychain_service(config_dir: Option<&Path>) -> String {
    match config_dir {
        None => "Claude Code-credentials".to_string(),
        Some(dir) => {
            let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
            format!(
                "Claude Code-credentials-{}",
                &crate::repos::hex(&digest)[..8]
            )
        }
    }
}

// ── slot storage ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SlotProfile {
    email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    auth_kind: AgentAuthKind,
}

/// One saved login (`{slotId}.json`), same field surface as halterio's slot files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Slot {
    id: String,
    harness: HarnessId,
    /// The provider-side identity the slot is keyed by (account uuid/email).
    account_key: String,
    profile: SlotProfile,
    /// Claude: the `.credentials.json`/Keychain payload. Codex: `auth.json`.
    credentials: serde_json::Value,
    /// Claude only: `{oauthAccount, userID}` merged into `~/.claude.json` on swap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_config: Option<serde_json::Value>,
    saved_at: i64,
    /// First time this account was saved — the STABLE sort key, so switching the
    /// active account (which re-snapshots and bumps `saved_at`) never reorders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created_at: Option<i64>,
    /// Agents that keep one login PER model provider in one store (OpenCode,
    /// Pi, Hermes): the store key this slot's `credentials` entry lives
    /// under (`openai`, `anthropic`, …). Swapping rewrites that entry only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    store_key: Option<String>,
}

/// A live detection result (before it's persisted into a slot).
#[derive(Debug, Clone)]
struct Detected {
    account_key: String,
    profile: SlotProfile,
    /// `None` ⇒ we know a login exists but couldn't read the secret.
    credentials: Option<serde_json::Value>,
    claude_config: Option<serde_json::Value>,
    /// See [`Slot::store_key`].
    store_key: Option<String>,
    /// `false` when the store carries no identity (Devin's bare API key):
    /// the profile is a placeholder, and a snapshot keeps whatever identity
    /// a usage probe already wrote into the slot.
    identity_known: bool,
}

impl Detected {
    /// A login whose store names who it is — the common case.
    fn known(account_key: String, profile: SlotProfile, credentials: serde_json::Value) -> Self {
        Self {
            account_key,
            profile,
            credentials: Some(credentials),
            claude_config: None,
            store_key: None,
            identity_known: true,
        }
    }

    fn keyed(mut self, store_key: &str) -> Self {
        self.store_key = Some(store_key.to_string());
        self
    }
}

// ── login flows ─────────────────────────────────────────────────────────────

enum LoginFlow {
    /// A spawned login child polled to completion: `codex login` against a
    /// throwaway `CODEX_HOME`, the cursor shim's login mode minting into a
    /// throwaway store file, `grok login` against a throwaway `GROK_HOME`, or
    /// `hermes auth add` appending to Hermes' own pool.
    Spawned {
        harness: HarnessId,
        /// The login child; monitored (try_wait) + killable from cancel.
        child: Arc<Mutex<Option<halterio_harness::process::Child>>>,
        /// Throwaway dir, reclaimed on cancel/completion.
        home: PathBuf,
        /// What finishing looks like.
        completion: SpawnedCompletion,
        started_at: Instant,
        output: Arc<Mutex<String>>,
        /// `Some(code)` once the child exited (`None` code = killed by signal).
        exit: Arc<Mutex<Option<Option<i32>>>>,
        /// Finds the sign-in page in the child's output.
        scan_url: fn(&str) -> Option<String>,
        /// The device a remote login's callback is forwarded for.
        requester: Option<String>,
        /// A device-code sign-in: the child prints a one-time code the user
        /// enters on the page, and holds no loopback port.
        device_code: bool,
    },
    /// A sign-in watched by a task of its own — `claude auth login`,
    /// OpenCode's and Pi's own logins, Antigravity's
    /// and Devin's ACP `authenticate` — reporting the browser url and its
    /// outcome through `state`.
    Task {
        harness: HarnessId,
        started_at: Instant,
        state: Arc<Mutex<TaskLoginState>>,
        /// aborting drops the sign-in future, which kills its agent child.
        handle: tokio::task::JoinHandle<()>,
        /// A throwaway dir the sign-in writes into, reclaimed on cancel.
        home: Option<PathBuf>,
        /// A FIXED loopback port the sign-in holds (ChatGPT's 1455) — a new
        /// sign-in needing the same port supersedes this one.
        port: Option<u16>,
    },
}

/// How a [`LoginFlow::Spawned`] child signals success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpawnedCompletion {
    /// Its credential file appears under the throwaway home (`auth.json`);
    /// the child keeps running until then.
    CredentialFile,
    /// It exits 0 — the CLI saved the login into its own store (Hermes).
    ExitSuccess,
}

#[derive(Default)]
struct TaskLoginState {
    url: Option<String>,
    message: Option<String>,
    outcome: Option<Result<(), String>>,
    /// The device a remote login's callback is forwarded for.
    requester: Option<String>,
    /// The prompt of a CLI that takes a pasted code (`claude auth login`,
    /// Pi's ChatGPT login).
    paste: Option<claude_cli::CliPaste>,
    /// A device code the user types on the sign-in page.
    user_code: Option<String>,
}

impl LoginFlow {
    fn harness(&self) -> HarnessId {
        match self {
            LoginFlow::Spawned { harness, .. } | LoginFlow::Task { harness, .. } => *harness,
        }
    }

    fn started_at(&self) -> Instant {
        match self {
            LoginFlow::Spawned { started_at, .. } | LoginFlow::Task { started_at, .. } => {
                *started_at
            }
        }
    }
}

// ── service ─────────────────────────────────────────────────────────────────

/// One live usage probe: rate-limit windows plus the plan label the provider
/// reported alongside them (Codex's usage endpoint carries a live `plan_type`,
/// which supersedes the login-time JWT claim — plan changes show up here
/// without a re-login). Claude's usage endpoint has no plan field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageSnapshot {
    windows: Vec<AgentUsageWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan_label: Option<String>,
}

/// Why a usage probe produced no windows. Drives the backoff and the reason
/// the UI shows instead of a bare "Usage unavailable". Persisted with the
/// usage cache so a relaunch neither forgets a Retry-After nor the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum ProbeError {
    /// 401/403 — the token was rejected; the ONLY status worth a refresh.
    #[serde(rename_all = "camelCase")]
    Unauthorized { status: u16 },
    /// 429 — `retry_after_secs` from the `Retry-After` header when sent.
    #[serde(rename_all = "camelCase")]
    RateLimited { retry_after_secs: Option<u64> },
    /// Any other non-2xx: 5xx outages, a 404 from a moved endpoint, ….
    #[serde(rename_all = "camelCase")]
    Http {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    /// Never reached the provider (DNS/connect/TLS) or it didn't answer in time.
    Network { timeout: bool },
    /// A 2xx whose body didn't carry the windows we parse (schema drift).
    Schema,
    /// The slot holds nothing probeable.
    #[serde(rename_all = "camelCase")]
    NoCredentials { why: NoCredentials },
    /// The credentials name a server (issuer, API or portal url) outside the
    /// provider's known hosts: nothing was sent.
    UntrustedEndpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum NoCredentials {
    /// Codex API-key mode: no ChatGPT rate windows exist.
    ApiKey,
    /// The slot has no access token / key at all.
    Missing,
    /// Cursor's minted key is past its expiry.
    KeyExpired,
    /// A Claude home's access token expired; only its CLI renews it, the
    /// next time it runs there.
    Expired,
    /// The provider behind this login has no usage view halterio can read
    /// (a Hermes API key for some other vendor, Pi's Copilot session).
    Unsupported,
}

impl ProbeError {
    /// Short machine class for logs.
    fn class(&self) -> &'static str {
        match self {
            ProbeError::Unauthorized { .. } => "unauthorized",
            ProbeError::RateLimited { .. } => "rate-limited",
            ProbeError::Http { status, .. } if *status >= 500 => "server-error",
            ProbeError::Http { .. } => "http-error",
            ProbeError::Network { timeout: true } => "timeout",
            ProbeError::Network { .. } => "network",
            ProbeError::Schema => "schema",
            ProbeError::NoCredentials { .. } => "no-credentials",
            ProbeError::UntrustedEndpoint => "untrusted-endpoint",
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            ProbeError::Unauthorized { status } | ProbeError::Http { status, .. } => Some(*status),
            ProbeError::RateLimited { .. } => Some(429),
            _ => None,
        }
    }

    /// How long to leave the provider alone after this failure. A server-sent
    /// Retry-After wins (clamped so a bogus value can't stall usage for a
    /// day, nor a 0 turn into hammering).
    fn backoff(&self) -> Duration {
        const MIN: u64 = 30;
        match self {
            ProbeError::RateLimited { retry_after_secs } => {
                Duration::from_secs(retry_after_secs.unwrap_or(5 * 60).clamp(MIN, 60 * 60))
            }
            ProbeError::Http {
                status,
                retry_after_secs,
            } if *status >= 500 => {
                Duration::from_secs(retry_after_secs.unwrap_or(60).clamp(MIN, 30 * 60))
            }
            // 404/400…: the request itself is wrong — retrying soon won't help.
            ProbeError::Http { .. } | ProbeError::Schema => Duration::from_secs(15 * 60),
            ProbeError::Network { .. } => Duration::from_secs(MIN),
            // Lifted early when the slot's credentials change (re-login, the
            // CLI refreshing its token) — see `UsageEntry::probe_due`.
            ProbeError::Unauthorized { .. }
            | ProbeError::NoCredentials { .. }
            | ProbeError::UntrustedEndpoint => Duration::from_secs(10 * 60),
        }
    }
}

/// Per-account usage state, persisted to `agent-accounts/usage-cache.json`
/// so the first list after launch paints the last known windows instantly.
/// All times are epoch millis (they must survive a restart).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageEntry {
    /// The last SUCCESSFUL probe — kept through later failures (a 429 must
    /// not blank meters that were right a minute ago).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<UsageSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fetched_at: Option<i64>,
    /// The last probe's failure; cleared by the next success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ProbeError>,
    /// Last probe attempt, success or failure.
    #[serde(default)]
    checked_at: i64,
    /// No probe before this (Retry-After / backoff).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_at: Option<i64>,
    /// Fingerprint of the credentials the last failure was against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credentials: Option<String>,
}

impl UsageEntry {
    /// Whether a forced list should probe this account now.
    fn probe_due(&self, credentials: &str, now: i64) -> bool {
        if now - self.checked_at < FORCED_MIN_INTERVAL.as_millis() as i64 {
            return false;
        }
        match (self.retry_at, &self.error) {
            (Some(at), Some(error)) if now < at => {
                // A token rejection (or a credential-less slot) is about THAT
                // credential: new credentials deserve a probe right away. A
                // rate limit or outage is not, so it holds regardless.
                matches!(
                    error,
                    ProbeError::Unauthorized { .. }
                        | ProbeError::NoCredentials { .. }
                        | ProbeError::UntrustedEndpoint
                ) && self.credentials.as_deref() != Some(credentials)
            }
            _ => true,
        }
    }

    fn record(&mut self, result: Result<UsageSnapshot, ProbeError>, credentials: String, now: i64) {
        self.checked_at = now;
        match result {
            Ok(usage) => {
                self.usage = Some(usage);
                self.fetched_at = Some(now);
                self.error = None;
                self.retry_at = None;
                self.credentials = None;
            }
            Err(error) => {
                self.retry_at = Some(now + error.backoff().as_millis() as i64);
                self.error = Some(error);
                self.credentials = Some(credentials);
            }
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsageCacheFile {
    #[serde(default)]
    entries: HashMap<String, UsageEntry>,
}

/// Network knobs — the real provider endpoints in production, a local mock
/// in tests. `allow_slot_refresh = false` keeps a probe strictly read-only
/// (the live diagnosis harness must never rotate a real refresh token).
#[derive(Debug, Clone)]
struct ProbeEndpoints {
    claude_usage: String,
    claude_profile: String,
    codex_usage: String,
    /// Grok's billing view (`/v1/billing?format=credits`).
    grok_usage: String,
    /// GitHub's REST root (`/user`, `/copilot_internal/user`).
    github_api: String,
    /// The Nous portal (`/api/oauth/account`).
    nous_portal: String,
    allow_slot_refresh: bool,
    /// Test seam: admit `http://127.0.0.1` for credential-DEFINED endpoints
    /// (Grok issuer, Devin server, …) so mock servers can stand in. Always
    /// `false` in production — see [`stores::trusted_base`].
    allow_loopback_http: bool,
}

impl Default for ProbeEndpoints {
    fn default() -> Self {
        Self {
            claude_usage: CLAUDE_USAGE_URL.into(),
            claude_profile: CLAUDE_PROFILE_URL.into(),
            codex_usage: CODEX_USAGE_URL.into(),
            grok_usage: usage::GROK_USAGE_URL.into(),
            github_api: "https://api.github.com".into(),
            nous_portal: usage::NOUS_PORTAL.into(),
            allow_slot_refresh: true,
            allow_loopback_http: false,
        }
    }
}

struct Inner {
    config: AgentAccountsConfig,
    http: reqwest::Client,
    endpoints: ProbeEndpoints,
    /// Serializes operations that inspect and then mutate live credential
    /// stores and slots. Without this, a concurrent list can snapshot stale
    /// credentials over a freshly signed-in slot, or a switch can race a
    /// removal and cause the wrong live account to be signed out.
    ops: tokio::sync::Mutex<()>,
    flows: Mutex<HashMap<String, LoginFlow>>,
    /// `"{harness}:{accountKey}"` → usage state; mirrored to disk.
    usage: Mutex<HashMap<String, UsageEntry>>,
    /// Accounts with a usage probe in flight — overlapping forced lists (the
    /// page's paint-then-refresh, two open windows) share one probe.
    inflight_probes: Mutex<std::collections::HashSet<String>>,
    /// Slots with a token refresh in flight — a second refresh of the same
    /// (commonly single-use) refresh token would revoke the family.
    inflight_refreshes: Mutex<std::collections::HashSet<String>>,
    /// Callback ports of logins run for another device (see module docs).
    callback_routes: halterio_preview::login::CallbackRoutes,
    /// Who an opaque live token belongs to (Pi's Claude login, a Copilot
    /// token), by token fingerprint — one profile call per token, not per
    /// list; a failed lookup waits [`IDENTITY_RETRY`] before the next. See
    /// [`stores`].
    identities: Mutex<HashMap<String, IdentityLookup>>,
    /// Test seam: fixed CLI binaries per agent instead of PATH resolution.
    cli_overrides: Mutex<HashMap<HarnessId, PathBuf>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Releases single-flight markers on drop. RPC handlers are aborted when the
/// client cancels or disconnects, so a marker removed only after the await
/// would stay forever — and that account would never probe (or refresh)
/// again until restart.
struct InflightGuard<'a> {
    set: &'a Mutex<std::collections::HashSet<String>>,
    keys: Vec<String>,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        let mut set = lock(self.set);
        for key in &self.keys {
            set.remove(key);
        }
    }
}

#[derive(Clone)]
pub struct AgentAccounts {
    inner: Arc<Inner>,
}

impl AgentAccounts {
    pub fn new(config: AgentAccountsConfig) -> Self {
        Self::with_endpoints(config, ProbeEndpoints::default(), Default::default())
    }

    /// [`Self::new`], publishing remote logins' callback ports to `routes`
    /// (the engine's P2P service, which serves them to the requester).
    pub fn with_callback_routes(
        config: AgentAccountsConfig,
        routes: halterio_preview::login::CallbackRoutes,
    ) -> Self {
        Self::with_endpoints(config, ProbeEndpoints::default(), routes)
    }

    fn with_endpoints(
        config: AgentAccountsConfig,
        endpoints: ProbeEndpoints,
        callback_routes: halterio_preview::login::CallbackRoutes,
    ) -> Self {
        // Startup sweep: a previous process that crashed mid-login leaves
        // `.login-<uuid>` throwaway CODEX_HOME dirs — each may hold live OAuth
        // tokens — with no owner to clean them. Reclaim them at boot.
        let root = config.root_dir();
        // A root from an older build may be group/world-readable: tighten it.
        if root.is_dir()
            && let Err(err) = private_dir(&root)
        {
            tracing::warn!(error = %err, "could not make the agent-accounts dir private");
        }
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(".login-") {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        claude_homes::sweep_orphan_homes(&config);
        codex_homes::sweep_orphan_homes(&config);
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        // Last known usage from the previous run — a missing or torn file is
        // just a cold cache.
        let usage = std::fs::read_to_string(config.usage_cache_file())
            .ok()
            .and_then(|raw| serde_json::from_str::<UsageCacheFile>(&raw).ok())
            .map(|file| file.entries)
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                config,
                http,
                endpoints,
                ops: tokio::sync::Mutex::new(()),
                flows: Mutex::new(HashMap::new()),
                usage: Mutex::new(usage),
                inflight_probes: Mutex::new(std::collections::HashSet::new()),
                inflight_refreshes: Mutex::new(std::collections::HashSet::new()),
                callback_routes,
                identities: Mutex::new(HashMap::new()),
                cli_overrides: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Test seam: run `harness`'s sign-in with the CLI at `path` instead of
    /// the one PATH resolution finds.
    #[doc(hidden)]
    pub fn override_cli(&self, harness: HarnessId, path: impl Into<PathBuf>) {
        lock(&self.inner.cli_overrides).insert(harness, path.into());
    }

    /// The ACP harness for `harness`'s CLI, honouring [`Self::override_cli`].
    fn acp_harness(&self, harness: HarnessId) -> Option<halterio_harness::AcpHarness> {
        let acp = match harness {
            HarnessId::Grok => halterio_harness::AcpHarness::grok(),
            HarnessId::Devin => halterio_harness::AcpHarness::devin(),
            HarnessId::Hermes => halterio_harness::AcpHarness::hermes(),
            HarnessId::Antigravity => halterio_harness::AcpHarness::antigravity(),
            HarnessId::Copilot => halterio_harness::AcpHarness::copilot(),
            _ => return None,
        };
        Some(match lock(&self.inner.cli_overrides).get(&harness) {
            Some(path) => acp.with_executable(path.clone()),
            None => acp,
        })
    }

    // ── list ────────────────────────────────────────────────────────────────

    /// Detect the CLIs, auto-snapshot the live logins, and assemble the view.
    ///
    /// Usage is stale-while-revalidate: every list serves each account's last
    /// good probe (memory, seeded from disk) with its fetch time, so a plain
    /// list is offline-fast. `force_usage` additionally re-probes — all
    /// accounts concurrently — skipping any still inside a Retry-After /
    /// backoff window or probed in the last [`FORCED_MIN_INTERVAL`].
    pub async fn list(&self, force_usage: bool) -> Result<AgentAccountsSnapshot, EngineError> {
        let _ops = self.inner.ops.lock().await;
        self.list_locked(force_usage).await
    }

    /// Caller holds [`Inner::ops`].
    async fn list_locked(&self, force_usage: bool) -> Result<AgentAccountsSnapshot, EngineError> {
        let mut warnings: Vec<AgentAccountWarning> = Vec::new();
        // Per agent, the live logins' account keys — one for single-login
        // agents, one per model provider for OpenCode / Pi.
        let mut active_keys: HashMap<HarnessId, std::collections::HashSet<String>> = HashMap::new();
        // Live logins listed without a slot: credentials unreadable (Keychain
        // denied) or identity unresolvable (an opaque token whose profile
        // call failed). Active, never switchable.
        let mut unreadable: Vec<(HarnessId, Detected)> = Vec::new();
        let mut live = |harness: HarnessId, detected: &Detected| {
            active_keys
                .entry(harness)
                .or_default()
                .insert(detected.account_key.clone());
        };

        // Claude Code and Codex: one config home per account (see
        // `claude_homes`, `codex_homes`).
        let claude = self.claude_rows(force_usage, &mut warnings).await?;
        let codex = self.codex_rows(force_usage)?;
        if let Some(detected) = self.detect_cursor() {
            live(HarnessId::Cursor, &detected);
            self.snapshot_detected(HarnessId::Cursor, &detected)?;
            // The SDK's minted keys expire (90-day default) — an expired live
            // key fails every run with an auth error, so say so up front.
            if !self.cursor_live_usable() {
                warnings.push(AgentAccountWarning {
                    harness: HarnessId::Cursor,
                    message: "The connected Cursor login's API key has expired — connect again."
                        .into(),
                });
            }
        }
        let mut detected_more: Vec<(HarnessId, Detected)> = Vec::new();
        detected_more.extend(self.detect_grok().map(|d| (HarnessId::Grok, d)));
        detected_more.extend(self.detect_devin().map(|d| (HarnessId::Devin, d)));
        for harness in [HarnessId::Opencode, HarnessId::Pi] {
            let (resolved, unresolved) = self.detect_keyed(harness).await;
            detected_more.extend(resolved.into_iter().map(|d| (harness, d)));
            for detected in unresolved {
                live(harness, &detected);
                unreadable.push((harness, detected));
            }
        }
        for (harness, detected) in &detected_more {
            live(*harness, detected);
            self.snapshot_detected(*harness, detected)?;
        }
        if let Some(message) = stores::opencode_env_warning() {
            warnings.push(AgentAccountWarning {
                harness: HarnessId::Opencode,
                message,
            });
        }
        let antigravity = self.detect_antigravity().await;
        let copilot = detect_copilot_login(&self.inner.config.copilot_home);

        // Stable presentation order: provider, then slot creation order (never
        // active-first — switching must not reshuffle the cards). Hermes'
        // rows are its own credential pool, read live (never copied).
        let mut providers: Vec<(HarnessId, Vec<Slot>)> = vec![
            (
                HarnessId::ClaudeCode,
                claude.iter().map(|row| row.slot.clone()).collect(),
            ),
            (
                HarnessId::Codex,
                codex.iter().map(|row| row.slot.clone()).collect(),
            ),
        ];
        providers.extend(
            [
                HarnessId::Cursor,
                HarnessId::Grok,
                HarnessId::Devin,
                HarnessId::Opencode,
                HarnessId::Pi,
            ]
            .into_iter()
            .map(|harness| (harness, self.read_slots(harness))),
        );
        let (hermes, hermes_active) = self.hermes_slots();
        active_keys.insert(HarnessId::Hermes, hermes_active);
        providers.push((HarnessId::Hermes, hermes));
        // Home rows are told apart by home, not account.
        let home_row = |harness: HarnessId, slot: &Slot| match harness {
            HarnessId::ClaudeCode => claude.iter().find(|row| row.slot.id == slot.id),
            HarnessId::Codex => codex.iter().find(|row| row.slot.id == slot.id),
            _ => None,
        };
        let is_active = |harness: HarnessId, slot: &Slot| match harness {
            HarnessId::ClaudeCode | HarnessId::Codex => {
                home_row(harness, slot).is_some_and(|row| row.active)
            }
            _ => active_keys
                .get(&harness)
                .is_some_and(|keys| keys.contains(&slot.account_key)),
        };
        if force_usage {
            let targets: Vec<(HarnessId, &Slot, bool)> = providers
                .iter()
                .flat_map(|(harness, slots)| {
                    slots
                        .iter()
                        .map(move |slot| (*harness, slot, is_active(*harness, slot)))
                })
                // A signed-out home has nothing to probe.
                .filter(|(harness, slot, _)| {
                    home_row(*harness, slot).is_none() || !slot.credentials.is_null()
                })
                .collect();
            self.refresh_usage(&targets).await;
            // A probe can teach a slot who it is (Devin's key file names no
            // one): show that in this very list.
            for (harness, slots) in providers.iter_mut() {
                if *harness == HarnessId::Devin {
                    *slots = self.read_slots(*harness);
                }
            }
        }
        let now = now_ms();
        let usage = lock(&self.inner.usage).clone();
        let mut accounts: Vec<AgentAccount> = Vec::new();
        for (harness, slots) in &providers {
            let harness = *harness;
            for slot in slots {
                let active = is_active(harness, slot);
                let entry = usage.get(&usage_key(harness, &slot.account_key));
                let snapshot = entry.and_then(|entry| entry.usage.as_ref());
                let home = home_row(harness, slot);
                // A home without a login, or whose token the provider
                // refused, needs the CLI's sign-in again.
                let sign_in_needed = home.is_some_and(|row| {
                    !row.signed_in
                        || entry.is_some_and(|entry| {
                            matches!(entry.error, Some(ProbeError::Unauthorized { .. }))
                        })
                });
                accounts.push(AgentAccount {
                    id: slot.id.clone(),
                    harness,
                    email: Some(slot.profile.email.clone()),
                    // A live plan from the usage probe (Codex `plan_type`)
                    // supersedes the login-time snapshot; fall back to the
                    // snapshot when no probe has succeeded yet.
                    plan_label: snapshot
                        .and_then(|usage| usage.plan_label.clone())
                        .or_else(|| slot.profile.plan.clone()),
                    active,
                    usage_windows: snapshot
                        .map(|usage| usage.windows.clone())
                        .unwrap_or_default(),
                    usage_fetched_at: entry.and_then(|entry| entry.fetched_at),
                    usage_error: entry.and_then(|entry| {
                        usage_error_message(
                            harness,
                            slot.store_key.as_deref(),
                            active,
                            entry.error.as_ref()?,
                            entry,
                            now,
                        )
                    }),
                    display_name: slot.profile.display_name.clone(),
                    organization: slot.profile.organization.clone(),
                    auth_kind: Some(slot.profile.auth_kind),
                    // Hermes' pool is Hermes' to order (see module docs); a
                    // signed-out home has nothing to switch to.
                    switchable: harness != HarnessId::Hermes
                        && home.is_none_or(|row| row.signed_in),
                    saved_at: (harness != HarnessId::Hermes
                        && home.is_none_or(|row| !row.device_login))
                    .then_some(slot.saved_at),
                    provider: provider_group(harness, slot.store_key.as_deref()),
                    sign_in_needed,
                    device_login: home.is_some_and(|row| row.device_login),
                });
            }
            // A live login whose credentials we couldn't read has no slot — still
            // show it (active, but not re-activatable until the Keychain relents).
            for (_, u) in unreadable.iter().filter(|(h, _)| *h == harness) {
                if slots.iter().any(|s| s.account_key == u.account_key) {
                    continue;
                }
                accounts.push(AgentAccount {
                    id: slot_id_for(harness, &u.account_key),
                    harness,
                    email: Some(u.profile.email.clone()),
                    plan_label: u.profile.plan.clone(),
                    active: true,
                    usage_windows: Vec::new(),
                    usage_fetched_at: None,
                    usage_error: None,
                    display_name: u.profile.display_name.clone(),
                    organization: u.profile.organization.clone(),
                    auth_kind: Some(u.profile.auth_kind),
                    switchable: false,
                    saved_at: None,
                    provider: provider_group(harness, u.store_key.as_deref()),
                    sign_in_needed: false,
                    device_login: false,
                });
            }
        }
        // Antigravity keeps exactly one login whose token halterio never reads:
        // one active, unswitchable row, and no usage (it has no quota view).
        if let Some(login) = antigravity {
            accounts.push(login.account());
        }
        // Copilot's the same: one login, its token in the credential store.
        if let Some(login) = copilot {
            accounts.push(login.account());
        }
        Ok(AgentAccountsSnapshot {
            accounts,
            warnings,
            project_accounts: self.project_accounts(),
        })
    }

    // ── swap ────────────────────────────────────────────────────────────────

    /// Swap the CLI's live login to a saved slot. Detection runs first, so the
    /// CURRENT login is snapshotted into its slot before being overwritten (the
    /// claude-swap trick — a swap never strands the session it replaces).
    /// Claude Code only changes which config home its runs use: nothing is
    /// written to any login ([`claude_homes`]).
    ///
    /// Refused for Hermes (and by [`Self::forget`]): Hermes owns its
    /// credential pool and rotates through it itself — a running Hermes
    /// would write its own order back over any change — so halterio keeps it
    /// read-only (see [`stores`]).
    pub async fn activate(
        &self,
        harness: HarnessId,
        account_id: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if harness == HarnessId::Hermes {
            return Err(EngineError::Other(
                "Hermes picks from its own credential pool — halterio doesn't reorder it. Use \
                 `hermes auth` to manage it."
                    .into(),
            ));
        }
        let _ops = self.inner.ops.lock().await;
        if harness == HarnessId::ClaudeCode {
            self.activate_claude_home(account_id)?;
            return self.list_locked(false).await;
        }
        if harness == HarnessId::Codex {
            self.list_locked(false).await?;
            self.activate_codex_home(account_id)?;
            return self.list_locked(false).await;
        }
        self.list_locked(false).await?;
        let slot = self
            .read_slots(harness)
            .into_iter()
            .find(|s| s.id == account_id)
            .ok_or_else(|| {
                EngineError::Other(
                    "That saved login no longer exists — refresh and try again.".into(),
                )
            })?;
        match harness {
            HarnessId::Cursor => self.write_cursor_auth(&slot.credentials)?,
            HarnessId::Grok => {
                self.write_grok_entry(slot.store_key.as_deref(), &slot.credentials)?
            }
            HarnessId::Devin => self.write_devin_credentials(&slot.credentials)?,
            HarnessId::Opencode | HarnessId::Pi => {
                let key = slot.store_key.as_deref().ok_or_else(|| {
                    EngineError::Other("That saved login names no provider.".into())
                })?;
                self.write_keyed_entry(harness, key, Some(&slot.credentials))?;
            }
            other => {
                return Err(EngineError::Other(format!(
                    "agent accounts are not supported for {other:?}"
                )));
            }
        }
        self.list_locked(false).await
    }

    /// The live login's account key, from the identity alone (no secret read
    /// for Claude). `store_key` names the entry for agents that keep one
    /// login per model provider (OpenCode, Pi); an entry that is there but
    /// can't be identified has no key.
    async fn live_account_key(
        &self,
        harness: HarnessId,
        store_key: Option<&str>,
    ) -> Option<String> {
        match harness {
            HarnessId::Cursor => self.detect_cursor().map(|d| d.account_key),
            HarnessId::Grok => self.detect_grok().map(|d| d.account_key),
            HarnessId::Devin => self.detect_devin().map(|d| d.account_key),
            HarnessId::Opencode | HarnessId::Pi => self
                .detect_keyed_entry(harness, store_key?)
                .await
                .flatten()
                .map(|d| d.account_key),
            _ => None,
        }
    }

    /// Whether a per-provider agent has a live entry under `store_key` at
    /// all, identified or not — a live login halterio can't identify is still
    /// never replaced unasked.
    fn has_live_entry(&self, harness: HarnessId, store_key: Option<&str>) -> bool {
        match harness {
            HarnessId::Opencode | HarnessId::Pi => {
                store_key.is_none_or(|key| self.live_keyed_entry(harness, key).is_some())
            }
            _ => false,
        }
    }

    /// A fresh sign-in replaces the live login when it IS the live account
    /// (a re-login — otherwise the next list would snapshot the old, possibly
    /// revoked, live tokens straight back over the fresh slot) or when there
    /// is no live login at all (nothing to strand; "add" must mean "works").
    /// Any other live login stays untouched — switching remains explicit.
    async fn adopt_if_live(&self, slot: &Slot) -> Result<(), EngineError> {
        let store_key = slot.store_key.as_deref();
        let live = self.live_account_key(slot.harness, store_key).await;
        let usable = match slot.harness {
            HarnessId::Cursor => self.cursor_live_usable(),
            _ => live.is_some() || self.has_live_entry(slot.harness, store_key),
        };
        if usable && live.as_deref() != Some(slot.account_key.as_str()) {
            return Ok(());
        }
        match slot.harness {
            HarnessId::Cursor => self.write_cursor_auth(&slot.credentials)?,
            HarnessId::Grok => self.write_grok_entry(store_key, &slot.credentials)?,
            HarnessId::Devin => self.write_devin_credentials(&slot.credentials)?,
            HarnessId::Opencode | HarnessId::Pi => {
                if let Some(key) = store_key {
                    self.write_keyed_entry(slot.harness, key, Some(&slot.credentials))?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Sign the CLI's live login out, so removing its slot sticks.
    async fn sign_out(
        &self,
        harness: HarnessId,
        store_key: Option<&str>,
        expected_account_key: &str,
    ) -> Result<(), EngineError> {
        if self.live_account_key(harness, store_key).await.as_deref() != Some(expected_account_key)
        {
            return Err(EngineError::Other(
                "The live login changed while it was being removed — refresh and try again.".into(),
            ));
        }
        match harness {
            HarnessId::Cursor => remove_if_exists(&self.inner.config.cursor_sdk_auth_file)?,
            // Only this login's own entry goes: other issuers (Grok) and
            // other providers' logins and API keys (OpenCode, Pi) stay.
            HarnessId::Grok => {
                let map_key = self
                    .detect_grok()
                    .and_then(|d| d.store_key)
                    .ok_or_else(|| {
                        EngineError::Other("Couldn't find grok's live login to sign out.".into())
                    })?;
                self.remove_grok_entry(&map_key)?;
            }
            HarnessId::Devin => remove_if_exists(&self.inner.config.devin_credentials_file)?,
            HarnessId::Opencode | HarnessId::Pi => {
                let key = store_key
                    .ok_or_else(|| EngineError::Other("That login names no provider.".into()))?;
                self.write_keyed_entry(harness, key, None)?;
            }
            _ => {
                return Err(EngineError::Other(
                    "That's the live login — it can't be removed here.".into(),
                ));
            }
        }
        Ok(())
    }

    // ── forget ──────────────────────────────────────────────────────────────

    pub async fn forget(
        &self,
        harness: HarnessId,
        account_id: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        // Reject anything that isn't a slot id (16 lowercase hex) BEFORE touching
        // the filesystem: `account_id` is a raw RPC string that becomes a path,
        // so a crafted id (`../../…`) must never reach `remove_file`.
        if account_id.len() != 16
            || !account_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(EngineError::Other("Unknown account.".into()));
        }
        if harness == HarnessId::Copilot {
            return Err(EngineError::Other(
                "Copilot keeps this login itself — sign out with `copilot logout`.".into(),
            ));
        }
        if harness == HarnessId::Hermes {
            // Hermes' rows are its own pool, not halterio slots.
            return Err(EngineError::Other(
                "Hermes keeps this login in its own credential pool — remove it with \
                 `hermes auth remove`."
                    .into(),
            ));
        }
        let _ops = self.inner.ops.lock().await;
        if harness == HarnessId::ClaudeCode {
            self.forget_claude_home(account_id)?;
            self.unpin_account(harness, account_id);
            return self.list_locked(false).await;
        }
        if harness == HarnessId::Codex {
            self.list_locked(false).await?;
            self.forget_codex_home(account_id)?;
            if account_id != claude_homes::DEFAULT_HOME_ID {
                self.unpin_account(harness, account_id);
            }
            return self.list_locked(false).await;
        }
        let snapshot = self.list_locked(false).await?;
        let row = snapshot
            .accounts
            .iter()
            .find(|a| a.harness == harness && a.id == account_id);
        // Per-provider agents (OpenCode, Pi): the store entry this row is.
        let store_key = row.and_then(|a| a.provider.clone());
        if row.is_some_and(|a| a.active) {
            // Removing the live login signs the CLI out — dropping only the
            // slot would re-detect (and re-snapshot) it on the next list, and
            // the only account must stay removable.
            let expected = self
                .live_account_key(harness, store_key.as_deref())
                .await
                .ok_or_else(|| {
                    EngineError::Other(
                    "The live login changed while it was being removed — refresh and try again."
                        .into(),
                )
                })?;
            if slot_id_for(harness, &expected) != account_id {
                return Err(EngineError::Other(
                    "The live login changed while it was being removed — refresh and try again."
                        .into(),
                ));
            }
            self.sign_out(harness, store_key.as_deref(), &expected)
                .await?;
        }
        let file = self.slots_dir(harness)?.join(format!("{account_id}.json"));
        if file.exists() {
            std::fs::remove_file(&file)?;
        }
        self.list_locked(false).await
    }

    // ── add-account OAuth flows ─────────────────────────────────────────────

    pub async fn start_login(&self, harness: HarnessId) -> Result<AgentLoginStart, EngineError> {
        self.start_login_for(harness, None).await
    }

    /// [`Self::start_login`] on behalf of `requester` — another device, whose
    /// browser finishes the sign-in. The login's loopback callback port is
    /// published for that device alone, for as long as the login runs.
    pub async fn start_login_for(
        &self,
        harness: HarnessId,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.start_login_with(harness, None, requester).await
    }

    /// [`Self::start_login_for`] for one model provider of an agent that
    /// keeps a login per provider (`provider`: OpenCode's `openai` /
    /// `github-copilot`, Pi's `openai-codex`, Hermes' `openai-codex` /
    /// `nous`); `None` picks the agent's default.
    pub async fn start_login_with(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.start_account_login(harness, provider, None, requester)
            .await
    }

    /// [`Self::start_login_with`], signing in again the account row
    /// `account_id` names instead of adding one. Claude Code signs a row in
    /// again into its own config home; Codex keeps a finished sign-in by
    /// who it is ([`codex_homes`]), so its rows sign in like an add. `None`
    /// adds an account.
    pub async fn start_account_login(
        &self,
        harness: HarnessId,
        provider: Option<&str>,
        account_id: Option<&str>,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        let account_id = account_id.filter(|id| !id.is_empty());
        if account_id.is_some() && !matches!(harness, HarnessId::ClaudeCode | HarnessId::Codex) {
            return Err(EngineError::Other(
                "Only Claude Code and Codex accounts sign in again in place.".into(),
            ));
        }
        self.sweep_flows();
        let provider = provider.filter(|p| !p.is_empty());
        let mut start = match harness {
            HarnessId::ClaudeCode => {
                // A new start supersedes any earlier Claude flow and its
                // loopback listener (the others reap the same way).
                self.reap_spawned_flows(HarnessId::ClaudeCode);
                self.start_claude_cli_login(account_id).await?
            }
            HarnessId::Codex => self.start_codex_login(requester).await?,
            HarnessId::Cursor => self.start_cursor_login().await?,
            HarnessId::Antigravity => self.start_antigravity_login(requester),
            HarnessId::Copilot => self.start_copilot_login().await?,
            HarnessId::Grok => self.start_grok_login(requester).await?,
            HarnessId::Devin => self.start_devin_login(requester)?,
            HarnessId::Opencode | HarnessId::Pi => {
                self.start_keyed_cli_login(harness, provider, requester)
                    .await?
            }
            HarnessId::Hermes => {
                let provider = provider.unwrap_or("openai-codex");
                if !stores::HERMES_LOGINS.contains(&provider) {
                    return Err(stores::unsupported_login(harness, provider));
                }
                self.start_hermes_login(provider).await?
            }
            other => {
                return Err(EngineError::Other(format!(
                    "agent logins are not supported for {other:?}"
                )));
            }
        };
        if start.callback_port.is_none() {
            start.callback_port = loopback_port(&start.url);
        }
        if let (Some(requester), Some(port)) = (requester, start.callback_port) {
            self.inner
                .callback_routes
                .register(&start.login_id, port, requester, FLOW_TTL);
        }
        Ok(start)
    }

    /// Supersede — and reap — any pending spawned flow for `harness` (codex:
    /// `codex login` binds a fixed loopback OAuth port, so a lingering flow
    /// makes every retry exit on EADDRINUSE; cursor: one flow is simply the
    /// sane state).
    fn reap_spawned_flows(&self, harness: HarnessId) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| {
                matches!(
                    f,
                    LoginFlow::Spawned { harness: h, .. } | LoginFlow::Task { harness: h, .. }
                        if *h == harness
                )
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    /// Cancel every pending flow holding the fixed loopback `port` — the
    /// ChatGPT sign-ins (codex's, OpenCode's, Pi's) all need 1455, and a
    /// lingering one makes every retry fail to bind.
    fn reap_port_flows(&self, port: u16) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| match f {
                LoginFlow::Task { port: Some(p), .. } => *p == port,
                LoginFlow::Spawned {
                    harness: HarnessId::Codex,
                    device_code: false,
                    ..
                } => port == OPENAI_LOOPBACK_PORT,
                _ => false,
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    /// Spawn a CLI login child, register it as a [`LoginFlow::Spawned`], and
    /// wait briefly for the sign-in page it prints (and, for a `device_code`
    /// sign-in, the code that goes with it). `home` is the flow's throwaway
    /// dir — reclaimed on any failure here, and on cancel/finish.
    #[allow(clippy::too_many_arguments)]
    async fn spawn_login_child(
        &self,
        login_id: String,
        harness: HarnessId,
        mut command: halterio_harness::process::Command,
        home: PathBuf,
        completion: SpawnedCompletion,
        scan_url: fn(&str) -> Option<String>,
        requester: Option<&str>,
        device_code: bool,
    ) -> Result<AgentLoginStart, EngineError> {
        command
            .stdin(halterio_harness::process::Stdio::null())
            .stdout(halterio_harness::process::Stdio::piped())
            .stderr(halterio_harness::process::Stdio::piped());
        let child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&home);
                let cli = stores::cli_name(harness);
                return Err(EngineError::Other(
                    if err.kind() == std::io::ErrorKind::NotFound {
                        format!("The `{cli}` CLI was not found on this device — install it first.")
                    } else {
                        format!("Could not start the {cli} sign-in: {err}")
                    },
                ));
            }
        };
        let (child, output, exit) = wire_login_child(child);
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Spawned {
                harness,
                child,
                home,
                completion,
                started_at: Instant::now(),
                output: output.clone(),
                exit: exit.clone(),
                scan_url,
                requester: requester.map(str::to_string),
                device_code,
            },
        );
        let (url, user_code) = await_login_page(&output, &exit, scan_url, device_code).await;
        Ok(AgentLoginStart {
            login_id,
            url,
            mode: AgentLoginMode::Browser,
            callback_port: None,
            paste_url: None,
            user_code,
        })
    }

    /// `codex login` into a throwaway `CODEX_HOME`. Started from another
    /// device (`requester`: a paired computer, the phone, a Cloud computer's
    /// or WSL distro's controller) it runs `codex login --device-auth`
    /// instead: the browser is elsewhere, and a device code needs no
    /// forwarded port — the user opens the page in any browser and types the
    /// code (docs/design/agent-sign-in.md §3.2). Halterio only shows the
    /// page and the code; the CLI signs itself in.
    async fn start_codex_login(
        &self,
        requester: Option<&str>,
    ) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Codex);
        let device_auth = requester.is_some();
        if !device_auth {
            // `codex login` binds the same fixed port as the ChatGPT sign-ins.
            self.reap_port_flows(OPENAI_LOOPBACK_PORT);
        }
        let login_id = new_id();
        // A throwaway CODEX_HOME isolates the new login completely — the live
        // ~/.codex session is never touched until the user explicitly switches.
        let home = self.login_home(&login_id)?;
        // Resolve through the harness itself (`CODEX_EXECUTABLE`, PATH, the
        // login-shell snapshot, install dirs — the Windows npm payload
        // included) and compose the same child PATH a chat run gets, so
        // account login never diverges from what the harness can launch.
        let mut command = match halterio_harness::codex::login_command(&home) {
            Ok(command) => command,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&home);
                return Err(EngineError::Other(match err {
                    halterio_harness::HarnessError::NotInstalled(hint) => {
                        format!(
                            "The `codex` CLI was not found on this device — install it first. ({hint})"
                        )
                    }
                    other => format!("Could not resolve the codex CLI for login: {other}"),
                }));
            }
        };
        if device_auth {
            command.arg("--device-auth");
        }
        command
            .stdin(halterio_harness::process::Stdio::null())
            .stdout(halterio_harness::process::Stdio::piped())
            .stderr(halterio_harness::process::Stdio::piped());
        // The CLI opens the authorization tab itself (via the `webbrowser`
        // crate) AND the app opens the page when this start reply lands —
        // users got TWO identical auth.openai.com tabs. `webbrowser` prefers
        // $BROWSER over xdg-open, so a no-op script there keeps the CLI's
        // open quiet; a failed open is advisory to `codex login` (it prints
        // the URL and keeps serving the loopback callback either way).
        #[cfg(unix)]
        if let Some(noop_browser) = ensure_noop_browser(&self.inner.config.root_dir()) {
            command.env("BROWSER", noop_browser);
        }
        // codex prints the authorize URL (to stderr as of 0.142 — scan both
        // streams); grab it so the app can open the single authorization tab
        // (the CLI's own browser-open is suppressed via BROWSER above). With
        // `--device-auth` it prints `https://auth.openai.com/codex/device` and
        // the code (to stdout as of 0.167).
        self.spawn_login_child(
            login_id,
            HarnessId::Codex,
            command,
            home,
            SpawnedCompletion::CredentialFile,
            scan_openai_url,
            requester,
            device_auth,
        )
        .await
    }

    /// Antigravity: its ACP server's own Google sign-in. The start replies at
    /// once — a first sign-in may download a large server — and polls carry
    /// the browser url once the server prints it. A server that already holds
    /// a valid token answers `authenticate` without any browser at all, which
    /// is success: the poll reports done and the list shows the login.
    fn start_antigravity_login(&self, requester: Option<&str>) -> AgentLoginStart {
        self.reap_spawned_flows(HarnessId::Antigravity);
        let login_id = new_id();
        let state = Arc::new(Mutex::new(TaskLoginState {
            requester: requester.map(str::to_string),
            ..Default::default()
        }));
        #[cfg(unix)]
        let browser = {
            self.inner
                .config
                .private_root()
                .ok()
                .and_then(|root| ensure_noop_browser(&root))
        };
        #[cfg(not(unix))]
        let browser = None;
        let config = self.inner.config.clone();
        let task_state = state.clone();
        let handle = tokio::spawn(async move {
            let progress_state = task_state.clone();
            let mut outcome = halterio_harness::AcpHarness::antigravity()
                .sign_in(browser, move |progress| match progress {
                    halterio_harness::acp::SignInProgress::OpenBrowser(url) => {
                        lock(&progress_state).url = Some(url);
                    }
                })
                .await
                .map_err(|e| e.to_string());
            // A success the list can't show would drop the user back at
            // "Connect" with no word why — say where the login went missing.
            if outcome.is_ok()
                && let Some(home) = &config.antigravity_home
                && detect_live_antigravity(&config).await.is_none()
            {
                outcome = Err(format!(
                    "Antigravity reported a successful sign-in, but it still asks to sign in \
                     (settings in {}).",
                    home.display()
                ));
            }
            lock(&task_state).outcome = Some(outcome);
        });
        lock(&self.inner.flows).insert(
            login_id.clone(),
            LoginFlow::Task {
                harness: HarnessId::Antigravity,
                started_at: Instant::now(),
                state,
                handle,
                home: None,
                port: None,
            },
        );
        AgentLoginStart {
            login_id,
            url: String::new(),
            mode: AgentLoginMode::Browser,
            callback_port: None,
            paste_url: None,
            user_code: None,
        }
    }

    /// Cursor: the SDK's own PKCE browser flow, driven through the halterio shim
    /// in login mode. The minted key lands in a throwaway store file (never
    /// the live `~/.cursor/sdk/auth.json`), then snapshots into a slot on
    /// poll — mirroring codex's throwaway `CODEX_HOME`.
    async fn start_cursor_login(&self) -> Result<AgentLoginStart, EngineError> {
        self.reap_spawned_flows(HarnessId::Cursor);
        let login_id = new_id();
        let home = self.login_home(&login_id)?;
        let cmd = halterio_harness::cursor::login_command(&home.join("auth.json"))
            .await
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&home);
                EngineError::Other(format!("Could not start the Cursor login: {e}"))
            })?;
        self.spawn_login_child(
            login_id,
            HarnessId::Cursor,
            cmd,
            home,
            SpawnedCompletion::CredentialFile,
            scan_cursor_url,
            None,
            false,
        )
        .await
    }

    /// Exchange the pasted `code#state` for tokens and save the account as a
    /// slot (see [`Self::adopt_if_live`] for when it also becomes live).
    /// Finish a sign-in with the code its page showed: Claude Code's
    /// `claude auth login` takes it at its own prompt.
    pub async fn complete_login(
        &self,
        login_id: &str,
        code: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        let harness = lock(&self.inner.flows)
            .get(login_id)
            .map(LoginFlow::harness);
        match self.paste_cli_code(login_id, code).await {
            Some(result) => result?,
            None => {
                return Err(EngineError::Other(
                    "This sign-in attempt expired — start again.".into(),
                ));
            }
        }
        if let Some(harness) = harness {
            crate::model_discovery::credentials_changed(harness);
        }
        self.list(false).await
    }

    pub async fn poll_login(&self, login_id: &str) -> Result<AgentLoginPoll, EngineError> {
        let harness = lock(&self.inner.flows)
            .get(login_id)
            .map(LoginFlow::harness);
        let poll = self.poll_flow(login_id).await?;
        if let Some(harness) = harness
            && poll.status == AgentLoginStatus::Done
        {
            crate::model_discovery::credentials_changed(harness);
        }
        Ok(poll)
    }

    async fn poll_flow(&self, login_id: &str) -> Result<AgentLoginPoll, EngineError> {
        self.sweep_flows();
        if let Some(poll) = self.poll_task_login(login_id) {
            return Ok(poll);
        }
        let (harness, home, completion, exit, output, scan_url, requester, device_code) =
            match lock(&self.inner.flows).get(login_id) {
                None => {
                    return Err(EngineError::Other(
                        "This sign-in attempt expired — start again.".into(),
                    ));
                }
                Some(LoginFlow::Task { .. }) => unreachable!("task logins poll above"),
                Some(LoginFlow::Spawned {
                    harness,
                    home,
                    completion,
                    exit,
                    output,
                    scan_url,
                    requester,
                    device_code,
                    ..
                }) => (
                    *harness,
                    home.clone(),
                    *completion,
                    exit.clone(),
                    output.clone(),
                    *scan_url,
                    requester.clone(),
                    *device_code,
                ),
            };
        let exited = *lock(&exit);
        let detected = match completion {
            SpawnedCompletion::CredentialFile => {
                read_json(&home.join("auth.json")).and_then(|auth| match harness {
                    HarnessId::Codex => parse_codex_auth(auth),
                    HarnessId::Cursor => parse_cursor_auth(auth),
                    HarnessId::Grok => stores::parse_grok_auth(auth),
                    _ => None,
                })
            }
            SpawnedCompletion::ExitSuccess => None,
        };
        if let Some(detected) = detected {
            let _ops = self.inner.ops.lock().await;
            if harness == HarnessId::Codex {
                // The CLI's home becomes the account's own (moved, never
                // copied), or the device's own login when it is that account.
                self.record_codex_sign_in(&home, &detected)?;
                self.cancel_login(login_id);
                return Ok(AgentLoginPoll {
                    status: AgentLoginStatus::Done,
                    message: None,
                    url: None,
                    callback_port: None,
                    user_code: None,
                });
            }
            self.snapshot_detected(harness, &detected)?;
            // "Connect" semantics: with no (usable) live login, or a re-login
            // of the live account, the fresh login becomes the live one.
            let id = slot_id_for(harness, &detected.account_key);
            if let Some(slot) = self.read_slots(harness).into_iter().find(|s| s.id == id) {
                self.adopt_if_live(&slot).await?;
            }
            self.cancel_login(login_id);
            return Ok(AgentLoginPoll {
                status: AgentLoginStatus::Done,
                message: None,
                url: None,
                callback_port: None,
                user_code: None,
            });
        }
        if completion == SpawnedCompletion::ExitSuccess && exited == Some(Some(0)) {
            self.cancel_login(login_id);
            return Ok(AgentLoginPoll {
                status: AgentLoginStatus::Done,
                message: None,
                url: None,
                callback_port: None,
                user_code: None,
            });
        }
        if let Some(code) = exited {
            self.cancel_login(login_id);
            let message = if code == Some(0) {
                "The sign-in finished without credentials.".to_string()
            } else {
                let output = lock(&output);
                // The cursor shim reports failures as a JSONL fatal frame;
                // the CLIs print plain text. Surface the human part.
                scan_shim_fatal(&output)
                    .or_else(|| {
                        (harness == HarnessId::Codex && device_code)
                            .then(|| codex_device_auth_failure(&output))
                            .flatten()
                    })
                    .unwrap_or_else(|| {
                        strip_ansi(&output)
                            .trim()
                            .lines()
                            .last()
                            .unwrap_or("sign-in failed")
                            .to_string()
                    })
            };
            // A CLI's last words can carry an authorize url, a device code or
            // worse — never hand them to the UI (or a log) raw.
            return Ok(AgentLoginPoll {
                status: AgentLoginStatus::Error,
                message: Some(halterio_harness::redact::redact_output(&message)),
                url: None,
                callback_port: None,
                user_code: None,
            });
        }
        // Still waiting: re-report the sign-in page (a page printed after
        // the start's short wait only reaches the app here) and any device
        // code the user has to type in.
        let (url, user_code) = {
            let output = lock(&output);
            // Only the device-code sign-ins print a code; a loopback login's
            // output (codex's authorize url) is never scanned for one.
            let code = device_code.then(|| scan_device_code(&output)).flatten();
            (scan_url(&output), code)
        };
        let callback_port = url.as_deref().and_then(loopback_port);
        if let (Some(requester), Some(port)) = (&requester, callback_port)
            && !self.inner.callback_routes.is_registered(login_id)
        {
            self.inner
                .callback_routes
                .register(login_id, port, requester, FLOW_TTL);
        }
        Ok(AgentLoginPoll {
            status: AgentLoginStatus::Pending,
            // For apps that predate `userCode`.
            message: user_code
                .as_ref()
                .map(|code| format!("Enter the code {code} when asked.")),
            url,
            callback_port,
            user_code,
        })
    }

    /// Poll an engine-driven sign-in; `None` when `login_id` isn't one. A
    /// page first learned here (Antigravity's) publishes its callback port
    /// for a remote requester before the poll hands the url out.
    fn poll_task_login(&self, login_id: &str) -> Option<AgentLoginPoll> {
        let state = match lock(&self.inner.flows).get(login_id) {
            Some(LoginFlow::Task { state, .. }) => state.clone(),
            _ => return None,
        };
        let poll = {
            let state = lock(&state);
            match &state.outcome {
                None => {
                    let callback_port = state.url.as_deref().and_then(loopback_port);
                    if let (Some(requester), Some(port)) = (&state.requester, callback_port)
                        && !self.inner.callback_routes.is_registered(login_id)
                    {
                        self.inner
                            .callback_routes
                            .register(login_id, port, requester, FLOW_TTL);
                    }
                    return Some(AgentLoginPoll {
                        status: AgentLoginStatus::Pending,
                        message: state.message.clone(),
                        url: state.url.clone(),
                        callback_port,
                        user_code: state.user_code.clone(),
                    });
                }
                Some(Ok(())) => AgentLoginPoll {
                    status: AgentLoginStatus::Done,
                    message: None,
                    url: None,
                    callback_port: None,
                    user_code: None,
                },
                Some(Err(message)) => AgentLoginPoll {
                    status: AgentLoginStatus::Error,
                    message: Some(halterio_harness::redact::redact_output(message)),
                    url: None,
                    callback_port: None,
                    user_code: None,
                },
            }
        };
        self.remove_flow(login_id);
        Some(poll)
    }

    /// Replay a sign-in's browser callback that another device caught on its
    /// own loopback (the phone, which can't pipe the connection): one GET of
    /// `path` to the port this login registered for `requester` — only a
    /// live login that device started, only that port, only a plain path.
    /// The CLI (or engine) listening there finishes the login as if the
    /// browser had landed on this computer.
    pub async fn relay_callback(
        &self,
        login_id: &str,
        requester: &str,
        path: &str,
    ) -> Result<RelayedCallback, EngineError> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let port = self
            .inner
            .callback_routes
            .port_for(login_id, requester)
            .map_err(|e| EngineError::Other(e.to_string()))?;
        if !path.starts_with('/')
            || path.len() > 8 * 1024
            || path.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(EngineError::Other("not a sign-in callback path".into()));
        }
        let connect = async {
            match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await {
                Ok(socket) => Ok(socket),
                Err(v4) => tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port))
                    .await
                    .map_err(|_| v4),
            }
        };
        let exchange = async {
            let mut socket = connect.await?;
            let request = format!(
                "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(request.as_bytes()).await?;
            let mut response = Vec::new();
            let mut buf = [0u8; 4096];
            while response.len() < 64 * 1024 {
                let read = socket.read(&mut buf).await?;
                if read == 0 {
                    break;
                }
                response.extend_from_slice(&buf[..read]);
                if response.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Ok::<_, std::io::Error>(response)
        };
        let response = tokio::time::timeout(Duration::from_secs(20), exchange)
            .await
            .map_err(|_| EngineError::Other("the sign-in didn't answer its callback".into()))?
            .map_err(|e| EngineError::Other(format!("couldn't reach the sign-in: {e}")))?;
        let head = String::from_utf8_lossy(&response);
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        let location = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("location")
                .then(|| value.trim().to_owned())
        });
        Ok(RelayedCallback { status, location })
    }

    /// Drop a flow's bookkeeping, and with it any callback route it published.
    fn remove_flow(&self, login_id: &str) -> Option<LoginFlow> {
        self.inner.callback_routes.remove(login_id);
        lock(&self.inner.flows).remove(login_id)
    }

    /// Drop a flow: kill a pending login child (`codex login` holds the fixed
    /// loopback OAuth port; the cursor shim polls Cursor's backend) and
    /// reclaim its throwaway home dir. Idempotent.
    pub fn cancel_login(&self, login_id: &str) {
        let flow = self.remove_flow(login_id);
        match flow {
            Some(LoginFlow::Spawned { child, home, .. }) => {
                if let Some(c) = lock(&child).as_mut() {
                    let _ = c.start_kill();
                }
                let _ = std::fs::remove_dir_all(&home);
            }
            Some(LoginFlow::Task { handle, home, .. }) => {
                handle.abort();
                if let Some(home) = home {
                    let _ = std::fs::remove_dir_all(&home);
                }
            }
            _ => {}
        }
    }

    /// Engine shutdown: kill any in-flight login child so an orphan `codex login`
    /// can't survive the restart and brick the next attempt.
    pub fn shutdown(&self) {
        let ids: Vec<String> = lock(&self.inner.flows).keys().cloned().collect();
        for id in ids {
            self.cancel_login(&id);
        }
    }

    /// Lazy TTL sweep (halterio uses a background fiber; native reaps on the next
    /// accounts call — same bound, no standing task).
    fn sweep_flows(&self) {
        let stale: Vec<String> = lock(&self.inner.flows)
            .iter()
            .filter(|(_, f)| f.started_at().elapsed() > FLOW_TTL)
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.cancel_login(&id);
        }
    }

    // ── detection ───────────────────────────────────────────────────────────

    async fn detect_antigravity(&self) -> Option<AntigravityLogin> {
        detect_live_antigravity(&self.inner.config).await
    }

    fn detect_cursor(&self) -> Option<Detected> {
        read_json(&self.inner.config.cursor_sdk_auth_file).and_then(parse_cursor_auth)
    }

    /// A live cursor login that runs can actually use: present, parseable,
    /// and not past the minted key's expiry.
    fn cursor_live_usable(&self) -> bool {
        read_json(&self.inner.config.cursor_sdk_auth_file)
            .is_some_and(|auth| cursor_key_usable(&auth))
    }

    fn write_cursor_auth(&self, credentials: &serde_json::Value) -> Result<(), EngineError> {
        let file = &self.inner.config.cursor_sdk_auth_file;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(credentials)
            .map_err(|e| EngineError::Other(format!("serialize cursor auth: {e}")))?;
        write_file_atomic(file, json.as_bytes(), true)
    }

    /// Persist a detected login into its slot (refreshing stored tokens).
    fn snapshot_detected(&self, harness: HarnessId, d: &Detected) -> Result<(), EngineError> {
        let Some(credentials) = &d.credentials else {
            return Ok(());
        };
        let id = slot_id_for(harness, &d.account_key);
        // A store without identity (Devin's bare key) must not overwrite the
        // identity a usage probe already wrote into the slot.
        let profile = match d.identity_known {
            true => d.profile.clone(),
            false => self
                .read_slot(harness, &id)
                .map(|existing| existing.profile)
                .unwrap_or_else(|| d.profile.clone()),
        };
        self.write_slot(&Slot {
            id,
            harness,
            account_key: d.account_key.clone(),
            profile,
            credentials: credentials.clone(),
            claude_config: d.claude_config.clone(),
            saved_at: now_ms(),
            created_at: None,
            store_key: d.store_key.clone(),
        })
    }

    /// One saved slot by id (`None` when missing or unparseable).
    fn read_slot(&self, harness: HarnessId, id: &str) -> Option<Slot> {
        let file = self.slots_dir(harness).ok()?.join(format!("{id}.json"));
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
    }

    // ── slot files ──────────────────────────────────────────────────────────

    fn slots_dir(&self, harness: HarnessId) -> Result<PathBuf, EngineError> {
        let dir = self
            .inner
            .config
            .private_root()?
            .join(harness_slug(harness));
        private_dir(&dir)?;
        Ok(dir)
    }

    fn read_slots(&self, harness: HarnessId) -> Vec<Slot> {
        let Ok(dir) = self.slots_dir(harness) else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut slots: Vec<Slot> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            // One malformed slot file must skip THAT slot, not brick the page.
            if let Some(slot) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<Slot>(&raw).ok())
            {
                slots.push(slot);
            }
        }
        // Creation order — stable across switches (saved_at churns on every
        // auto-snapshot; created_at never does). Slot id breaks creation-time
        // ties: two logins saved in the same millisecond otherwise land in
        // read_dir order, which is filesystem-arbitrary for UUID-named files
        // and reshuffles the page between restarts (issue #161).
        slots.sort_by(|a, b| {
            (a.created_at.unwrap_or(a.saved_at), &a.id)
                .cmp(&(b.created_at.unwrap_or(b.saved_at), &b.id))
        });
        slots
    }

    fn write_slot(&self, slot: &Slot) -> Result<(), EngineError> {
        let file = self
            .slots_dir(slot.harness)?
            .join(format!("{}.json", slot.id));
        let existing: Option<Slot> = std::fs::read_to_string(&file)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok());
        let mut full = slot.clone();
        full.created_at = existing
            .and_then(|e| e.created_at.or(Some(e.saved_at)))
            .or(slot.created_at)
            .or_else(|| {
                // A brand-new slot: stamp it strictly after every sibling, so
                // two logins inside the same millisecond still list in the
                // order they were saved (creation order is the page's sort
                // key; ms-resolution ties otherwise fall to read_dir order).
                let floor = self
                    .read_slots(slot.harness)
                    .iter()
                    .map(|s| s.created_at.unwrap_or(s.saved_at))
                    .max()
                    .map(|newest| newest + 1)
                    .unwrap_or(slot.saved_at);
                Some(floor.max(slot.saved_at))
            });
        let json = serde_json::to_string_pretty(&full)
            .map_err(|e| EngineError::Other(format!("serialize slot: {e}")))?;
        // Atomic + 0600 from birth: tokens must never be world-readable, and a
        // crash mid-write must never leave torn JSON.
        write_file_atomic(&file, json.as_bytes(), true)
    }

    // ── remaining usage ─────────────────────────────────────────────────────

    /// Probe every due account concurrently and fold the outcomes into the
    /// usage cache (then disk). Accounts inside a backoff window, probed a
    /// moment ago, or already being probed by an overlapping list are left
    /// alone — they keep serving their last known usage.
    async fn refresh_usage(&self, targets: &[(HarnessId, &Slot, bool)]) {
        let now = now_ms();
        let mut probes = Vec::new();
        let mut claimed = Vec::new();
        {
            let usage = lock(&self.inner.usage);
            let mut inflight = lock(&self.inner.inflight_probes);
            for &(harness, slot, active) in targets {
                let key = usage_key(harness, &slot.account_key);
                let credentials = credentials_fingerprint(&slot.credentials);
                if let Some(entry) = usage.get(&key)
                    && !entry.probe_due(&credentials, now)
                {
                    tracing::debug!(
                        provider = harness_slug(harness),
                        slot = %slot.id,
                        retry_at = ?entry.retry_at,
                        "usage probe skipped (backoff or fresh)"
                    );
                    continue;
                }
                if !inflight.insert(key.clone()) {
                    continue;
                }
                claimed.push(key.clone());
                probes.push(async move {
                    let result = self.probe_usage(harness, slot, active).await;
                    (key, credentials, result)
                });
            }
        }
        let _release = InflightGuard {
            set: &self.inner.inflight_probes,
            keys: claimed,
        };
        if probes.is_empty() {
            return;
        }
        let results = futures::future::join_all(probes).await;
        let now = now_ms();
        let mut usage = lock(&self.inner.usage);
        for (key, credentials, result) in results {
            usage
                .entry(key)
                .or_default()
                .record(result, credentials, now);
        }
        // Drop entries for accounts that no longer have a slot (forgotten).
        let live: std::collections::HashSet<String> = targets
            .iter()
            .map(|(harness, slot, _)| usage_key(*harness, &slot.account_key))
            .collect();
        usage.retain(|key, _| live.contains(key));
        // Persist under the lock: overlapping lists must not interleave
        // writes of the same file.
        let file = UsageCacheFile {
            entries: usage.clone(),
        };
        let persisted = serde_json::to_vec_pretty(&file)
            .map_err(|e| EngineError::Other(e.to_string()))
            .and_then(|json| {
                self.inner.config.private_root()?;
                write_file_atomic(&self.inner.config.usage_cache_file(), &json, true)
            });
        if let Err(err) = persisted {
            tracing::warn!(error = %err, "agent usage cache write failed");
        }
    }

    /// One account's probe. Never touches the cache (see [`Self::refresh_usage`]).
    async fn probe_usage(
        &self,
        harness: HarnessId,
        slot: &Slot,
        is_active: bool,
    ) -> Result<UsageSnapshot, ProbeError> {
        let result = match harness {
            HarnessId::ClaudeCode => self.claude_usage(slot).await,
            HarnessId::Codex => self.codex_usage(slot).await,
            HarnessId::Cursor => self.cursor_usage(slot).await,
            HarnessId::Grok => self.grok_usage(slot, is_active).await,
            HarnessId::Devin => self.devin_usage(slot).await,
            HarnessId::Opencode | HarnessId::Pi | HarnessId::Hermes => {
                self.keyed_usage(harness, slot).await
            }
            _ => Err(ProbeError::NoCredentials {
                why: NoCredentials::Missing,
            }),
        };
        if let Err(error) = &result {
            // Expected, quiet outcomes (API-key logins have no windows).
            if !matches!(error, ProbeError::NoCredentials { .. }) {
                tracing::warn!(
                    provider = harness_slug(harness),
                    slot = %slot.id,
                    active = is_active,
                    class = error.class(),
                    status = ?error.status(),
                    backoff_s = error.backoff().as_secs(),
                    "agent usage unavailable"
                );
            }
        }
        result
    }

    /// Read-only (docs/design/agent-sign-in.md §2, rule 3): the home's own
    /// access token goes to Anthropic's usage endpoint and nowhere else, and
    /// is never refreshed here. One past its expiry isn't sent: the CLI
    /// renews it the next time it runs in that home. A rejection then means
    /// the login itself is gone.
    async fn claude_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let expired = ProbeError::NoCredentials {
            why: NoCredentials::Expired,
        };
        let oauth = slot
            .credentials
            .get("claudeAiOauth")
            .ok_or(missing.clone())?;
        let access_token = str_field(oauth, "accessToken").ok_or(missing)?;
        // Claude Code once wrote `expiresAt: 0` for fresh logins: no
        // expiry is "unknown", not "expired".
        let expires_at = oauth
            .get("expiresAt")
            .and_then(|v| v.as_i64())
            .filter(|ms| *ms > 0);
        if expires_at.is_some_and(|ms| ms <= now_ms()) {
            return Err(expired);
        }
        match self.claude_usage_request(&access_token).await {
            // Without a known expiry a rejection may just be an old token.
            Err(ProbeError::Unauthorized { .. }) if expires_at.is_none() => Err(expired),
            result => result,
        }
    }

    /// One usage probe: GET the endpoint and parse windows.
    async fn claude_usage_request(&self, access_token: &str) -> Result<UsageSnapshot, ProbeError> {
        let body = probe_json(
            "claude-code",
            "usage",
            self.inner
                .http
                .get(&self.inner.endpoints.claude_usage)
                .bearer_auth(access_token)
                .header("anthropic-beta", "oauth-2025-04-20")
                .header("Content-Type", "application/json"),
        )
        .await?;
        claude_usage_windows(&body).ok_or_else(|| schema_error("claude-code", &body))
    }

    async fn codex_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        // api-key mode has no ChatGPT rate windows.
        let Some(tokens) = slot.credentials.get("tokens") else {
            return Err(ProbeError::NoCredentials {
                why: if str_field(&slot.credentials, "OPENAI_API_KEY").is_some() {
                    NoCredentials::ApiKey
                } else {
                    NoCredentials::Missing
                },
            });
        };
        let access_token = str_field(tokens, "access_token").ok_or(ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        })?;
        let body = probe_json(
            "codex",
            "usage",
            self.inner
                .http
                .get(&self.inner.endpoints.codex_usage)
                .bearer_auth(&access_token)
                .header(
                    "chatgpt-account-id",
                    str_field(tokens, "account_id").unwrap_or_default(),
                ),
        )
        .await?;
        codex_usage_snapshot(&body).ok_or_else(|| schema_error("codex", &body))
    }

    async fn cursor_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        // The SDK key tracks identity/expiry but has no quota view — the
        // account numbers live on the dashboard API the Cursor app itself
        // calls, reachable with a session minted from the key.
        let api_key = str_field(&slot.credentials, "apiKey").ok_or(ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        })?;
        if !cursor_key_usable(&slot.credentials) {
            return Err(ProbeError::NoCredentials {
                why: NoCredentials::KeyExpired,
            });
        }
        let backend = str_field(&slot.credentials, "backendUrl")
            .unwrap_or_else(|| CURSOR_DEFAULT_BACKEND.to_string())
            .trim_end_matches('/')
            .to_string();
        let session = probe_json(
            "cursor",
            "exchange",
            self.inner
                .http
                .post(format!("{backend}/auth/exchange_user_api_key"))
                .bearer_auth(api_key)
                .json(&serde_json::json!({})),
        )
        .await?;
        let access_token =
            str_field(&session, "accessToken").ok_or_else(|| schema_error("cursor", &session))?;
        let body = probe_json(
            "cursor",
            "usage",
            self.inner
                .http
                .post(format!("{backend}/{CURSOR_CURRENT_PERIOD_USAGE}"))
                .bearer_auth(&access_token)
                .header("Connect-Protocol-Version", "1")
                .json(&serde_json::json!({})),
        )
        .await?;
        cursor_usage_window(&body)
            .map(|window| UsageSnapshot {
                windows: vec![window],
                plan_label: None,
            })
            .ok_or_else(|| schema_error("cursor", &body))
    }
}

// ── macOS Keychain (documented here; compiled only on macOS) ────────────────
//
// Claude Code stores its credentials in the login Keychain under the service
// `Claude Code-credentials` (suffixed per `CLAUDE_CONFIG_DIR`, see
// `claude_keychain_service`), account = the current username. Reads use
// `security find-generic-password` — two-step (existence probe needs no
// authorization, then `-w` for the secret) so a user denial is distinguishable
// from "not logged in". Writes use `add-generic-password -U` (update in place).
// Every call is bounded at 15s: an unanswered Keychain consent dialog blocks
// `security` INDEFINITELY, and this runs on every list.
#[cfg(target_os = "macos")]
mod keychain {
    use super::*;

    const EXEC_TIMEOUT: Duration = Duration::from_secs(15);

    /// Tests stand a fake `security` in (never a real Keychain).
    #[cfg(test)]
    pub(super) static SECURITY_OVERRIDE: std::sync::Mutex<Option<std::path::PathBuf>> =
        std::sync::Mutex::new(None);

    fn security_bin() -> std::path::PathBuf {
        #[cfg(test)]
        if let Some(path) = SECURITY_OVERRIDE.lock().unwrap().clone() {
            return path;
        }
        std::path::PathBuf::from("/usr/bin/security")
    }

    async fn exec(args: &[&str]) -> (bool, String, String) {
        let (code, stdout, stderr) = exec_code(args).await;
        (code == Some(0), stdout, stderr)
    }

    /// [`exec`] with the exit code (`None`: never ran or timed out).
    async fn exec_code(args: &[&str]) -> (Option<i32>, String, String) {
        // A Cloud device never uses a keychain (see `detect`); this also
        // covers lookups that don't go through the config.
        if crate::runner::is_cloud_platform() {
            return (None, String::new(), "a Cloud device has no keychain".into());
        }
        // Absolute path: a PATH-planted `security` must never see secrets.
        let run = tokio::process::Command::new(security_bin())
            .args(args)
            .stdin(std::process::Stdio::null())
            .output();
        match tokio::time::timeout(EXEC_TIMEOUT, run).await {
            Ok(Ok(out)) => (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).to_string(),
                String::from_utf8_lossy(&out.stderr).to_string(),
            ),
            _ => (None, String::new(), "security timed out".into()),
        }
    }

    /// `security`'s exit status for `errSecItemNotFound`.
    const ITEM_NOT_FOUND: i32 = 44;

    /// What a metadata lookup of a Keychain item found.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Lookup {
        Present,
        /// The Keychain answered: no such item.
        Absent,
        /// No answer (timed out, refused, no Keychain reachable from this
        /// process) — the item may well exist.
        Unknown,
    }

    pub(super) async fn lookup(service: &str) -> Lookup {
        match exec_code(&["find-generic-password", "-s", service]).await.0 {
            Some(0) => Lookup::Present,
            Some(ITEM_NOT_FOUND) => Lookup::Absent,
            _ => Lookup::Unknown,
        }
    }

    fn account() -> String {
        std::env::var("USER").unwrap_or_else(|_| "unknown".into())
    }

    /// Whether `account`'s item of a shared service exists (metadata only —
    /// needs no authorization).
    pub(super) async fn has_account_item(service: &str, account: &str) -> bool {
        exec(&["find-generic-password", "-s", service, "-a", account])
            .await
            .0
    }

    /// `(None, None)` only when the Keychain says there is no item; an
    /// unanswered lookup is a warning, never "not logged in" (the caller
    /// would fall back to a possibly stale credentials file as if it were
    /// the live login).
    pub(super) async fn read_credentials(
        service: &str,
    ) -> (Option<serde_json::Value>, Option<String>) {
        match lookup(service).await {
            Lookup::Present => {}
            Lookup::Absent => return (None, None),
            Lookup::Unknown => {
                return (
                    None,
                    Some(
                        "macOS Keychain didn't answer for the Claude Code login — refresh to \
                         try again."
                            .into(),
                    ),
                );
            }
        }
        let (ok, stdout, _) = exec(&[
            "find-generic-password",
            "-a",
            &account(),
            "-s",
            service,
            "-w",
        ])
        .await;
        if !ok {
            return (
                None,
                Some(
                    "A Claude Code login exists, but macOS Keychain denied access to it — \
                     approve the prompt (choose “Always Allow”) and refresh to see its usage."
                        .into(),
                ),
            );
        }
        match serde_json::from_str(stdout.trim()) {
            Ok(creds) => (Some(creds), None),
            Err(_) => (
                None,
                Some("The Claude Code Keychain entry could not be parsed.".into()),
            ),
        }
    }
}

// ── Copilot ─────────────────────────────────────────────────────────────────

/// Copilot's signed-in user, as its `config.json` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CopilotLogin {
    login: String,
    /// The GitHub host (`https://github.com`, or a GHE.com tenant).
    host: String,
}

impl CopilotLogin {
    fn account(&self) -> AgentAccount {
        let host = self
            .host
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/');
        AgentAccount {
            id: slot_id_for(HarnessId::Copilot, &format!("{host}/{}", self.login)),
            harness: HarnessId::Copilot,
            email: None,
            plan_label: None,
            active: true,
            usage_windows: Vec::new(),
            usage_fetched_at: None,
            usage_error: None,
            display_name: Some(self.login.clone()),
            // A GitHub Enterprise tenant is worth naming; github.com isn't.
            organization: (!host.is_empty() && host != "github.com").then(|| host.to_string()),
            auth_kind: Some(AgentAuthKind::Oauth),
            switchable: false,
            saved_at: None,
            provider: None,
            sign_in_needed: false,
            device_login: false,
        }
    }
}

/// The user `copilot login` last signed in, from `config.json` — JSON with
/// `//` comment lines, which the CLI manages itself. The token is never read.
fn detect_copilot_login(home: &Path) -> Option<CopilotLogin> {
    let raw = std::fs::read_to_string(home.join("config.json")).ok()?;
    let json: String = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let config: serde_json::Value = serde_json::from_str(&json).ok()?;
    let user = |value: &serde_json::Value| {
        Some(CopilotLogin {
            login: str_field(value, "login").filter(|login| !login.is_empty())?,
            host: str_field(value, "host").unwrap_or_else(|| "https://github.com".into()),
        })
    };
    let users = config.get("loggedInUsers").and_then(|v| v.as_array());
    let last = config.get("lastLoggedInUser").and_then(user);
    // The last user counts only while it is still signed in: `copilot logout`
    // drops it from `loggedInUsers`.
    match (last, users) {
        (Some(last), Some(users)) if users.iter().filter_map(user).any(|u| u == last) => Some(last),
        (_, Some(users)) => users.iter().find_map(user),
        (last, None) => last,
    }
}

// ── Antigravity ─────────────────────────────────────────────────────────────

/// Antigravity's live login, as far as halterio can see it without its secret.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AntigravityLogin {
    /// The canonical auth method (`oauth-personal`, `oauth-business`, …).
    method: String,
}

impl AntigravityLogin {
    /// The account row. The token blob holds no identity (the server looks
    /// the email up per session and keeps it in memory), so the row names
    /// the kind of login instead of an address.
    fn account(&self) -> AgentAccount {
        let (label, plan, kind) = match self.method.as_str() {
            "oauth-personal" => ("Google account", None, AgentAuthKind::Oauth),
            "oauth-business" => (
                "Google account",
                Some("Gemini Enterprise"),
                AgentAuthKind::Oauth,
            ),
            "gemini-api-key" => ("Gemini API key", None, AgentAuthKind::ApiKey),
            "agent-platform" => (
                "Google Cloud",
                Some("Agent Platform"),
                AgentAuthKind::ApiKey,
            ),
            other => (other, None, AgentAuthKind::Oauth),
        };
        AgentAccount {
            id: slot_id_for(HarnessId::Antigravity, &self.method),
            harness: HarnessId::Antigravity,
            email: None,
            plan_label: plan.map(str::to_string),
            active: true,
            usage_windows: Vec::new(),
            usage_fetched_at: None,
            usage_error: None,
            display_name: Some(label.to_string()),
            organization: None,
            auth_kind: Some(kind),
            switchable: false,
            saved_at: None,
            provider: None,
            sign_in_needed: false,
            device_login: false,
        }
    }
}

/// Antigravity's live login, from whichever runtime a launch would use.
async fn detect_live_antigravity(config: &AgentAccountsConfig) -> Option<AntigravityLogin> {
    let home = config.antigravity_home.as_deref()?;
    let runtime = if config.antigravity_runtime {
        // resolution may ask candidate binaries for their version.
        tokio::task::spawn_blocking(|| {
            halterio_harness::AcpHarness::antigravity()
                .antigravity_runtime()
                .ok()
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    match runtime {
        Some((cli, halterio_harness::acp::AntigravityRuntime::Cli)) => {
            detect_antigravity_cli_login(home, &cli).await
        }
        _ => detect_antigravity_login(home, config.antigravity_keychain).await,
    }
}

/// The CLI's login, never reading a secret: the method it saves
/// (`antigravity-cli/settings.json` `auth.type`, default the personal Google
/// sign-in), and for Google sign-ins the CLI's own word that it holds one.
/// A check that could not tell (offline) keeps the row.
async fn detect_antigravity_cli_login(home: &Path, cli: &Path) -> Option<AntigravityLogin> {
    let method = halterio_harness::acp::antigravity_saved_auth_method(
        home,
        halterio_harness::acp::AntigravityRuntime::Cli,
    )
    .unwrap_or_else(|| "oauth-personal".into());
    if matches!(method.as_str(), "oauth-personal" | "oauth-business")
        && halterio_harness::acp::antigravity_signed_in(cli).await == Some(false)
    {
        return None;
    }
    Some(AntigravityLogin { method })
}

/// Detect the standalone server's login under `home` without reading any
/// secret: the method its server saves on every successful sign-in (`settings.json`
/// `auth.type`), and for Google sign-ins the PRESENCE of the token it stores —
/// a Keychain item (`gemini` / `antigravity-acp[-business]`, metadata only)
/// or its file fallback. Key-based methods keep the key in the environment,
/// so the saved method is all there is. A first run saves no method; its
/// default is the personal Google sign-in.
async fn detect_antigravity_login(home: &Path, keychain: bool) -> Option<AntigravityLogin> {
    let method = halterio_harness::acp::antigravity_saved_auth_method(
        home,
        halterio_harness::acp::AntigravityRuntime::LegacyServer,
    )
        .unwrap_or_else(|| "oauth-personal".into());
    let token = match method.as_str() {
        "oauth-personal" => Some(("acp_token.json", "antigravity-acp")),
        "oauth-business" => Some(("acp_business_token.json", "antigravity-acp-business")),
        _ => None,
    };
    if let Some((file, account)) = token
        && !home.join("antigravity-acp").join(file).is_file()
        && !(keychain && antigravity_keychain_item(account).await)
    {
        return None;
    }
    Some(AntigravityLogin { method })
}

#[cfg(target_os = "macos")]
async fn antigravity_keychain_item(account: &str) -> bool {
    keychain::has_account_item("gemini", account).await
}

#[cfg(not(target_os = "macos"))]
async fn antigravity_keychain_item(_account: &str) -> bool {
    false
}

// ── helpers ─────────────────────────────────────────────────────────────────

/// The upstream group a row belongs to (`AgentAccount::provider`): only
/// agents that keep one login PER model provider have one. (Grok slots also
/// carry a store key — the issuer entry they swap — but one Grok login is
/// live at a time, so its rows form a single group.)
fn provider_group(harness: HarnessId, store_key: Option<&str>) -> Option<String> {
    matches!(
        harness,
        HarnessId::Opencode | HarnessId::Pi | HarnessId::Hermes
    )
    .then(|| store_key.map(str::to_string))
    .flatten()
}

fn harness_slug(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "claude-code",
        HarnessId::Codex => "codex",
        HarnessId::Cursor => "cursor",
        HarnessId::Devin => "devin",
        HarnessId::Grok => "grok",
        HarnessId::Hermes => "hermes",
        HarnessId::Pi => "pi",
        HarnessId::Opencode => "opencode",
        HarnessId::Antigravity => "antigravity",
        HarnessId::Copilot => "copilot",
        HarnessId::OhMyPi => "oh-my-pi",
        HarnessId::Mock => "mock",
    }
}

fn read_json(file: &Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(&raw)
        .ok()
        .filter(serde_json::Value::is_object)
}

fn str_field(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Decode a JWT payload without verifying — we only mine identity claims from a
/// token the user's own CLI already trusts.
fn jwt_claims(jwt: &str) -> Option<serde_json::Value> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = BASE64_URL
        .decode(payload)
        .or_else(|_| BASE64.decode(payload))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn slot_id_for(harness: HarnessId, account_key: &str) -> String {
    let digest = Sha256::digest(format!("{}:{account_key}", harness_slug(harness)).as_bytes());
    crate::repos::hex(&digest)[..16].to_string()
}

/// Pretty plan label from Claude's org type + rate-limit tier ("Max 20×").
fn claude_plan(org_type: Option<&str>, tier: Option<&str>) -> Option<String> {
    let base = match org_type {
        Some("claude_max") => "Max",
        Some("claude_pro") => "Pro",
        Some("claude_team") => "Team",
        Some("claude_enterprise") => "Enterprise",
        _ => return None,
    };
    // "…_20x" style tiers carry a multiplier suffix.
    let mult = tier.and_then(|t| {
        let stem = t.strip_suffix('x')?;
        let digits: String = stem
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let preceded = stem.len() > digits.len()
            && stem.as_bytes().get(stem.len() - digits.len() - 1) == Some(&b'_');
        (!digits.is_empty() && preceded).then_some(digits)
    });
    Some(match mult {
        Some(mult) => format!("{base} {mult}×"),
        None => base.to_string(),
    })
}

fn codex_plan(plan: Option<&str>) -> Option<String> {
    halterio_proto::plan_usage::codex_plan(plan)
}

/// Meter label for a Codex rate-limit window from its `limit_window_seconds`:
/// the free tier's window is a 30-day month (2_592_000s), Plus runs a 5-hour
/// primary (~18_000s) with a weekly secondary (604_800s). A bare "> 1 day =
/// week" rule mislabeled the monthly window "Week"; thresholds in seconds
/// leave the middle gaps to the nearest label rather than guessing a plan.
fn codex_window_label(span_seconds: i64) -> &'static str {
    halterio_proto::plan_usage::codex_window_label(span_seconds)
}

/// Parse a codex `auth.json` (the live one or a fresh login's).
fn parse_codex_auth(auth: serde_json::Value) -> Option<Detected> {
    if let Some(id_token) = auth
        .get("tokens")
        .and_then(|t| t.get("id_token"))
        .and_then(|v| v.as_str())
    {
        let claims = jwt_claims(id_token).unwrap_or_else(|| serde_json::json!({}));
        let oa = claims
            .get("https://api.openai.com/auth")
            .cloned()
            .unwrap_or_default();
        let email = str_field(&claims, "email")?;
        // Team seats share a workspace id. Include the user id so one
        // teammate's login cannot collide with, or be mistaken for, another's.
        let workspace = str_field(&oa, "chatgpt_account_id");
        let user = str_field(&oa, "chatgpt_user_id").or_else(|| str_field(&oa, "user_id"));
        let account_key = match (user, workspace) {
            (Some(user), Some(workspace)) => format!("{user}::{workspace}"),
            (None, Some(workspace)) => workspace,
            _ => email.clone(),
        };
        return Some(Detected {
            account_key,
            profile: SlotProfile {
                email,
                display_name: str_field(&claims, "name"),
                organization: None,
                plan: codex_plan(str_field(&oa, "chatgpt_plan_type").as_deref()),
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: Some(auth),
            claude_config: None,
            store_key: None,
            identity_known: true,
        });
    }
    let api_key = str_field(&auth, "OPENAI_API_KEY")?;
    let digest = Sha256::digest(api_key.as_bytes());
    let tail: String = api_key
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(Detected {
        account_key: format!("api-key:{}", &crate::repos::hex(&digest)[..12]),
        profile: SlotProfile {
            email: format!("API key ·…{tail}"),
            display_name: None,
            organization: None,
            plan: Some("API key".into()),
            auth_kind: AgentAuthKind::ApiKey,
        },
        credentials: Some(auth),
        claude_config: None,
        store_key: None,
        identity_known: true,
    })
}

/// ISO string (Claude) or unix seconds (Codex) → timestamp.
/// The Cursor SDK's credential store (`StoredSdkCredentials`, version 1):
/// the named user API key its browser login minted, plus identity/expiry.
fn parse_cursor_auth(auth: serde_json::Value) -> Option<Detected> {
    let api_key = str_field(&auth, "apiKey")?;
    let email = str_field(&auth, "email");
    let account_key = email.clone().unwrap_or_else(|| {
        let digest = Sha256::digest(api_key.as_bytes());
        format!("api-key:{}", &crate::repos::hex(&digest)[..12])
    });
    let expires_at = auth.get("apiKeyExpiresAtMs").and_then(|v| v.as_i64());
    // The key's expiry doubles as the plan chip — with 90-day keys it is the
    // one fact worth showing on the card.
    let plan = expires_at.and_then(|ms| {
        let when = DateTime::<Utc>::from_timestamp_millis(ms)?;
        Some(if ms < now_ms() {
            "Key expired".to_string()
        } else {
            format!("Key expires {}", when.format("%b %-d"))
        })
    });
    Some(Detected {
        account_key,
        profile: SlotProfile {
            email: email.unwrap_or_else(|| {
                let tail: String = api_key
                    .chars()
                    .skip(api_key.len().saturating_sub(4))
                    .collect();
                format!("API key ·…{tail}")
            }),
            display_name: None,
            organization: None,
            plan,
            auth_kind: AgentAuthKind::Oauth,
        },
        credentials: Some(auth),
        claude_config: None,
        store_key: None,
        identity_known: true,
    })
}

/// Present, parseable, and unexpired — what a run can actually use.
fn cursor_key_usable(auth: &serde_json::Value) -> bool {
    str_field(auth, "apiKey").is_some()
        && auth
            .get("apiKeyExpiresAtMs")
            .and_then(|v| v.as_i64())
            .is_none_or(|ms| ms > now_ms())
}

fn parse_when(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    halterio_proto::plan_usage::parse_when(value)
}

fn usage_key(harness: HarnessId, account_key: &str) -> String {
    format!("{}:{account_key}", harness_slug(harness))
}

/// A short digest of a slot's credential blob — tells "same token that was
/// rejected" from "the CLI refreshed / the user re-logged in". Never the
/// secret itself: this lands in the usage cache file.
fn credentials_fingerprint(credentials: &serde_json::Value) -> String {
    crate::repos::hex(&Sha256::digest(credentials.to_string().as_bytes()))[..16].to_string()
}

/// Send one probe request and decode its JSON body, classifying every
/// failure. Logs provider/step/status/class/Retry-After — never the request
/// (bearer tokens) or the response body (it can echo account details).
async fn probe_json(
    provider: &'static str,
    step: &'static str,
    request: reqwest::RequestBuilder,
) -> Result<serde_json::Value, ProbeError> {
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => {
            let error = ProbeError::Network {
                timeout: err.is_timeout(),
            };
            tracing::warn!(
                provider,
                step,
                class = error.class(),
                connect = err.is_connect(),
                "agent usage probe failed"
            );
            return Err(error);
        }
    };
    let status = response.status();
    if !status.is_success() {
        let retry_after_secs = retry_after_secs(response.headers(), Utc::now());
        let error = classify_status(status.as_u16(), retry_after_secs);
        tracing::warn!(
            provider,
            step,
            status = status.as_u16(),
            class = error.class(),
            retry_after_s = ?retry_after_secs,
            "agent usage probe failed"
        );
        return Err(error);
    }
    response.json().await.map_err(|_| {
        tracing::warn!(
            provider,
            step,
            class = "schema",
            "agent usage probe: body is not JSON"
        );
        ProbeError::Schema
    })
}

fn classify_status(status: u16, retry_after_secs: Option<u64>) -> ProbeError {
    match status {
        401 | 403 => ProbeError::Unauthorized { status },
        429 => ProbeError::RateLimited { retry_after_secs },
        _ => ProbeError::Http {
            status,
            retry_after_secs,
        },
    }
}

/// `Retry-After` as delay-seconds or an HTTP-date (RFC 9110 §10.2.3).
fn retry_after_secs(headers: &reqwest::header::HeaderMap, now: DateTime<Utc>) -> Option<u64> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(secs);
    }
    let at = DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        at.with_timezone(&Utc)
            .signed_duration_since(now)
            .num_seconds()
            .max(0) as u64,
    )
}

/// A 2xx without the fields we parse: log the top-level KEYS (never values)
/// so schema drift is diagnosable from the log alone.
fn schema_error(provider: &'static str, body: &serde_json::Value) -> ProbeError {
    let keys: Vec<&str> = body
        .as_object()
        .map(|map| map.keys().map(String::as_str).collect())
        .unwrap_or_default();
    tracing::warn!(
        provider,
        class = "schema",
        ?keys,
        "agent usage probe: unexpected response shape"
    );
    ProbeError::Schema
}

/// The UI's reason line for an account whose last probe failed. `None` for
/// failures that need no explanation beyond the missing meters.
fn usage_error_message(
    harness: HarnessId,
    store_key: Option<&str>,
    active: bool,
    error: &ProbeError,
    entry: &UsageEntry,
    now: i64,
) -> Option<String> {
    let provider = match (harness, store_key) {
        (HarnessId::ClaudeCode, _) => "Anthropic",
        (HarnessId::Codex, _) => "OpenAI",
        (HarnessId::Cursor, _) => "Cursor",
        (HarnessId::Grok, _) => "xAI",
        (HarnessId::Devin, _) => "Devin",
        (_, Some(key)) => stores::upstream_vendor(key),
        _ => "the provider",
    };
    let retry = entry
        .retry_at
        .filter(|at| *at > now)
        .map(|at| format!(" — retrying in {}", short_duration(at - now)))
        .unwrap_or_default();
    Some(match error {
        ProbeError::RateLimited { .. } => format!("Rate limited by {provider}{retry}"),
        // Devin's key never expires on its own: a rejection means it was
        // revoked, whichever login it is.
        ProbeError::Unauthorized { .. } if harness == HarnessId::Devin => {
            "Signed out — sign in again".to_string()
        }
        ProbeError::Unauthorized { .. } if active && harness != HarnessId::ClaudeCode => {
            // The CLI owns (and refreshes) the live token; it just hasn't yet.
            format!(
                "Session expired — it refreshes the next time {} runs",
                stores::cli_name(harness)
            )
        }
        // Codex-style slots aren't refreshed in the background (their
        // refresh tokens rotate); the CLI refreshes a switched-to login on
        // its next run. Hermes refreshes its own pool.
        ProbeError::Unauthorized { .. }
            if matches!(
                harness,
                HarnessId::Codex | HarnessId::Opencode | HarnessId::Pi
            ) =>
        {
            "Session expired — switch to it to refresh".to_string()
        }
        ProbeError::Unauthorized { .. } if harness == HarnessId::Hermes => {
            "Session expired — it refreshes the next time hermes uses it".to_string()
        }
        ProbeError::Unauthorized { .. } => "Signed out — sign in again".to_string(),
        ProbeError::Http { status, .. } if *status >= 500 => {
            format!("{provider} is having trouble ({status}){retry}")
        }
        ProbeError::Http { status, .. } => format!("Usage check failed ({status})"),
        ProbeError::Network { timeout: true } => format!("{provider} didn't respond{retry}"),
        ProbeError::Network { .. } => format!("Couldn't reach {provider}{retry}"),
        ProbeError::Schema => "Usage format changed — update halterio".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::ApiKey,
        } => "API keys have no plan usage".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::KeyExpired,
        } => "API key expired — connect again".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::Expired,
        } if active => "Usage updates the next time Claude Code runs".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::Expired,
        } => "Usage updates once you switch to it and Claude Code runs".to_string(),
        ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        } => return None,
        ProbeError::NoCredentials {
            why: NoCredentials::Unsupported,
        } => "No usage view for this login".to_string(),
        ProbeError::UntrustedEndpoint => {
            "Usage skipped — this login names a server halterio doesn't recognize".to_string()
        }
    })
}

/// "45s" / "2m" / "3h" — the coarse countdown the reason line needs.
fn short_duration(ms: i64) -> String {
    let secs = (ms + 999) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", (secs + 59) / 60)
    } else {
        format!("{}h", (secs + 3599) / 3600)
    }
}

/// Codex `/wham/usage`: primary/secondary windows + the live plan.
fn codex_usage_snapshot(body: &serde_json::Value) -> Option<UsageSnapshot> {
    halterio_proto::plan_usage::codex(body).map(|(windows, plan_label)| UsageSnapshot {
        windows,
        plan_label,
    })
}

/// Windows from Claude's `/api/oauth/usage`: the 5-hour session and weekly
/// buckets, each a 0-100 `utilization` with an RFC3339 `resets_at`.
fn claude_usage_windows(body: &serde_json::Value) -> Option<UsageSnapshot> {
    halterio_proto::plan_usage::claude(body).map(|windows| UsageSnapshot {
        windows,
        plan_label: None,
    })
}

/// The billing-cycle window from Cursor's `GetCurrentPeriodUsage`. The blended
/// percent is derived from spend/limit in cents: the payload's own
/// `totalPercentUsed` disagrees with the number Cursor's UI narrates ("You've
/// used 72% of your included usage" against `totalSpend`/`limit`, not the
/// precomputed 11.5). proto3 JSON omits zero-valued fields, so an absent
/// `limit` means unusable, not 0% — a synthetic 0% would render a healthy bar
/// for an account whose usage nobody knows.
fn cursor_usage_window(body: &serde_json::Value) -> Option<AgentUsageWindow> {
    let plan = body.get("planUsage")?;
    let limit = plan.get("limit").and_then(|v| v.as_f64())?;
    if limit <= 0.0 {
        return None;
    }
    let used = plan
        .get("totalSpend")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    Some(AgentUsageWindow {
        label: "Month".to_string(),
        used_fraction: (used / limit) as f32,
        resets_at: json_ms(body.get("billingCycleEnd")),
    })
}

/// Unix-millis timestamp arriving as a JSON number or proto3 int64 string.
fn json_ms(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    let ms = match value? {
        serde_json::Value::Number(n) => n.as_i64()?,
        serde_json::Value::String(s) => s.parse::<i64>().ok()?,
        _ => return None,
    };
    DateTime::<Utc>::from_timestamp_millis(ms)
}

fn scan_openai_url(output: &str) -> Option<String> {
    scan_https_url(output, &["auth.openai.com"])
}

/// Terminal escape sequences (colours, cursor moves) removed — the CLIs
/// colour their sign-in urls and codes.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            // CSI: parameters/intermediates up to a final byte in @..~.
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC (hyperlinks): up to BEL or ESC \.
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    out
}

/// The first `https://` url in `output` (escapes stripped) whose host is
/// one of `hosts` or a subdomain of one (on a label boundary), with no
/// userinfo or explicit port — see [`stores::trusted_page`].
fn scan_https_url(output: &str, hosts: &[&str]) -> Option<String> {
    let text = strip_ansi(output);
    let mut rest = text.as_str();
    while let Some(start) = rest.find("https://") {
        let candidate = &rest[start..];
        let end = candidate
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(candidate.len());
        let url = candidate[..end].trim_end_matches(['.', ',', ';', ')', ']']);
        if stores::trusted_page(url, hosts) {
            return Some(url.to_string());
        }
        rest = &candidate[end.max(1)..];
    }
    None
}

/// A device-flow user code a CLI printed for the user to type in: `Code:
/// ABCD-1234` / `enter code: ABCD-1234` on one line, or a line saying to
/// enter the code followed by the code alone. `None` for anything else — a
/// loopback login's output has no code.
fn scan_device_code(output: &str) -> Option<String> {
    let text = strip_ansi(output);
    let is_code = |token: &str| {
        let token = token.trim();
        (4..=16).contains(&token.len())
            && token.chars().any(|c| c.is_ascii_digit() || c == '-')
            && token
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
            && !token.starts_with('-')
    };
    let lines: Vec<&str> = text.lines().collect();
    for (ix, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        let Some(at) = lower.rfind("code") else {
            continue;
        };
        let after = line[at + 4..].trim_start_matches([':', ' ', '\t']);
        if let Some(token) = after.split_whitespace().next()
            && is_code(token)
        {
            return Some(token.to_string());
        }
        if lower.contains("enter") || lower.trim_end().ends_with("code:") {
            if let Some(next) = lines[ix + 1..].iter().find(|l| !l.trim().is_empty())
                && is_code(next)
            {
                return Some(next.trim().to_string());
            }
        }
    }
    None
}

/// Path of the no-op "browser" script `start_codex_login` hands the CLI via
/// `BROWSER` so `codex login` doesn't open a second authorization tab (the
/// app opens the one tab). Unix only — `webbrowser` only consults `BROWSER`
/// on unix; elsewhere the CLI's own open is left as-is.
#[cfg(unix)]
fn ensure_noop_browser(root: &Path) -> Option<PathBuf> {
    const SCRIPT: &str = "#!/bin/sh\nexit 0\n";
    let path = root.join(".noop-browser");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(SCRIPT) {
        std::fs::write(&path, SCRIPT).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).ok()?;
    }
    Some(path)
}

/// A "browser" that records the url it was asked to open into
/// `$HALTERIO_LOGIN_URL_FILE` instead of opening it — so the app opens the
/// one tab (on the requesting device, for a remote login) even when the CLI
/// never prints its sign-in url. Unix only, like [`ensure_noop_browser`].
#[cfg(unix)]
fn ensure_recording_browser(root: &Path) -> Option<PathBuf> {
    // `umask 077`: should the file not exist yet, it's still owner-only
    // (the sign-in pre-creates it 0600).
    const SCRIPT: &str = "#!/bin/sh\numask 077\n[ -n \"$HALTERIO_LOGIN_URL_FILE\" ] && \
                          printf '%s\\n' \"$1\" >> \"$HALTERIO_LOGIN_URL_FILE\"\nexit 0\n";
    let path = root.join(".record-browser");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(SCRIPT) {
        std::fs::write(&path, SCRIPT).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).ok()?;
    }
    Some(path)
}

/// First JSONL frame with the given `ev` in a cursor-shim output accumulator.
fn scan_shim_event(output: &str, ev: &str) -> Option<serde_json::Value> {
    output.lines().find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        (v.get("ev").and_then(|e| e.as_str()) == Some(ev)).then_some(v)
    })
}

/// The Cursor SDK's sign-in page from the shim's `auth-url` frame — only a
/// Cursor https page (it's opened on the requesting device).
fn scan_cursor_url(output: &str) -> Option<String> {
    str_field(&scan_shim_event(output, "auth-url")?, "url")
        .filter(|url| stores::trusted_page(url, CURSOR_DOMAINS))
}

/// Where the Cursor SDK's browser sign-in lives.
const CURSOR_DOMAINS: &[&str] = &["cursor.com", "cursor.sh"];

fn scan_shim_fatal(output: &str) -> Option<String> {
    str_field(&scan_shim_event(output, "fatal")?, "message")
}

type LoginChildHandles = (
    Arc<Mutex<Option<halterio_harness::process::Child>>>,
    Arc<Mutex<String>>,
    Arc<Mutex<Option<Option<i32>>>>,
);

/// Wire a spawned login child: both pipes accumulate into one output buffer
/// (the URL can land on either stream), and a monitor polls `try_wait` so the
/// child is reaped without owning it — the cancel path needs concurrent kill
/// access.
fn wire_login_child(mut child: halterio_harness::process::Child) -> LoginChildHandles {
    let output = Arc::new(Mutex::new(String::new()));
    for pipe in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
    ]
    .into_iter()
    .flatten()
    {
        let sink = output.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut pipe = pipe;
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                lock(&sink).push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
    }
    let child = Arc::new(Mutex::new(Some(child)));
    let exit: Arc<Mutex<Option<Option<i32>>>> = Arc::new(Mutex::new(None));
    {
        let child = child.clone();
        let exit = exit.clone();
        tokio::spawn(async move {
            loop {
                {
                    let mut slot = lock(&child);
                    match slot.as_mut().map(|c| c.try_wait()) {
                        None => break,
                        Some(Ok(Some(status))) => {
                            *lock(&exit) = Some(status.code());
                            *slot = None;
                            break;
                        }
                        Some(Ok(None)) => {}
                        Some(Err(_)) => {
                            *lock(&exit) = Some(None);
                            *slot = None;
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
    }
    (child, output, exit)
}

/// The user-facing reason a login child exited without credentials: its last
/// output line, redacted (a CLI's last words can carry a url or a code).
fn login_child_failure(code: Option<i32>, output: &Mutex<String>) -> String {
    if code == Some(0) {
        return "The sign-in finished without credentials.".into();
    }
    let output = lock(output);
    let last = strip_ansi(&output)
        .trim()
        .lines()
        .last()
        .unwrap_or("sign-in failed")
        .to_string();
    halterio_harness::redact::redact_output(&last)
}

/// Kills a sign-in's CLI when its task ends or is aborted (cancel, a
/// superseding sign-in, engine shutdown).
struct KillOnDrop(Arc<Mutex<Option<halterio_harness::process::Child>>>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(child) = lock(&self.0).as_mut() {
            let _ = child.start_kill();
        }
    }
}

/// Securely deletes a sign-in's throwaway home when dropped: every
/// regular file is overwritten with zeros and synced before the tree is
/// removed. Best effort by nature — copy-on-write filesystems and SSD wear
/// levelling may keep old blocks — but nothing readable stays behind under
/// the path, and a crash leaves only `.login-*` dirs the startup sweep
/// reclaims.
struct ShredOnDrop(PathBuf);

impl Drop for ShredOnDrop {
    fn drop(&mut self) {
        shred_dir(&self.0);
    }
}

fn shred_dir(dir: &Path) {
    fn overwrite(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                overwrite(&entry.path());
            } else if kind.is_file()
                && let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(entry.path())
                && let Ok(meta) = file.metadata()
            {
                use std::io::Write;
                let zeros = [0u8; 4096];
                let mut left = meta.len();
                while left > 0 {
                    let n = left.min(zeros.len() as u64) as usize;
                    if file.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    left -= n as u64;
                }
                let _ = file.sync_all();
            }
        }
    }
    overwrite(dir);
    if let Err(error) = std::fs::remove_dir_all(dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), %error, "could not remove a sign-in home");
    }
}

/// Wait briefly for the login child to print its authorize URL (empty when it
/// exits or stays silent past the deadline — the flow still completes via
/// poll; the UI just can't offer an open-browser button).
/// Wait (briefly) for a login child's sign-in page and, for a
/// `device_code` sign-in, the code printed with it. Whatever isn't printed
/// by then reaches the app through a later poll.
async fn await_login_page(
    output: &Arc<Mutex<String>>,
    exit: &Arc<Mutex<Option<Option<i32>>>>,
    scan: fn(&str) -> Option<String>,
    device_code: bool,
) -> (String, Option<String>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (url, code) = {
            let output = lock(output);
            let code = device_code.then(|| scan_device_code(&output)).flatten();
            (scan(&output), code)
        };
        let done = lock(exit).is_some() || Instant::now() > deadline;
        match url {
            Some(url) if code.is_some() || !device_code || done => break (url, code),
            None if done => break (String::new(), code),
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Why `codex login --device-auth` failed, in words the app can show, for
/// the failures the CLI's last line doesn't explain well. `None`: its own
/// last line says it.
fn codex_device_auth_failure(output: &str) -> Option<String> {
    let text = strip_ansi(output);
    if text.contains("--device-auth") && text.contains("unexpected argument") {
        return Some(
            "This computer's Codex is too old to sign in with a code. Update it \
             (npm install -g @openai/codex) and try again."
                .into(),
        );
    }
    None
}

/// The loopback port an authorize url's `redirect_uri` lands on — where the
/// login's CLI (or our own listener) waits for the browser. `None` for flows
/// that don't redirect to this machine.
/// Whether a remote login's reported callback `port` may be forwarded on this
/// device: never a privileged port, and only the one its authorize `url`
/// actually redirects to — a buggy or hostile peer can't make us bind (and
/// receive local traffic on) an arbitrary loopback port.
pub(crate) fn tunnel_port_allowed(port: u16, url: Option<&str>) -> bool {
    port >= 1024
        && url
            .and_then(loopback_port)
            .is_some_and(|redirect| redirect == port)
}

pub(crate) fn loopback_port(url: &str) -> Option<u16> {
    let url = reqwest::Url::parse(url).ok()?;
    let redirect = url
        .query_pairs()
        .find(|(key, _)| key == "redirect_uri")
        .map(|(_, value)| value.into_owned())?;
    let redirect = reqwest::Url::parse(&redirect).ok()?;
    let loopback = matches!(
        redirect.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    );
    (redirect.scheme() == "http" && loopback)
        .then(|| redirect.port())
        .flatten()
}

/// A canned HTTP response, for the tests' stand-in servers.
#[cfg(test)]
fn http_response(status: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut response = format!("HTTP/1.1 {status}\r\n");
    for (name, value) in headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    ));
    response
}

fn remove_if_exists(file: &Path) -> Result<(), EngineError> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Atomic write via a same-dir temp file + rename; `secret` = 0600 from birth.
///
/// The temp file has a random name and is created exclusively (`O_CREAT |
/// O_EXCL`, which never follows or reuses a pre-planted path or symlink),
/// gets its permissions set on the open handle before any byte is written,
/// is fsynced, then renamed over `file` — replacing a symlink there rather
/// than writing through it. A crash leaves at worst an owner-only temp file
/// and never a torn target.
fn write_file_atomic(file: &Path, bytes: &[u8], secret: bool) -> Result<(), EngineError> {
    stage_file_atomic(file, bytes, secret)?
        .persist(file)
        .map_err(|e| EngineError::from(e.error))?;
    Ok(())
}

/// The first half of [`write_file_atomic`]: `bytes` written and synced to a
/// fresh, exclusive, same-directory temp file with the final permissions,
/// ready to `persist` over `file`. Callers that must re-check the target
/// right before replacing it (see `stores::merge_json_entry`) stage first, so
/// only the comparison and the rename remain between their check and the
/// swap. Dropping the returned file deletes it.
fn stage_file_atomic(
    file: &Path,
    bytes: &[u8],
    secret: bool,
) -> Result<tempfile::NamedTempFile, EngineError> {
    use std::io::Write;
    let dir = file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".tmp")
        .tempfile_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Secrets: owner-only. Anything else keeps the target's mode (a
        // config file the user made group-readable stays so).
        let mode = if secret {
            0o600
        } else {
            std::fs::metadata(file)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o644)
        };
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = secret;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_labels() {
        assert_eq!(
            claude_plan(Some("claude_max"), Some("default_claude_max_20x")).as_deref(),
            Some("Max 20×")
        );
        assert_eq!(
            claude_plan(Some("claude_pro"), None).as_deref(),
            Some("Pro")
        );
        assert_eq!(
            claude_plan(Some("claude_team"), Some("weird")).as_deref(),
            Some("Team")
        );
        assert_eq!(claude_plan(Some("free"), None), None);
        assert_eq!(codex_plan(Some("plus")).as_deref(), Some("ChatGPT Plus"));
        assert_eq!(codex_plan(Some("free")).as_deref(), Some("ChatGPT Free"));
        assert_eq!(codex_plan(None), None);
    }

    #[test]
    fn codex_window_labels_track_the_window_span() {
        // Codex free tier: one 30-day window (observed live:
        // limit_window_seconds = 2_592_000) — NOT a week.
        assert_eq!(codex_window_label(2_592_000), "Month");
        // Plus: 5-hour primary + weekly secondary.
        assert_eq!(codex_window_label(18_000), "Session");
        assert_eq!(codex_window_label(604_800), "Week");
        // Unknown/absent span falls back to the shortest label.
        assert_eq!(codex_window_label(0), "Session");
    }

    #[test]
    fn claude_usage_windows_map_buckets_and_percent() {
        let body = serde_json::json!({
            "five_hour": { "utilization": 6.0, "resets_at": "2026-04-08T18:59:59Z" },
            "seven_day": { "utilization": 35.0, "resets_at": "2026-04-14T16:59:59Z" },
            "extra_usage": { "is_enabled": true },
        });
        let snapshot = claude_usage_windows(&body).expect("windows");
        assert_eq!(snapshot.plan_label, None);
        let labels: Vec<_> = snapshot.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["Session", "Week"]);
        assert!((snapshot.windows[0].used_fraction - 0.06).abs() < 1e-6);
        assert!((snapshot.windows[1].used_fraction - 0.35).abs() < 1e-6);
        assert_eq!(
            snapshot.windows[1].resets_at,
            Some(
                "2026-04-14T16:59:59Z"
                    .parse::<chrono::DateTime<Utc>>()
                    .unwrap()
            )
        );
    }

    #[test]
    fn claude_usage_windows_none_without_any_bucket() {
        // A 200 with only `extra_usage` (no rate windows) is not a snapshot —
        // the UI then says "Usage unavailable" instead of showing nothing.
        assert!(claude_usage_windows(&serde_json::json!({ "extra_usage": {} })).is_none());
        assert!(claude_usage_windows(&serde_json::json!({ "five_hour": {} })).is_none());
    }

    #[test]
    fn cursor_usage_window_derives_percent_from_spend_not_total_percent() {
        // Real payload flavor (observed shape): proto3 JSON with string int64
        // cycle bounds. `totalPercentUsed` (11.53) contradicts the derived
        // 28846/40000 = 72.1% that Cursor's own UI narrates — derive.
        let body = serde_json::json!({
            "billingCycleStart": "1768399334000",
            "billingCycleEnd": "1771077734000",
            "planUsage": {
                "totalSpend": 28846,
                "includedSpend": 23222,
                "bonusSpend": 5624,
                "remaining": 11154,
                "limit": 40000,
                "totalPercentUsed": 11.5384,
            },
            "displayMessage": "You've used 72% of your included usage",
        });
        let window = cursor_usage_window(&body).expect("window");
        assert_eq!(window.label, "Month");
        assert!((window.used_fraction - 0.72115).abs() < 1e-5);
        assert_eq!(
            window.resets_at,
            Some(chrono::DateTime::<Utc>::from_timestamp_millis(1_771_077_734_000).unwrap())
        );
    }

    #[test]
    fn cursor_usage_window_absent_limit_is_unusable_not_zero() {
        // proto3 JSON omits zero-valued fields: an account with no usage-based
        // spend simply lacks `limit` — never render a synthetic 0% bar.
        assert!(cursor_usage_window(&serde_json::json!({ "planUsage": {} })).is_none());
        assert!(cursor_usage_window(&serde_json::json!({ "planUsage": { "limit": 0 } })).is_none());
    }

    #[test]
    fn cursor_usage_window_no_spend_is_zero_percent() {
        let window = cursor_usage_window(&serde_json::json!({
            "billingCycleEnd": 1771077734000i64,
            "planUsage": { "limit": 40000 },
        }))
        .expect("window");
        assert_eq!(window.used_fraction, 0.0);
    }

    #[test]
    fn cursor_auth_parses_and_gates_on_expiry() {
        // The SDK's StoredSdkCredentials shape (credential-store.d.ts, 1.0.28).
        let live = serde_json::json!({
            "version": 1,
            "backendUrl": "https://api2.cursor.sh",
            "apiKey": "key_abc123",
            "apiKeyExpiresAtMs": now_ms() + 86_400_000,
            "email": "dev@example.com",
            "createdAtMs": now_ms() - 1000,
        });
        let detected = parse_cursor_auth(live.clone()).expect("parses");
        assert_eq!(detected.account_key, "dev@example.com");
        assert_eq!(detected.profile.email, "dev@example.com");
        assert_eq!(detected.profile.auth_kind, AgentAuthKind::Oauth);
        assert!(
            detected
                .profile
                .plan
                .as_deref()
                .unwrap()
                .starts_with("Key expires")
        );
        assert!(cursor_key_usable(&live));

        let expired = serde_json::json!({
            "version": 1,
            "apiKey": "key_abc123",
            "apiKeyExpiresAtMs": now_ms() - 1000,
        });
        let detected = parse_cursor_auth(expired.clone()).expect("expired still detects");
        assert_eq!(detected.profile.plan.as_deref(), Some("Key expired"));
        // No email → keyed (and labeled) off the key itself, codex-api-key style.
        assert!(detected.account_key.starts_with("api-key:"));
        assert!(!cursor_key_usable(&expired));

        // No expiry field = never expires.
        assert!(cursor_key_usable(&serde_json::json!({"apiKey": "k"})));
        assert!(parse_cursor_auth(serde_json::json!({"version": 1})).is_none());
    }

    #[test]
    fn cursor_shim_output_scan() {
        let output = concat!(
            "npm warn something unrelated\n",
            "{\"ev\":\"auth-url\",\"url\":\"https://cursor.com/loginDeepControl?challenge=x\"}\n",
        );
        assert_eq!(
            scan_cursor_url(output).as_deref(),
            Some("https://cursor.com/loginDeepControl?challenge=x")
        );
        assert_eq!(scan_cursor_url("no frames here"), None);
        // Only a Cursor https page is ever opened on the requesting device.
        for url in [
            "https://evil.example/loginDeepControl?challenge=x",
            "https://cursor.com.evil.example/loginDeepControl",
            "http://cursor.com/loginDeepControl",
            "https://user@cursor.com/loginDeepControl",
            "https://cursor.com:8443/loginDeepControl",
            "javascript:alert(1)",
        ] {
            let frame = format!("{}\n", serde_json::json!({ "ev": "auth-url", "url": url }));
            assert_eq!(scan_cursor_url(&frame), None, "{url}");
        }
        assert!(
            scan_cursor_url(
                "{\"ev\":\"auth-url\",\"url\":\"https://www.cursor.com/loginDeepControl?c=1\"}\n"
            )
            .is_some()
        );
        assert_eq!(
            scan_shim_fatal("{\"ev\":\"fatal\",\"message\":\"cursor login failed: boom\"}\n")
                .as_deref(),
            Some("cursor login failed: boom")
        );
    }

    #[test]
    fn openai_url_scan() {
        assert_eq!(
            scan_openai_url("open https://auth.openai.com/authorize?x=1 in your browser\n")
                .as_deref(),
            Some("https://auth.openai.com/authorize?x=1")
        );
        assert_eq!(scan_openai_url("nothing here"), None);
        for output in [
            "open https://auth.openai.com.evil.example/authorize?x=1",
            "open https://auth.openai.com@evil.example/authorize?x=1",
            "open https://auth.openai.com:8443/authorize?x=1",
            "open http://auth.openai.com/authorize?x=1",
        ] {
            assert_eq!(scan_openai_url(output), None, "{output}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn noop_browser_script_is_stable_and_executable() {
        let root = tempfile::tempdir().expect("tempdir");
        let path = ensure_noop_browser(root.path()).expect("script");
        assert!(path.ends_with(".noop-browser"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "#!/bin/sh\nexit 0\n"
        );
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(path.metadata().unwrap().permissions().mode() & 0o111 != 0);
        }
        // A second ensure is idempotent (same path, same content).
        assert_eq!(ensure_noop_browser(root.path()), Some(path));
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    fn snapshot() -> UsageSnapshot {
        UsageSnapshot {
            windows: vec![AgentUsageWindow {
                label: "5h".into(),
                used_fraction: 0.4,
                resets_at: None,
            }],
            plan_label: None,
        }
    }

    #[test]
    fn remote_login_tunnels_only_forward_the_redirect_port() {
        let url = "https://auth.openai.com/oauth/authorize?client_id=x\
                   &redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback";
        assert!(tunnel_port_allowed(1455, Some(url)));
        // A port the authorize url doesn't redirect to, a privileged port,
        // or no url at all: refused.
        assert!(!tunnel_port_allowed(22, Some(url)));
        assert!(!tunnel_port_allowed(8080, Some(url)));
        assert!(!tunnel_port_allowed(1455, None));
        let privileged = "https://x/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A80%2Fcb";
        assert!(!tunnel_port_allowed(80, Some(privileged)));
    }

    #[test]
    fn only_401_and_403_count_as_a_rejected_token() {
        assert!(matches!(
            classify_status(401, None),
            ProbeError::Unauthorized { .. }
        ));
        assert!(matches!(
            classify_status(403, None),
            ProbeError::Unauthorized { .. }
        ));
        assert!(matches!(
            classify_status(429, Some(90)),
            ProbeError::RateLimited {
                retry_after_secs: Some(90)
            }
        ));
        assert!(matches!(
            classify_status(503, None),
            ProbeError::Http { status: 503, .. }
        ));
    }

    #[test]
    fn rate_limit_backoff_honours_retry_after_within_bounds() {
        let limited = |secs| ProbeError::RateLimited {
            retry_after_secs: secs,
        };
        assert_eq!(limited(Some(120)).backoff(), Duration::from_secs(120));
        // Clamped: a 0 must not turn into hammering, a day must not stall usage.
        assert_eq!(limited(Some(0)).backoff(), Duration::from_secs(30));
        assert_eq!(limited(Some(86_400)).backoff(), Duration::from_secs(3600));
        assert_eq!(limited(None).backoff(), Duration::from_secs(300));
    }

    #[test]
    fn retry_after_parses_seconds_and_http_dates() {
        let now = Utc::now();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "45".parse().unwrap());
        assert_eq!(retry_after_secs(&headers, now), Some(45));
        let at = (now + chrono::TimeDelta::seconds(120)).to_rfc2822();
        headers.insert(reqwest::header::RETRY_AFTER, at.parse().unwrap());
        let parsed = retry_after_secs(&headers, now).unwrap();
        assert!((119..=120).contains(&parsed));
    }

    #[test]
    fn a_failure_keeps_the_last_good_usage_and_backs_off() {
        let mut entry = UsageEntry::default();
        entry.record(Ok(snapshot()), "creds".into(), 1_000);
        assert!(entry.error.is_none());
        let later = 1_000 + FORCED_MIN_INTERVAL.as_millis() as i64 + 1;
        entry.record(
            Err(ProbeError::RateLimited {
                retry_after_secs: Some(120),
            }),
            "creds".into(),
            later,
        );
        // The meters that were right a minute ago survive the 429.
        assert_eq!(entry.usage, Some(snapshot()));
        assert_eq!(entry.fetched_at, Some(1_000));
        // Inside the Retry-After window nothing re-probes — not even with
        // fresh credentials, since a rate limit isn't about the token.
        let inside = later + 60_000;
        assert!(!entry.probe_due("creds", inside));
        assert!(!entry.probe_due("new-creds", inside));
        assert!(entry.probe_due("creds", later + 121_000));
    }

    #[test]
    fn a_rejected_token_reprobes_once_the_credentials_change() {
        let mut entry = UsageEntry::default();
        entry.record(
            Err(ProbeError::Unauthorized { status: 401 }),
            "old".into(),
            1_000,
        );
        let soon = 1_000 + FORCED_MIN_INTERVAL.as_millis() as i64 + 1;
        assert!(!entry.probe_due("old", soon));
        assert!(entry.probe_due("refreshed", soon));
    }

    #[test]
    fn usage_errors_read_as_reasons() {
        let mut entry = UsageEntry::default();
        entry.record(
            Err(ProbeError::RateLimited {
                retry_after_secs: Some(120),
            }),
            "c".into(),
            0,
        );
        let message = |harness, active, error: &ProbeError| {
            usage_error_message(harness, None, active, error, &entry, 0)
        };
        assert_eq!(
            message(
                HarnessId::ClaudeCode,
                true,
                &ProbeError::RateLimited {
                    retry_after_secs: Some(120)
                }
            )
            .as_deref(),
            Some("Rate limited by Anthropic — retrying in 2m")
        );
        assert_eq!(
            message(
                HarnessId::ClaudeCode,
                false,
                &ProbeError::Unauthorized { status: 401 }
            )
            .as_deref(),
            Some("Signed out — sign in again")
        );
        assert_eq!(
            message(
                HarnessId::Codex,
                false,
                &ProbeError::NoCredentials {
                    why: NoCredentials::Missing
                }
            ),
            None
        );
    }

    #[test]
    fn the_usage_cache_file_round_trips() {
        let mut entry = UsageEntry::default();
        entry.record(Ok(snapshot()), "c".into(), 5);
        let file = UsageCacheFile {
            entries: HashMap::from([("claude-code:acct".to_string(), entry)]),
        };
        let json = serde_json::to_string(&file).unwrap();
        let back: UsageCacheFile = serde_json::from_str(&json).unwrap();
        let entry = &back.entries["claude-code:acct"];
        assert_eq!(entry.usage, Some(snapshot()));
        assert_eq!(entry.fetched_at, Some(5));
        // The fingerprint is a digest, never the credential blob.
        assert!(!json.contains("accessToken"));
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;

    /// Temp homes for every provider; never the real logins or Keychain.
    fn config(root: &Path) -> AgentAccountsConfig {
        AgentAccountsConfig {
            data_dir: root.join("data"),
            codex_home: root.join("codex"),
            cursor_sdk_auth_file: root.join("cursor-sdk").join("auth.json"),
            claude_keychain_service: None,
            antigravity_home: Some(root.join("gemini")),
            antigravity_keychain: false,
            antigravity_runtime: false,
            ..AgentAccountsConfig::isolated(root)
        }
    }

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn loopback_port_reads_only_local_http_redirects() {
        assert_eq!(
            loopback_port(
                "https://auth.openai.com/oauth/authorize?client_id=x\
                 &redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback"
            ),
            Some(1455)
        );
        assert_eq!(
            loopback_port(
                "https://accounts.google.com/o/oauth2/auth?redirect_uri=http://127.0.0.1:51234/"
            ),
            Some(51234)
        );
        // Anthropic's manual page, a remote host, no redirect at all.
        assert_eq!(
            loopback_port(
                "https://claude.ai/oauth/authorize?redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback"
            ),
            None
        );
        assert_eq!(
            loopback_port("https://x.test/?redirect_uri=http://example.com:80/cb"),
            None
        );
        assert_eq!(loopback_port("https://cursor.com/loginDeepControl"), None);
        assert_eq!(loopback_port(""), None);
    }

    #[tokio::test]
    async fn antigravity_login_is_detected_from_settings_and_token_presence() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("gemini");
        let acp = home.join("antigravity-acp");
        // Never signed in.
        assert_eq!(detect_antigravity_login(&home, false).await, None);
        // A first sign-in: the consumer token, no saved method yet.
        write(&acp.join("acp_token.json"), "{}");
        let login = detect_antigravity_login(&home, false).await.unwrap();
        assert_eq!(login.method, "oauth-personal");
        let row = login.account();
        assert_eq!(row.harness, HarnessId::Antigravity);
        assert_eq!(row.display_name.as_deref(), Some("Google account"));
        assert_eq!(row.email, None);
        assert!(row.active && !row.switchable);
        assert!(row.usage_windows.is_empty() && row.usage_error.is_none());
        // Gemini Enterprise keeps its own token file.
        write(
            &acp.join("settings.json"),
            r#"{"auth": {"type": "oauth-business"}}"#,
        );
        assert_eq!(detect_antigravity_login(&home, false).await, None);
        write(&acp.join("acp_business_token.json"), "{}");
        let business = detect_antigravity_login(&home, false).await.unwrap();
        assert_eq!(
            business.account().plan_label.as_deref(),
            Some("Gemini Enterprise")
        );
        // Key-based methods: the saved method is the login.
        write(
            &acp.join("settings.json"),
            r#"{"auth": {"type": "gemini-api-key"}}"#,
        );
        let key = detect_antigravity_login(&home, false).await.unwrap();
        assert_eq!(
            key.account().display_name.as_deref(),
            Some("Gemini API key")
        );
        assert_eq!(key.account().auth_kind, Some(AgentAuthKind::ApiKey));
        // Signed out: the method stays, the Google token is gone.
        write(
            &acp.join("settings.json"),
            r#"{"auth": {"type": "oauth-personal"}}"#,
        );
        std::fs::remove_file(acp.join("acp_token.json")).unwrap();
        assert_eq!(detect_antigravity_login(&home, false).await, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_antigravity_cli_answers_for_its_own_login() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("gemini");
        let cli = tmp.path().join("agy");
        let answer = |script: &str| {
            std::fs::write(&cli, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
            halterio_harness::acp::forget_antigravity_sign_in_status();
        };
        answer(
            "[ \"$1\" = models ] || exit 2; echo 'Fetching available models...'; \
             echo 'Error: Please sign in to view available models.' >&2; exit 1",
        );
        assert_eq!(detect_antigravity_cli_login(&home, &cli).await, None);

        answer("[ \"$1\" = models ] || exit 2; echo gemini-3.1-pro");
        let login = detect_antigravity_cli_login(&home, &cli).await.unwrap();
        assert_eq!(login.method, "oauth-personal");

        // offline: neither answer, so the row stays
        answer("echo 'Error: dial tcp: network is unreachable' >&2; exit 1");
        assert!(detect_antigravity_cli_login(&home, &cli).await.is_some());

        // the CLI's settings, not the server's, name the method
        write(
            &home.join("antigravity-acp/settings.json"),
            r#"{"auth": {"type": "oauth-business"}}"#,
        );
        write(
            &home.join("antigravity-cli/settings.json"),
            r#"{"auth": {"type": "gemini-api-key"}}"#,
        );
        answer("echo 'Error: Please sign in to view available models.'; exit 1");
        let key = detect_antigravity_cli_login(&home, &cli).await.unwrap();
        assert_eq!(key.method, "gemini-api-key");
    }

    #[tokio::test]
    async fn the_list_shows_the_live_antigravity_login_as_one_active_row() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path());
        let accounts = AgentAccounts::new(config.clone());
        let listed = |snapshot: &AgentAccountsSnapshot| {
            snapshot
                .accounts
                .iter()
                .filter(|a| a.harness == HarnessId::Antigravity)
                .cloned()
                .collect::<Vec<_>>()
        };
        assert!(listed(&accounts.list(false).await.unwrap()).is_empty());
        write(
            &config
                .antigravity_home
                .as_ref()
                .unwrap()
                .join("antigravity-acp/acp_token.json"),
            "{}",
        );
        let rows = listed(&accounts.list(true).await.unwrap());
        assert_eq!(rows.len(), 1);
        assert!(rows[0].active && !rows[0].switchable);
        // The live login can't be forgotten out from under the agent.
        assert!(
            accounts
                .forget(HarnessId::Antigravity, &rows[0].id)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_relayed_callback_reaches_only_the_requesters_login_port() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let tmp = tempfile::tempdir().unwrap();
        let routes = halterio_preview::login::CallbackRoutes::default();
        let accounts = AgentAccounts::with_callback_routes(config(tmp.path()), routes.clone());
        // The CLI's loopback listener, waiting for the browser.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cli = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            socket
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: https://example.com/done\r\n\r\n")
                .await
                .unwrap();
            request
        });
        routes.register("login-1", port, "phone", Duration::from_secs(60));
        // Another device, an unknown login, or a request that isn't a plain
        // path go nowhere.
        for (login, requester, path) in [
            ("login-1", "laptop", "/callback"),
            ("login-2", "phone", "/callback"),
            ("login-1", "phone", "/callback HTTP/1.1\r\nX: y"),
            ("login-1", "phone", "http://evil/"),
        ] {
            let refused = accounts.relay_callback(login, requester, path).await;
            assert!(refused.is_err(), "{login} {requester} {path:?}");
        }
        // The phone's relay lands on the CLI exactly as the browser would.
        let relayed = accounts
            .relay_callback("login-1", "phone", "/callback?code=abc&state=xyz")
            .await
            .unwrap();
        assert_eq!(relayed.status, 302);
        assert_eq!(
            relayed.location.as_deref(),
            Some("https://example.com/done")
        );
        let request = cli.await.unwrap();
        assert!(request.starts_with("GET /callback?code=abc&state=xyz HTTP/1.1\r\n"));
    }
}
