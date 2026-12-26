//! Cloud device + credential vault wire types (docs/design/cloud-device.md).
//!
//! Cloud is a place a session can run: the checkout picker offers it for any
//! project whose GitHub repository the Halterio GitHub App reaches. Each session
//! run there gets its own sandbox, which clones the repository, hosts an
//! ordinary engine as a hidden *session device*, sleeps when idle and wakes
//! when the chat is sent to. The account has one logical Cloud device id —
//! never a machine, never listed — that its provider connections are
//! authorized for. These types cover what a laptop needs to manage that: the
//! account and its sessions (owned by the edge's CloudAccount DO), the
//! vault-held provider connections, and the repositories Cloud reaches.

use serde::{Deserialize, Serialize};

use crate::cloud_providers::CloudProviderState;
use crate::cloud_use::CloudUse;

/// `Device::platform` of the logical Cloud device and of every session
/// device's engine.
pub const CLOUD_PLATFORM: &str = "cloud";

/// Device ids minted by the edge for Cloud devices (logical and session)
/// carry this prefix.
pub const CLOUD_DEVICE_PREFIX: &str = "cloud-";

/// Capability the logical Cloud device's registry row carried (earlier
/// builds listed it). It has no engine: never dial or forward to it.
pub const CLOUD_ACCOUNT_CAPABILITY: &str = "cloud-account";

/// Capability on a session device's row: an engine in one session's sandbox.
/// Device lists hide these; the logical Cloud device stands for them.
pub const CLOUD_SESSION_CAPABILITY: &str = "cloud-session";

/// Harnesses a Cloud device offers in v1 (wire `HarnessId` names).
pub const CLOUD_HARNESSES: &[&str] = &["codex", "claude-code"];

/// A Cloud session machine's own setup steps — started or woke, cloned the
/// project, checked out the session branch — shown as tool chips that open
/// the first answer after it boots: `ToolCall::Unknown { name, input }` whose
/// input carries this key (`"start"`, `"wake"`, `"clone"`, `"branch"`).
pub const CLOUD_SETUP_KEY: &str = "cloudSetup";

/// The setup step a tool call records, if it is one ([`CLOUD_SETUP_KEY`]).
pub fn cloud_setup_step(call: &crate::ToolCall) -> Option<&str> {
    match call {
        crate::ToolCall::Unknown {
            input: Some(input), ..
        } => input.get(CLOUD_SETUP_KEY)?.as_str(),
        _ => None,
    }
}

const CLOUD_SETUP_ENTRY_SUFFIX: &str = ".cloud-setup";

/// The assistant entry holding the setup steps of the machine that
/// `message_id` brought up. The sender's placeholder chip ("Starting a Cloud
/// machine") uses the same entry id and [`cloud_setup_part_id`]`(.., "machine")`,
/// so the machine's own entry replaces it in place.
pub fn cloud_setup_entry_id(message_id: &str) -> String {
    format!("{message_id}{CLOUD_SETUP_ENTRY_SUFFIX}")
}

/// The message a [`cloud_setup_entry_id`] belongs to.
pub fn cloud_setup_message_id(entry_id: &str) -> Option<&str> {
    entry_id.strip_suffix(CLOUD_SETUP_ENTRY_SUFFIX)
}

/// One setup chip of that entry: `slot` is `machine` (start or wake),
/// `clone` or `branch`.
pub fn cloud_setup_part_id(message_id: &str, slot: &str) -> String {
    format!("{message_id}.cloud-{slot}")
}

pub fn is_cloud_device(device_id: &str, platform: &str) -> bool {
    platform == CLOUD_PLATFORM || device_id.starts_with(CLOUD_DEVICE_PREFIX)
}

/// Lifecycle state of the Cloud account (`Off` · `Ready` · `Deleting` ·
/// `Error`) or of one session's sandbox (any).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudState {
    /// Account: never enabled (or deleted). Session: no sandbox.
    #[default]
    Off,
    /// Session sandbox being created, the engine installed, the repo cloned.
    Provisioning,
    /// Session waking from sleep.
    Starting,
    /// Account enabled / session engine online.
    Ready,
    /// Session sandbox stopped; wakes when the chat is sent to.
    Sleeping,
    /// Session going to sleep.
    Stopping,
    /// Being deleted.
    Deleting,
    /// Last lifecycle step failed; see `error` / `failed_action`.
    Error,
}

/// `CloudStatus` / `CloudEnable` / `CloudDelete` reply: the account.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    pub state: CloudState,
    /// The logical Cloud device's id, once Cloud is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// User-facing description of the last failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Which lifecycle action failed (`enable` · `wake` · `sleep` · `delete`),
    /// so a Retry can repeat exactly that action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_action: Option<String>,
    /// Unix ms of the most recent activity of any session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    /// Sessions whose sandbox is currently running.
    #[serde(default)]
    pub awake_sessions: u32,
    /// Most sessions that may be awake at once, at an older edge.
    #[serde(default)]
    pub max_awake_sessions: u32,
    /// False when this account cannot use Cloud (edge not configured, signed
    /// out, local-only profile). The UI hides the enable button then.
    #[serde(default)]
    pub available: bool,
    /// Whether a cloud provider is connected. `None` from an edge that
    /// predates providers, which blocks nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<CloudProviderState>,
    /// How agents use Cloud, how many machines run, and the warning. `None`
    /// from an older edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#use: Option<CloudUse>,
}

/// One Cloud session: a top-level chat run on Cloud and its sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSession {
    pub chat_id: String,
    /// The session device hosting the chat (the chat row's `deviceId`).
    pub device_id: String,
    /// The project (on whichever device) the chat belongs to.
    pub space_id: String,
    /// The GitHub repository the machine cloned (`owner/name`) and where.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub state: CloudState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_action: Option<String>,
    /// A message waits for it while agents run as many machines as the person
    /// lets them: the edge's words. It starts by itself once there is room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    pub created_at: i64,
}

/// `CloudSessions` reply.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSessions {
    #[serde(default)]
    pub sessions: Vec<CloudSession>,
    #[serde(default)]
    pub available: bool,
}

/// A size a Cloud computer may be.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineSize {
    /// `default` · `large` · `xlarge`.
    pub id: String,
    pub vcpu: u32,
    pub memory_gb: u32,
    /// Always 1: older apps multiplied the plan's hours by it, and can't
    /// read a size without it.
    #[serde(default = "one")]
    pub rate: f64,
    /// What the provider asks for it: "$0.036 an hour".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
}

fn one() -> f64 {
    1.0
}

impl MachineSize {
    /// "8 cores, 16 GB".
    pub fn label(&self) -> String {
        format!("{} cores, {} GB", self.vcpu, self.memory_gb)
    }
}

/// A Cloud computer (docs/design/cloud-computer.md): a persistent machine the
/// person adds in their own cloud provider account, reached over Direct Link like any paired
/// computer. The edge's `CloudAccount` owns it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudComputer {
    /// `cc-{uuid}`.
    pub id: String,
    /// "Cloud computer", "Cloud computer 2", …
    pub name: String,
    /// `provisioning` · `ready` · `stopping` · `stopped` · `starting` ·
    /// `updating` · `deleting` · `error`.
    pub state: String,
    /// Machine size: `default` · `large` · `xlarge`.
    pub machine: String,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_action: Option<String>,
    /// Its Direct Link address (`wss://…`), once Halterio runs on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Its engine's device id, once paired: the paired host it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// The Halterio release it runs, as its last install reported. `None`
    /// for one not started since the edge began recording it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// While it's stopped: since when (Unix ms). `None` while it runs, and
    /// from an edge that doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<i64>,
    /// Days after `stopped_at` its provider deletes the disk (HC5). `None`
    /// when it keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_disk_days: Option<u32>,
    /// The cloud provider it runs at (`CloudProviderInfo::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The person's connection whose account it is in
    /// (`CloudProviderConnection::id`). `None` for one made on Halterio's own
    /// account, before people connected theirs: nothing the person connects
    /// or disconnects stands in its way, and only the edge knows whether it
    /// still starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    /// Made with the person's sign-ins at the provider
    /// ([`CloudUse::provider_sign_ins`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_ins: bool,
    /// Whether it has a screen to show ([`Self::has_screen`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<bool>,
    /// Only on the answer to adding or starting it: many machines run now,
    /// in the edge's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl CloudComputer {
    /// Whole days it has been stopped at `now_ms`, while it's stopped and
    /// the edge said since when.
    pub fn stopped_days(&self, now_ms: i64) -> Option<i64> {
        if self.state != "stopped" {
            return None;
        }
        let since = self.stopped_at?;
        Some(now_ms.saturating_sub(since).max(0) / 86_400_000)
    }

    /// Whether its desktop and browser can be watched. True unless the edge
    /// says not: one that doesn't say is from when every computer had one.
    pub fn has_screen(&self) -> bool {
        self.screen != Some(false)
    }

    /// Running, so it can be paired with and dialed.
    pub fn is_ready(&self) -> bool {
        self.state == "ready"
    }

    /// A lifecycle step is in flight.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.state.as_str(),
            "provisioning" | "starting" | "updating" | "stopping" | "deleting"
        )
    }

    /// Running, and an update would move it to `latest`: its version is
    /// older, or unknown (a machine not started since versions were
    /// recorded). Nothing to offer while the latest release is unknown.
    pub fn can_update_to(&self, latest: Option<&str>) -> bool {
        let Some(latest) = latest else {
            return false;
        };
        self.is_ready()
            && self
                .version
                .as_deref()
                .is_none_or(|version| release_order(version, latest).is_lt())
    }
}

/// Orders two release versions (`0.5.0`, `0.5.1-rc.1`): by their numeric
/// `major.minor.patch`, a pre-release before its release. Versions that don't
/// parse compare as text, so a different one still reads as not equal.
pub fn release_order(a: &str, b: &str) -> std::cmp::Ordering {
    fn parse(v: &str) -> Option<([u64; 3], Option<&str>)> {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = match v.split_once(['-', '+']) {
            Some((core, rest)) if v.as_bytes()[core.len()] == b'-' => (core, Some(rest)),
            Some((core, _)) => (core, None),
            None => (v, None),
        };
        let mut parts = core.split('.');
        let mut out = [0u64; 3];
        for slot in &mut out {
            *slot = parts.next()?.parse().ok()?;
        }
        parts.next().is_none().then_some((out, pre))
    }
    match (parse(a), parse(b)) {
        (Some((ca, pa)), Some((cb, pb))) => ca.cmp(&cb).then_with(|| match (pa, pb) {
            (None, None) => std::cmp::Ordering::Equal,
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => x.cmp(y),
        }),
        _ => a.cmp(b),
    }
}

/// What a Cloud computer's screen page shows (docs/design/cloud-computer.md,
/// "Watching the screen"): the whole Linux desktop, or only its browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenView {
    Desktop,
    Browser,
}

impl ScreenView {
    /// The wire word, `desktop` or `browser`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Browser => "browser",
        }
    }
}

/// `CloudComputerScreen` reply: a page that plays the computer's screen.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudComputerScreen {
    pub view: ScreenView,
    /// An `https` page carrying a short-lived secret: load it, never log,
    /// store or show it.
    pub url: String,
    /// Unix ms after which the page can no longer be opened. A stream that
    /// is already playing keeps going; a reload needs a new page.
    pub expires_at: i64,
}

impl std::fmt::Debug for CloudComputerScreen {
    /// Without the URL, so a log line or a panic never carries the secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudComputerScreen")
            .field("view", &self.view)
            .field("url", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `CloudComputers` reply.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudComputers {
    #[serde(default)]
    pub computers: Vec<CloudComputer>,
    /// How many a person may have, at an older edge. One that sends
    /// [`Self::r#use`] sets no limit: there it only says, at 0,
    /// that there is nothing to make them on.
    #[serde(default)]
    pub limit: u32,
    /// The sizes a new one may be at the default provider, smallest first.
    /// Empty from an edge that doesn't say (then a new one is `default`).
    #[serde(default)]
    pub machines: Vec<MachineSize>,
    /// The release a start or an update installs, when the edge could read
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    /// How agents use Cloud. `None` from an older edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#use: Option<CloudUse>,
    #[serde(default)]
    pub available: bool,
}

impl CloudComputers {
    /// As many as an older edge allows. No edge that has the setting stops a
    /// person adding one.
    pub fn is_full(&self) -> bool {
        self.r#use.is_none() && self.computers.len() >= self.limit as usize
    }
}

/// Credentials the vault can hold. Subscription logins (Claude, ChatGPT) are
/// not among them: a harness signs itself in on the machine where it runs
/// (docs/design/agent-sign-in.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VaultProvider {
    /// GitHub App user token (device flow).
    Github,
    /// The user's own Anthropic API key (Claude Code).
    AnthropicKey,
    /// The user's own OpenAI API key (Codex).
    OpenaiKey,
}

impl VaultProvider {
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == value)
    }

    pub const ALL: [VaultProvider; 3] = [
        VaultProvider::Github,
        VaultProvider::AnthropicKey,
        VaultProvider::OpenaiKey,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            VaultProvider::Github => "github",
            VaultProvider::AnthropicKey => "anthropic-key",
            VaultProvider::OpenaiKey => "openai-key",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultConnectionStatus {
    #[default]
    Connected,
    /// The provider rejected the stored grant; reconnect from a laptop.
    NeedsReconnect,
}

/// One provider connection held by the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConnection {
    pub provider: VaultProvider,
    pub status: VaultConnectionStatus,
    /// Device ids allowed to request grants for this connection.
    #[serde(default)]
    pub authorized_devices: Vec<String>,
    /// Display label: account email / GitHub login / key suffix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub updated_at: i64,
    /// How many logins the provider holds.
    #[serde(default)]
    pub accounts: u32,
    /// Whether one of them is active (grants come from it).
    #[serde(default)]
    pub has_active: bool,
}

/// The `targetDeviceId` the Providers page uses for Cloud: account calls
/// (list, switch, forget, sign in) aimed at it are answered by this device's
/// engine from the vault — Cloud's logins live there, not on a machine.
pub const CLOUD_ACCOUNTS_DEVICE: &str = "cloud";

/// One stored login of a vault provider (`edge/vault/src/api.ts`
/// `VaultAccountView`). A provider holds any number; grants come from the
/// active one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultAccount {
    pub slot: String,
    pub status: VaultConnectionStatus,
    pub active: bool,
    /// `oauth` · `setup-token` · `api-key` · `github`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default)]
    pub authorized_devices: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// A device enrolled with the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultDevice {
    pub device_id: String,
    /// `laptop` | `cloud`.
    pub kind: String,
    pub enrolled_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
    /// A Cloud session machine's account device (the logical Cloud device).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

/// `VaultStatus` reply.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    /// Connections of the providers this build knows; any other (a vault from
    /// before subscription logins left it still lists `claude` / `codex`) is
    /// skipped rather than failing the whole status.
    #[serde(default, deserialize_with = "known_connections")]
    pub connections: Vec<VaultConnection>,
    #[serde(default)]
    pub devices: Vec<VaultDevice>,
    /// False when the account can't reach the vault (signed out, local
    /// profile, vault not deployed).
    #[serde(default)]
    pub available: bool,
    /// Where the user installs the Halterio GitHub App on accounts and
    /// repositories — Cloud sessions reach only those.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_install_url: Option<String>,
}

fn known_connections<'de, D>(deserializer: D) -> Result<Vec<VaultConnection>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

/// `GithubConnectStart` reply: show `user_code`, open `verification_uri`,
/// then call `GithubConnectPoll {flowId}` every `interval_secs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubDeviceFlow {
    pub flow_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval_secs: u64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GithubConnectState {
    /// Keep polling.
    Pending,
    /// Stored in the vault.
    Connected,
    /// Denied, expired, or failed; start again.
    Failed,
}

/// `GithubConnectPoll` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubConnectProgress {
    pub state: GithubConnectState,
    /// GitHub login once connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One repository from `ListGithubRepos`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubRepo {
    /// `owner/name`.
    pub full_name: String,
    pub clone_url: String,
    pub default_branch: String,
    pub private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Unix ms of the last push, for sorting.
    #[serde(default)]
    pub pushed_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_wire_names_match_the_vault() {
        for provider in VaultProvider::ALL {
            let wire = serde_json::to_value(provider).unwrap();
            assert_eq!(wire, serde_json::Value::String(provider.as_str().into()));
        }
    }

    #[test]
    fn subscription_logins_are_no_vault_provider() {
        assert_eq!(VaultProvider::parse("claude"), None);
        assert_eq!(VaultProvider::parse("codex"), None);
        assert_eq!(
            VaultProvider::parse("anthropic-key"),
            Some(VaultProvider::AnthropicKey)
        );
        // A vault from before still lists them: the status reads without them.
        let status: VaultStatus = serde_json::from_value(serde_json::json!({
            "available": true,
            "connections": [
                {"provider": "claude", "status": "connected", "updatedAt": 1},
                {"provider": "github", "status": "connected", "updatedAt": 2},
                {"provider": "codex", "status": "needsReconnect", "updatedAt": 3}
            ]
        }))
        .unwrap();
        assert_eq!(status.connections.len(), 1);
        assert_eq!(status.connections[0].provider, VaultProvider::Github);
    }

    #[test]
    fn status_defaults_tolerate_missing_fields() {
        let status: CloudStatus = serde_json::from_str(r#"{"state":"sleeping"}"#).unwrap();
        assert_eq!(status.state, CloudState::Sleeping);
        assert!(!status.available);
    }

    #[test]
    fn release_versions_order_numerically_with_prereleases_first() {
        use std::cmp::Ordering::*;
        assert_eq!(release_order("0.4.0", "0.5.0"), Less);
        assert_eq!(release_order("0.10.0", "0.9.9"), Greater);
        assert_eq!(release_order("0.5.0", "0.5.0"), Equal);
        assert_eq!(release_order("0.5.0-rc.1", "0.5.0"), Less);
        assert_eq!(release_order("0.5.0+build.7", "0.5.0"), Equal);
        assert_eq!(release_order("v0.5.1", "0.5.0"), Greater);
        assert_ne!(release_order("nightly", "0.5.0"), Equal);
    }

    #[test]
    fn a_stopped_computer_counts_whole_days_since_it_stopped() {
        const DAY: i64 = 86_400_000;
        let list: CloudComputers = serde_json::from_str(
            r#"{"computers":[{"id":"cc-1","name":"Cloud computer","state":"stopped","machine":"default","createdAt":1,"stoppedAt":1000}],"limit":1}"#,
        )
        .unwrap();
        let stopped = &list.computers[0];
        assert_eq!(stopped.stopped_at, Some(1000));
        assert_eq!(stopped.stopped_days(1000 + 7 * DAY - 1), Some(6));
        assert_eq!(stopped.stopped_days(1000 + 7 * DAY), Some(7));
        // A clock behind the edge's never reads as negative.
        assert_eq!(stopped.stopped_days(0), Some(0));
        let running = CloudComputer {
            state: "ready".into(),
            stopped_at: Some(1000),
            ..Default::default()
        };
        assert_eq!(running.stopped_days(1000 + 20 * DAY), None);
        // An edge that doesn't say.
        let older: CloudComputer = serde_json::from_str(
            r#"{"id":"cc-1","name":"Cloud computer","state":"stopped","machine":"default","createdAt":1}"#,
        )
        .unwrap();
        assert_eq!(older.stopped_days(1000 + 20 * DAY), None);
    }

    #[test]
    fn a_running_computer_behind_the_latest_release_can_update() {
        let computer = |state: &str, version: Option<&str>| CloudComputer {
            id: "cc-1".into(),
            state: state.into(),
            version: version.map(str::to_owned),
            ..Default::default()
        };
        assert!(computer("ready", Some("0.4.0")).can_update_to(Some("0.5.0")));
        assert!(computer("ready", None).can_update_to(Some("0.5.0")));
        assert!(!computer("ready", Some("0.5.0")).can_update_to(Some("0.5.0")));
        assert!(!computer("ready", Some("0.6.0")).can_update_to(Some("0.5.0")));
        assert!(!computer("ready", Some("0.4.0")).can_update_to(None));
        assert!(!computer("stopped", Some("0.4.0")).can_update_to(Some("0.5.0")));
        assert!(!computer("updating", Some("0.4.0")).can_update_to(Some("0.5.0")));
        assert!(computer("updating", None).is_busy());
        let list: CloudComputers = serde_json::from_str(
            r#"{"computers":[{"id":"cc-1","name":"Cloud computer","state":"ready","machine":"default","createdAt":1,"version":"0.4.0"}],"limit":1,"latestVersion":"0.5.0"}"#,
        )
        .unwrap();
        assert_eq!(list.latest_version.as_deref(), Some("0.5.0"));
        assert!(list.computers[0].can_update_to(list.latest_version.as_deref()));
        // An edge that doesn't say which sizes names none.
        assert!(list.machines.is_empty());
    }

    #[test]
    fn providers_words_are_optional_and_the_old_ones_are_skipped() {
        // An edge from before providers: plans, credits, no provider.
        let old: CloudComputers = serde_json::from_str(
            r#"{"computers":[{"id":"cc-1","name":"Cloud computer","state":"stopped","machine":"default","createdAt":1}],
                "limit":2,"plan":"max","machines":[{"id":"large","vcpu":8,"memoryGb":16,"rate":2}]}"#,
        )
        .unwrap();
        let computer = &old.computers[0];
        assert!(computer.has_screen());
        assert_eq!(
            (&computer.provider, computer.stopped_disk_days),
            (&None, None)
        );
        assert_eq!(old.machines[0].label(), "8 cores, 16 GB");
        assert_eq!(old.machines[0].price, None);
        let status: CloudStatus =
            serde_json::from_str(r#"{"state":"ready","available":true,"credits":0}"#).unwrap();
        assert_eq!(status.provider, None);

        let new: CloudComputers = serde_json::from_str(
            r#"{"computers":[{"id":"cc-1","name":"Cloud computer","state":"stopped","machine":"default","createdAt":1,
                "provider":"sprites","screen":false,"stoppedDiskDays":14}],
                "limit":4,"machines":[{"id":"default","vcpu":4,"memoryGb":8,"rate":1,"price":"$0.036 an hour"}]}"#,
        )
        .unwrap();
        let computer = &new.computers[0];
        assert!(!computer.has_screen());
        assert_eq!(computer.provider.as_deref(), Some("sprites"));
        assert_eq!(computer.stopped_disk_days, Some(14));
        // Older apps read a size only with its `rate`.
        let size = serde_json::to_value(&new.machines[0]).unwrap();
        assert_eq!(size["rate"], 1.0);
        assert_eq!(size["price"], "$0.036 an hour");
        let status: CloudStatus =
            serde_json::from_str(r#"{"state":"off","provider":"needsReconnect"}"#).unwrap();
        assert_eq!(status.provider, Some(CloudProviderState::NeedsReconnect));
    }
}
