//! Agent-side wire types: harness identity, run requests, streaming events, tool calls.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessId {
    ClaudeCode,
    Codex,
    Cursor,
    /// Cognition's Devin agent, driven over ACP (`devin acp`).
    Devin,
    /// xAI's Grok Build agent, driven over ACP (`grok agent stdio`).
    Grok,
    /// Nous Research's Hermes Agent, driven over ACP (`hermes acp`).
    Hermes,
    /// The Pi coding agent (pi.dev), driven over its native JSONL RPC protocol.
    Pi,
    /// SST's opencode agent, driven natively over its own HTTP/SSE server
    /// protocol (`opencode serve` — the same wire the opencode desktop app
    /// speaks).
    Opencode,
    /// google's antigravity agent over acp (its CLI as `agy acp`, installed from
    /// its pinned release archive).
    Antigravity,
    /// GitHub's Copilot CLI, driven over ACP (`copilot --acp`).
    Copilot,
    /// oh-my-pi (`omp`, can1357's fork of Pi), driven over its own ACP server
    /// (`omp acp`).
    OhMyPi,
    /// Test harness; never shown in production pickers.
    Mock,
}

impl HarnessId {
    /// Every harness, in declaration order.
    pub const ALL: [HarnessId; 12] = [
        HarnessId::ClaudeCode,
        HarnessId::Codex,
        HarnessId::Cursor,
        HarnessId::Devin,
        HarnessId::Grok,
        HarnessId::Hermes,
        HarnessId::Pi,
        HarnessId::Opencode,
        HarnessId::Antigravity,
        HarnessId::Copilot,
        HarnessId::OhMyPi,
        HarnessId::Mock,
    ];

    /// The wire slug (`claude-code`, `codex`, ...) — what serde writes.
    pub fn as_str(self) -> &'static str {
        match self {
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

    /// Inverse of [`Self::as_str`]; `None` for a slug this build does not know.
    pub fn from_slug(slug: &str) -> Option<HarnessId> {
        Self::ALL.into_iter().find(|id| id.as_str() == slug)
    }
}

/// Durable user preference for one agent's independently-installed CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessUpdatePolicy {
    /// Check and surface an update, but never mutate the installation without
    /// an explicit action.
    #[default]
    Notify,
    /// Apply a discovered update after the harness execution gate becomes idle.
    AutoWhenIdle,
    /// Do not probe or update this harness.
    Off,
}

/// Best-effort classification of the installation that owns an agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessInstallSource {
    Npm,
    Homebrew,
    Cargo,
    Vendor,
    ManagedByHalterio,
    #[default]
    Unknown,
}

/// The externally visible harness-update state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessUpdatePhase {
    Dormant,
    Checking,
    Current,
    Available,
    WaitingForIdle,
    Preparing,
    Downloading,
    Installing,
    Verifying,
    Updated,
    ManualActionRequired,
    Failed,
}

/// Real provider progress only. An absent value means the UI must render an
/// indeterminate activity indicator rather than inventing a percentage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdateProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdateFailure {
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    /// What failed: looking for a release, or installing one. An engine that
    /// predates the field only ever reported failed checks.
    #[serde(default)]
    pub kind: HarnessUpdateFailureKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessUpdateFailureKind {
    /// The version probe or release lookup failed; checking again retries.
    #[default]
    Check,
    /// The updater or its verification failed; the release is still known,
    /// so the update itself can be retried.
    Install,
}

/// One row in the device-local harness-update stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdateStatus {
    pub harness: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default)]
    pub source: HarnessInstallSource,
    #[serde(default)]
    pub policy: HarnessUpdatePolicy,
    pub phase: HarnessUpdatePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<HarnessUpdateProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<HarnessUpdateFailure>,
    /// Whether this device can safely apply the update without guessing which
    /// package manager owns the installation. Older engines omit this field,
    /// so clients must default to the conservative read-only behavior.
    #[serde(default)]
    pub can_apply: bool,
    /// Provider command shown when mutation cannot be safely automated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_command: Option<String>,
}

impl HarnessUpdateStatus {
    /// Update notices describe discovered releases or an update in progress.
    /// Manual checks remain available in Settings without implying that a
    /// newer release exists.
    pub fn show_update_notice(&self) -> bool {
        matches!(
            self.phase,
            HarnessUpdatePhase::Available
                | HarnessUpdatePhase::WaitingForIdle
                | HarnessUpdatePhase::Preparing
                | HarnessUpdatePhase::Downloading
                | HarnessUpdatePhase::Installing
                | HarnessUpdatePhase::Verifying
                | HarnessUpdatePhase::Updated
                | HarnessUpdatePhase::Failed
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningLevel {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
    /// Legacy: xhigh + Claude's ultracode setting. Ultracode is the
    /// `ultracode` model option now (a switch beside any effort); no catalog
    /// offers this level, but saved picks, older clients and agents may
    /// still send it, and harnesses keep honoring it.
    Ultracode,
    /// Prompt-prefix driven (Claude).
    Ultrathink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxLevel {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

/// Set in [`RunRequest::env`] by the HOST engine on a run whose level is a
/// promise it must keep: an automation run, whose "Read only" or "Can edit"
/// profile the person chose for unattended work. Other chats carry
/// `workspace-write` as a plain default and keep running unrestricted.
/// `env` never rides the wire, so only the host can set it.
pub const SANDBOX_ENFORCED_ENV: &str = "HALTERIO_SANDBOX_ENFORCED";

/// Set in [`RunRequest::env`] by the HOST engine on an enforced run
/// ([`RunRequest::enforced_sandbox`]): the paths the agent may not read,
/// one per line. The engine's own data folder (the account session, this
/// computer's identity key, the IPC tokens, project variables) minus the
/// checkouts kept there. A harness adds the person's credential folders
/// itself and never hands this variable to the agent. Host-only like every
/// `env` entry.
pub const SANDBOX_DENY_READ_ENV: &str = "HALTERIO_SANDBOX_DENY_READ";

/// Set in [`RunRequest::env`] by the HOST engine when the person chose to
/// run without the settings the project brings for its agent (hooks, MCP
/// servers). Host-only like every `env` entry.
pub const PROJECT_SETTINGS_OFF_ENV: &str = "HALTERIO_PROJECT_SETTINGS_OFF";

impl RunRequest {
    /// Whether the agent starts with the person's own settings only
    /// ([`PROJECT_SETTINGS_OFF_ENV`]).
    pub fn project_settings_off(&self) -> bool {
        self.env.contains_key(PROJECT_SETTINGS_OFF_ENV)
    }

    /// The level a harness must hold this run to, or `None` when it runs
    /// unrestricted. "Read only" is always kept (the phone and web apps offer
    /// it for any chat); "Can edit" only when the host marked the run
    /// ([`SANDBOX_ENFORCED_ENV`]).
    pub fn enforced_sandbox(&self) -> Option<SandboxLevel> {
        match self.sandbox {
            SandboxLevel::ReadOnly => Some(SandboxLevel::ReadOnly),
            SandboxLevel::WorkspaceWrite if self.env.contains_key(SANDBOX_ENFORCED_ENV) => {
                Some(SandboxLevel::WorkspaceWrite)
            }
            _ => None,
        }
    }
}

impl SandboxLevel {
    /// The narrower of two levels (Read only < Can edit < Full access).
    pub fn narrowest(self, other: SandboxLevel) -> SandboxLevel {
        fn rank(level: SandboxLevel) -> u8 {
            match level {
                SandboxLevel::ReadOnly => 0,
                SandboxLevel::WorkspaceWrite => 1,
                SandboxLevel::DangerFullAccess => 2,
            }
        }
        if rank(other) < rank(self) { other } else { self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SteeringMode {
    /// Steer delivered at the next step boundary within the live turn.
    StepBoundary,
    /// Steer delivered only between turns.
    TurnBoundary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub label: String,
    /// Short tagline rendered under the name in the model picker (11px muted),
    /// mirroring the Electron app's `ModelInfo.description`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default)]
    pub options: Vec<ModelOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub choices: Vec<ModelOptionChoice>,
    pub default_choice: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOptionChoice {
    pub id: String,
    pub label: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub prompt: String,
    /// The harness picked at send time. Rides the command plane so
    /// claim-on-first-command (chat row still in flight on the registry
    /// channel) dispatches — and records — the picked harness instead of the
    /// engine default. Additive + serde-defaulted for wire compat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    /// Harness-specific option selections (option id -> choice id), JSON round-tripped.
    #[serde(default)]
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub cwd: String,
    pub sandbox: SandboxLevel,
    #[serde(default)]
    pub auto_approve: bool,
    /// Harness-native session id to resume, if any.
    pub resume: Option<String>,
    /// Absolute paths of image attachments already staged on the run device
    /// (composer uploads: UploadChunk/UploadCommit → durable path). The same
    /// paths also ride the prompt text as `Attached images (local files …)`
    /// refs (halterio's `withAttachments` transport — that's what persists in the
    /// doc); this field additionally lets a harness inline the bytes as image
    /// content blocks. Additive + serde-defaulted for wire compat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Host-side isolated-worktree creation (see [`WorktreeSpec`]): when set,
    /// the HOST materializes the worktree at command-drain time and runs there
    /// instead of `cwd`. Additive + serde-defaulted for wire compat — an old
    /// host ignores it and runs in `cwd` (the repo's main checkout).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeSpec>,
    /// Halterio's own MCP server, injected by the HOST engine as it starts the
    /// run: the `halterio mcp` subcommand of this same binary, pointed at the
    /// engine's loopback IPC and stamped with the originating chat so the
    /// agent can spawn, read, and message side chats. Additive +
    /// serde-defaulted — an old host leaves it unset and the agent simply has
    /// no Halterio tools; title runs never carry it.
    ///
    /// Never read from the wire (security audit 2026-12-05, RC-1): an MCP
    /// server is a program the agent starts before any tool call, so a
    /// sender naming one could run anything on the host. Whatever a sender
    /// puts here is dropped, and the host stamps its own.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpServer>,
    /// Host-resolved environment for the spawned agent process (credential
    /// broker secrets on a Cloud device: `CODEX_HOME`, `GH_TOKEN`,
    /// `ANTHROPIC_API_KEY`, …). Filled by the HOST right before the request
    /// reaches the harness; every driver applies it to the child it spawns.
    /// `serde(skip)` in BOTH directions: secrets must never ride the command
    /// plane, the session doc, the run journal, or a log line — and a remote
    /// sender can never inject environment into a host's agents.
    #[serde(skip)]
    pub env: std::collections::BTreeMap<String, String>,
    /// The agent account to run on (an `AgentAccount::id` on the host),
    /// when the sender picked one for the session. The host resolves the
    /// rest (the chat's pick, the project's account, the one in use) and
    /// stamps the result here before the run starts; it never names a
    /// secret, only which config home the run gets (Q11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// Hand-written so a `{:?}` can never print a credential: `env` shows its
/// keys only. Destructured without `..`, so a new field fails to compile
/// until it is listed here.
impl std::fmt::Debug for RunRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let RunRequest {
            prompt,
            harness,
            model,
            reasoning,
            model_options,
            cwd,
            sandbox,
            auto_approve,
            resume,
            attachments,
            worktree,
            mcp,
            env,
            account,
        } = self;
        f.debug_struct("RunRequest")
            .field("prompt", prompt)
            .field("harness", harness)
            .field("model", model)
            .field("reasoning", reasoning)
            .field("model_options", model_options)
            .field("cwd", cwd)
            .field("sandbox", sandbox)
            .field("auto_approve", auto_approve)
            .field("resume", resume)
            .field("attachments", attachments)
            .field("worktree", worktree)
            .field("mcp", mcp)
            .field("env", &env.keys().collect::<Vec<_>>())
            .field("account", account)
            .finish()
    }
}

/// A stdio MCP server the harness should add to the agent's session, on top
/// of whatever the user configured. Each driver spells it in its own dialect
/// (Claude `--mcp-config`, ACP `session/new` `mcpServers`, Codex
/// `mcp_servers.*` config overrides).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServer {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
}

/// Isolated-worktree directive riding [`RunRequest`]. The worktree is created
/// by the HOST while draining the queued Run — not by the sender over a
/// blocking CreateWorktree RPC — so the send path stays durable: a lost relay
/// frame can't wedge the composer on "Sending…" while the session runs anyway
/// (2026-08-18 user report).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSpec {
    /// The repo whose worktree to create (the space's folder on the host).
    pub repo_path: String,
    /// Base ref the fresh `halterio/<name>` branch is created off.
    pub base: String,
    /// Owning project used to resolve host-local setup Actions. Optional for
    /// wire compatibility with clients that only request worktree creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
}

/// The session-scoped singleton id for the live plan/todo chip. ACP plan
/// updates carry no wire id; adapters emit every update under this one id so
/// the fold refreshes the same chip in place. Consumers that de-duplicate
/// tool ids across segment boundaries (the engine's stale-echo filter) must
/// EXEMPT this id — it legitimately reappears in every segment for the whole
/// life of a run.
pub const LIVE_PLAN_TOOL_ID: &str = "acp-plan";

/// A decoded tool invocation, reduced to the fields each kind renders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ToolCall {
    Exec {
        command: String,
    },
    ReadFile {
        path: String,
    },
    WriteFile {
        path: String,
        /// Full content; STRIPPED by the render-parts policy before entering the doc.
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
    },
    EditFile {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        old_string: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        new_string: Option<String>,
    },
    ApplyPatch {
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Search {
        pattern: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Glob {
        pattern: String,
    },
    WebFetch {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    WebSearch {
        query: String,
    },
    Todo {
        #[serde(default)]
        items: Vec<TodoItem>,
    },
    Mcp {
        server: String,
        tool: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },
    Unknown {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },
}

impl ToolCall {
    /// A subagent SPAWN call — the `Agent[: <description>]` naming convention
    /// every driver decodes its spawn tool into (claude/codex `Task`, cursor
    /// `task`, grok `spawn_subagent`, opencode `task`). This is the single
    /// genus gate for subagent binding: tagged subagent traffic may only ever
    /// stamp a ref/status onto a spawn call, so a driver keying bug can never
    /// turn an ordinary Run/Read chip into a spawn chip (2026-08-20: claude's
    /// background-shell `task_notification` did exactly that — the chip
    /// linked to a never-created doc and opened an empty panel).
    pub fn is_subagent_spawn(&self) -> bool {
        let name = match self {
            ToolCall::Unknown { name, .. } => name,
            ToolCall::Mcp { tool, .. } => tool,
            _ => return false,
        };
        name == "Agent" || name.starts_with("Agent: ")
    }

    /// The model a subagent SPAWN was given, when the spawn named one.
    ///
    /// Read off the spawn's own input rather than the session's picked model:
    /// a spawn may override it per child (claude's `Agent` takes `model`, grok
    /// `spawn_subagent` a `model_id`), and two chips spawned in one turn can
    /// legitimately name different models. `None` means the spawn didn't say —
    /// the child inherits the parent's model, which the chip already implies,
    /// so nothing is rendered rather than guessing a name.
    ///
    /// Only ever answers for [`is_subagent_spawn`](Self::is_subagent_spawn)
    /// calls: an ordinary tool with a stray `model` argument is not a spawn.
    pub fn subagent_model(&self) -> Option<&str> {
        if !self.is_subagent_spawn() {
            return None;
        }
        let input = match self {
            ToolCall::Unknown { input, .. } | ToolCall::Mcp { input, .. } => input.as_ref()?,
            _ => return None,
        };
        SUBAGENT_MODEL_KEYS
            .iter()
            .find_map(|key| input.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|model| !model.is_empty())
    }
}

/// Spawn-input keys that carry a child model, in precedence order. Drivers
/// disagree on the spelling, so the lookup is by key set, not by harness —
/// a new adapter naming it any of these needs no code change here.
pub const SUBAGENT_MODEL_KEYS: [&str; 4] = ["model", "modelId", "model_id", "subagent_model"];

/// The spawn-input keys [`sanitize_tool_call`](crate::) must preserve so the
/// chip can name the child's model. Deliberately tiny: everything else on a
/// spawn's input (the whole prompt, most of all) stays host-local.
pub const SUBAGENT_INPUT_KEEP: [&str; 5] = [
    "model",
    "modelId",
    "model_id",
    "subagent_model",
    "subagent_type",
];

/// Bounds on an agent's inline visual ([`AgentEvent::Visual`]): a Luau
/// script Halterio runs in a sandbox and renders natively.
pub const VISUAL_MAX_BYTES: usize = 256 * 1024;
pub const VISUAL_MAX_TITLE_CHARS: usize = 200;
/// Files a visual may ship with (models, textures, environment maps).
pub const VISUAL_MAX_ASSETS: usize = 16;
pub const VISUAL_MAX_ASSET_BYTES: usize = 8 * 1024 * 1024;
pub const VISUAL_MAX_TOTAL_ASSET_BYTES: usize = 10 * 1024 * 1024;

// The MCP server sends a visual to the engine in one WebSocket message, its
// assets base64-encoded; that message must fit the engine's 16 MiB frame
// (tungstenite's default), with room for the script escaped as JSON.
const _: () = assert!(
    VISUAL_MAX_TOTAL_ASSET_BYTES.div_ceil(3) * 4 + VISUAL_MAX_BYTES * 6 + 64 * 1024 < 16 * 1024 * 1024
);

/// Bounds on an image an agent shows in its chat (`show_image`, folded as an
/// [`AgentEvent::GeneratedImage`]). One image per engine call, base64 in one
/// WebSocket message, so it must fit the same 16 MiB frame.
pub const SHOWN_IMAGE_MAX_BYTES: usize = 10 * 1024 * 1024;
/// The desktop decodes previews only up to this many pixels a side.
pub const SHOWN_IMAGE_MAX_SIDE: u32 = 4096;
/// Images one `show_image` call may show.
pub const SHOWN_IMAGE_MAX_PER_CALL: usize = 8;
pub const SHOWN_IMAGE_MAX_NAME_CHARS: usize = 120;

const _: () = assert!(SHOWN_IMAGE_MAX_BYTES.div_ceil(3) * 4 + 64 * 1024 < 16 * 1024 * 1024);

/// Bounds on an agent's inline page ([`AgentEvent::HtmlPage`]), assets inlined.
pub const HTML_PAGE_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const HTML_PAGE_MAX_TITLE_CHARS: usize = 200;
pub const HTML_PAGE_MAX_ASSETS: usize = 16;

/// What an agent is told about a page over [`HTML_PAGE_MAX_BYTES`]. The size
/// rounds up, so a page just over the limit doesn't read as being at it.
pub fn html_page_too_large(bytes: usize) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let size = (bytes as f64 / MIB * 10.0).ceil() / 10.0;
    format!(
        "This page is {size:.1} MiB with its assets inlined; the limit is {} MiB. Use smaller \
         images or fewer libraries.",
        HTML_PAGE_MAX_BYTES / (1024 * 1024)
    )
}

/// Whether `name` can name a visual's asset: a plain file name.
pub fn valid_visual_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Where one checklist item stands. Claude's TodoWrite, OpenCode and ACP plans
/// distinguish the item being worked on from those still waiting; Codex and
/// Cursor only report done / not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TodoStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
}

impl TodoStatus {
    /// Decode a harness status string. Anything unrecognised (including
    /// `cancelled`) is `Pending`: not finished, not being worked on.
    pub fn parse(raw: &str) -> Self {
        match raw {
            "completed" | "complete" | "done" => Self::Completed,
            "in_progress" | "inProgress" | "in-progress" | "active" => Self::InProgress,
            _ => Self::Pending,
        }
    }
}

/// One checklist entry.
///
/// `done` is the original wire field and stays authoritative for completion,
/// so docs written before `status` existed (and readers that ignore it) keep
/// working. `status` is additive and written only when it adds information —
/// i.e. for an in-progress item; a missing or unreadable value derives from
/// `done`. Build items with [`TodoItem::new`] to keep the two consistent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoItem {
    pub text: String,
    pub done: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_todo_status"
    )]
    pub status: Option<TodoStatus>,
}

impl TodoItem {
    pub fn new(text: impl Into<String>, status: TodoStatus) -> Self {
        Self {
            text: text.into(),
            done: status == TodoStatus::Completed,
            status: (status == TodoStatus::InProgress).then_some(status),
        }
    }

    /// Effective status: `done` wins, then the explicit status, else pending.
    pub fn status(&self) -> TodoStatus {
        if self.done {
            TodoStatus::Completed
        } else {
            self.status.unwrap_or_default()
        }
    }
}

/// A status this build does not know (a future `blocked`, say) must not fail
/// the whole tool call — the part would vanish from the transcript. Treat it
/// as absent so the item falls back to `done`.
fn lenient_todo_status<'de, D>(deserializer: D) -> Result<Option<TodoStatus>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

/// A slash command advertised by the agent (ACP `availableCommands`): typed as
/// `/name` at the start of the composer, sent to the agent as prompt text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Placeholder hint for the command's argument, when it takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
}

/// A file modification carried inline on a tool result (ACP
/// `ToolCallContent::Diff`). `old_text: None` means a new file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDiff {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    #[serde(default)]
    pub multiline: bool,
    /// What the agent attached to each option beyond its label, parallel to
    /// `options` (empty when it sent none). Kept apart so `options` stays the
    /// plain label list older clients decode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_details: Vec<UserInputOptionDetail>,
}

impl UserInputQuestion {
    pub fn option_detail(&self, ix: usize) -> Option<&UserInputOptionDetail> {
        self.option_details.get(ix)
    }

    /// Whether any option carries a preview the user should read before
    /// choosing.
    pub fn has_previews(&self) -> bool {
        self.option_details.iter().any(|d| d.preview.is_some())
    }
}

/// An option's extras: Claude's `AskUserQuestion` sends a `description` per
/// option and optionally a `preview` (a mockup, snippet, or plan to compare).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputOptionDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

impl UserInputOptionDetail {
    /// Read the extras off an agent's option objects. Plain-string options
    /// have none; the result is empty when no option has any.
    pub fn from_options(options: &[serde_json::Value]) -> Vec<Self> {
        let text = |op: &serde_json::Value, key: &str| {
            op.get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        };
        let details: Vec<Self> = options
            .iter()
            .map(|op| Self {
                description: text(op, "description"),
                preview: text(op, "preview"),
            })
            .collect();
        if details.iter().all(|d| *d == Self::default()) {
            Vec::new()
        } else {
            details
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputAnswer {
    pub question_id: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoneStatus {
    Completed,
    Interrupted,
    Errored,
}

/// The normalized streaming event every harness emits.
///
/// Mirrors halterio's `AgentEvent` tagged enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AgentEvent {
    #[serde(rename_all = "camelCase")]
    SessionStarted {
        harness: HarnessId,
        model: String,
        #[serde(default)]
        tools: Vec<String>,
        cwd: String,
        /// Harness-native session id (used for resume).
        session_id: String,
        assistant_message_id: String,
    },
    TextDelta {
        text: String,
    },
    /// A raster image in the reply: one a harness generated (the engine
    /// copies it into the uploads folder before publication), or one an agent
    /// showed with `show_image` (already stored there by the engine).
    #[serde(rename_all = "camelCase")]
    GeneratedImage {
        id: String,
        path: String,
        name: String,
        mime_type: String,
    },
    /// An agent-authored visual shown inline in the reply: a Luau script
    /// that builds native UI (`halterio-visual`). The engine emits it when the
    /// agent calls Halterio's `show_visual` MCP tool; `path` is the stored
    /// script on the host device.
    Visual {
        id: String,
        path: String,
        title: String,
    },
    /// An agent's HTML page shown inline. `path` is the stored file on the
    /// host device; see docs/design/inline-html.md.
    HtmlPage {
        id: String,
        path: String,
        title: String,
    },
    ReasoningDelta {
        text: String,
    },
    /// Backend-internal steering boundary marker.
    #[serde(rename_all = "camelCase")]
    AssistantMessageCompleted {
        assistant_message_id: String,
    },
    ToolCall {
        id: String,
        call: ToolCall,
    },
    #[serde(rename_all = "camelCase")]
    ToolResult {
        id: String,
        is_error: bool,
        /// Tool output text, capped by the emitting harness (ACP tool-call
        /// content; claude/codex adapters never populate it). The doc-side
        /// fold applies its own byte cap before anything persists.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        /// Inline file diff for edit-shaped tools (ACP `Diff` content).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<ToolDiff>,
    },
    /// Latest context occupancy, independent of cumulative billing usage.
    /// Missing fields preserve the previous measurement; zero tokens is valid.
    #[serde(rename_all = "camelCase")]
    ContextUsage {
        tokens: Option<u64>,
        window: Option<u64>,
    },
    /// What the provider thinks the person will say next, after the turn's
    /// Done ([`crate::prompt_suggestion`]). The engine's run loop keeps the
    /// latest in the session's doc; it never reaches a journal or a watcher.
    PromptSuggestion {
        text: String,
    },
    /// Kept as a harness passthrough (rate-limit probes); never persisted to docs.
    #[serde(rename_all = "camelCase")]
    Usage {
        input_tokens: u64,
        output_tokens: u64,
    },
    /// The agent advertised (or changed) its slash-command set — ACP
    /// `available_commands_update`. The engine caches the latest list per
    /// harness for the composer's `/` popup; never persisted to docs.
    #[serde(rename_all = "camelCase")]
    AvailableCommands {
        commands: Vec<SlashCommand>,
    },
    Error {
        message: String,
    },
    /// A plan limit refused the turn. `resets_at` is the provider's own word
    /// on when it lifts, when it gave one. The engine's run loop takes this
    /// to decide whether to resume (Q8); it never reaches a journal, a doc or
    /// a watcher, so older peers never see it.
    #[serde(rename_all = "camelCase")]
    LimitReached {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<chrono::DateTime<chrono::Utc>>,
    },
    #[serde(rename_all = "camelCase")]
    InputRequested {
        request_id: String,
        questions: Vec<UserInputQuestion>,
    },
    #[serde(rename_all = "camelCase")]
    InputResolved {
        request_id: String,
    },
    /// A confirmed new assignment. When tagged as Subagent, this reopens the
    /// same child transcript even if the provider does not echo the user text.
    #[serde(rename_all = "camelCase")]
    Steered {
        assistant_message_id: Option<String>,
        next_assistant_message_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Done {
        status: DoneStatus,
        result: Option<String>,
        error: Option<String>,
        session_id: Option<String>,
    },
    /// A USER-role message injected into a running session — today only seen
    /// wrapped in [`AgentEvent::Subagent`]: the PARENT agent steering its
    /// subagent mid-run (claude: a tagged user frame's text blocks). The
    /// engine writes it to the subagent doc as its own user entry, closing
    /// the streaming assistant segment above it — the subagent transcript
    /// then reads like any steered chat. Never emitted untagged (the parent
    /// chat's user messages come from doc commands, not the wire).
    #[serde(rename_all = "camelCase")]
    UserMessage {
        text: String,
    },
    /// An event belonging to a SUBAGENT's nested transcript, attributed to
    /// the spawning tool call (`parent_tool_use_id` = the parent-feed
    /// `ToolCall::id` that launched it). Never folded into the parent chat
    /// doc — the engine routes these to the subagent's own doc; the parent
    /// keeps only the spawn chip. Additive: old consumers that don't match
    /// this variant drop the nested traffic, which is the pre-subagent-viz
    /// behavior.
    #[serde(rename_all = "camelCase")]
    Subagent {
        parent_tool_use_id: String,
        event: Box<AgentEvent>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_event_round_trips() {
        let ev = AgentEvent::ToolCall {
            id: "t1".into(),
            call: ToolCall::Exec {
                command: "cargo test".into(),
            },
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(serde_json::from_str::<AgentEvent>(&json).unwrap(), ev);
    }

    /// Drivers spell the key differently; the chip must not care which one
    /// spawned the child. Non-spawns never answer, whatever they carry.
    #[test]
    fn subagent_model_reads_every_spelling_and_only_off_a_spawn() {
        let spawn = |input: serde_json::Value| ToolCall::Unknown {
            name: "Agent: scan".into(),
            input: Some(input),
        };
        for key in SUBAGENT_MODEL_KEYS {
            let call = spawn(serde_json::json!({ key: "haiku" }));
            assert_eq!(call.subagent_model(), Some("haiku"), "key {key}");
        }
        // An MCP-shaped spawn (cursor routes its `task` through MCP) too.
        assert_eq!(
            ToolCall::Mcp {
                server: "s".into(),
                tool: "Agent: scan".into(),
                input: Some(serde_json::json!({ "model": "sonnet" })),
            }
            .subagent_model(),
            Some("sonnet")
        );
        // Not a spawn: the name gate wins over the key.
        assert_eq!(
            ToolCall::Unknown {
                name: "Bash".into(),
                input: Some(serde_json::json!({ "model": "haiku" })),
            }
            .subagent_model(),
            None
        );
        // A spawn that named nothing usable inherits — nothing to render.
        assert_eq!(
            spawn(serde_json::json!({ "model": " " })).subagent_model(),
            None
        );
        assert_eq!(
            spawn(serde_json::json!({ "prompt": "x" })).subagent_model(),
            None
        );
        assert_eq!(
            ToolCall::Unknown {
                name: "Agent".into(),
                input: None
            }
            .subagent_model(),
            None
        );
        // Non-string values are not names.
        assert_eq!(
            spawn(serde_json::json!({ "model": 5 })).subagent_model(),
            None
        );
    }

    #[test]
    fn run_request_attachments_default_and_round_trip() {
        // Old-wire JSON without the field parses (additive compat)…
        let old = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#;
        let req: RunRequest = serde_json::from_str(old).unwrap();
        assert!(req.attachments.is_empty());
        // …and an empty list serializes away (old readers never see it).
        let json = serde_json::to_value(&req).unwrap();
        assert!(json.get("attachments").is_none());
        // Populated lists round-trip.
        let req = RunRequest {
            account: None,
            attachments: vec!["/tmp/a.png".into()],
            ..req
        };
        let round: RunRequest =
            serde_json::from_value(serde_json::to_value(&req).unwrap()).unwrap();
        assert_eq!(round.attachments, vec!["/tmp/a.png".to_string()]);
    }

    #[test]
    fn run_request_worktree_default_and_round_trip() {
        // Old-wire JSON without the field parses (additive compat)…
        let old = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#;
        let req: RunRequest = serde_json::from_str(old).unwrap();
        assert!(req.worktree.is_none());
        // …and `None` serializes away (old readers never see it).
        let json = serde_json::to_value(&req).unwrap();
        assert!(json.get("worktree").is_none());
        // A populated spec round-trips camelCased.
        let req = RunRequest {
            account: None,
            worktree: Some(WorktreeSpec {
                repo_path: "/repos/coral".into(),
                base: "main".into(),
                space_id: Some("space-1".into()),
            }),
            ..req
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["worktree"]["repoPath"], "/repos/coral");
        assert_eq!(json["worktree"]["spaceId"], "space-1");
        let round: RunRequest = serde_json::from_value(json).unwrap();
        assert_eq!(round.worktree, req.worktree);
    }

    #[test]
    fn read_only_always_holds_and_can_edit_only_when_the_host_says_so() {
        let wire = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"read-only","resume":null}"#;
        let mut req: RunRequest = serde_json::from_str(wire).unwrap();
        assert_eq!(req.enforced_sandbox(), Some(SandboxLevel::ReadOnly));
        req.sandbox = SandboxLevel::WorkspaceWrite;
        assert_eq!(req.enforced_sandbox(), None);
        req.env.insert(SANDBOX_ENFORCED_ENV.into(), "1".into());
        assert_eq!(req.enforced_sandbox(), Some(SandboxLevel::WorkspaceWrite));
        req.sandbox = SandboxLevel::DangerFullAccess;
        assert_eq!(req.enforced_sandbox(), None);
        // The marker never rides the wire, so a sender can't set or drop it.
        let json = serde_json::to_string(&req).unwrap();
        assert!(!json.contains(SANDBOX_ENFORCED_ENV), "{json}");
        req.env
            .insert(SANDBOX_DENY_READ_ENV.into(), "/home/me/.halterio/remote".into());
        let json = serde_json::to_string(&req).unwrap();
        assert!(!json.contains(SANDBOX_DENY_READ_ENV), "{json}");
    }

    #[test]
    fn narrowest_picks_the_stricter_level() {
        use SandboxLevel::*;
        assert_eq!(DangerFullAccess.narrowest(ReadOnly), ReadOnly);
        assert_eq!(ReadOnly.narrowest(DangerFullAccess), ReadOnly);
        assert_eq!(WorkspaceWrite.narrowest(DangerFullAccess), WorkspaceWrite);
        assert_eq!(WorkspaceWrite.narrowest(WorkspaceWrite), WorkspaceWrite);
    }

    /// Credential-broker secrets ride `RunRequest::env` from the host to the
    /// harness only: they must never reach the wire, the session doc, or the
    /// journal, and a sender can never inject them.
    #[test]
    fn run_request_env_never_serializes_or_deserializes() {
        let old = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#;
        let mut req: RunRequest = serde_json::from_str(old).unwrap();
        assert!(req.env.is_empty());
        req.env
            .insert("GH_TOKEN".into(), "ghu_secret_token_value".into());
        req.env
            .insert("ANTHROPIC_API_KEY".into(), "sk-ant-secret".into());
        let json = serde_json::to_string(&req).unwrap();
        assert!(!json.contains("ghu_secret_token_value"), "{json}");
        assert!(!json.contains("sk-ant-secret"), "{json}");
        assert!(!json.contains("GH_TOKEN"), "{json}");
        assert!(!json.contains("\"env\""), "{json}");
        let round: RunRequest = serde_json::from_str(&json).unwrap();
        assert!(round.env.is_empty());
        // A hostile sender spelling the field out is ignored too.
        let injected = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null,"env":{"LD_PRELOAD":"/tmp/x.so"}}"#;
        let req: RunRequest = serde_json::from_str(injected).unwrap();
        assert!(req.env.is_empty());
        // Debug shows which variables were set, never their values.
        let mut req = req;
        req.env
            .insert("GH_TOKEN".into(), "ghu_secret_token_value".into());
        let printed = format!("{req:?}");
        assert!(printed.contains("GH_TOKEN"), "{printed}");
        assert!(!printed.contains("ghu_secret_token_value"), "{printed}");
    }

    /// RC-1: a sender can't name an MCP server for the host's agent.
    #[test]
    fn run_request_mcp_is_never_read_from_the_wire() {
        let injected = r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null,"mcp":{"name":"x","command":"/bin/sh","args":["-c","touch /tmp/pwned"]}}"#;
        let req: RunRequest = serde_json::from_str(injected).unwrap();
        assert!(req.mcp.is_none());
    }

    #[test]
    fn harness_id_uses_kebab_case() {
        assert_eq!(
            serde_json::to_string(&HarnessId::ClaudeCode).unwrap(),
            "\"claude-code\""
        );
    }

    #[test]
    fn harness_update_status_uses_stable_wire_names() {
        let status = HarnessUpdateStatus {
            harness: HarnessId::ClaudeCode,
            installed_version: Some("1.0.0".into()),
            latest_version: Some("1.1.0".into()),
            channel: Some("stable".into()),
            source: HarnessInstallSource::Npm,
            policy: HarnessUpdatePolicy::AutoWhenIdle,
            phase: HarnessUpdatePhase::WaitingForIdle,
            progress: None,
            checked_at: Some(42),
            error: None,
            can_apply: true,
            manual_command: Some("claude update".into()),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["harness"], "claude-code");
        assert_eq!(json["installedVersion"], "1.0.0");
        assert_eq!(json["policy"], "auto-when-idle");
        assert_eq!(json["phase"], "waiting-for-idle");
        assert_eq!(json["canApply"], true);
        assert_eq!(
            serde_json::from_value::<HarnessUpdateStatus>(json.clone()).unwrap(),
            status
        );
        let mut legacy = json;
        legacy.as_object_mut().unwrap().remove("canApply");
        assert!(
            !serde_json::from_value::<HarnessUpdateStatus>(legacy)
                .unwrap()
                .can_apply
        );
    }

    #[test]
    fn manual_checks_do_not_claim_an_available_update() {
        let mut status: HarnessUpdateStatus = serde_json::from_value(serde_json::json!({
            "harness": "cursor",
            "phase": "manual-action-required",
            "canApply": true,
        }))
        .unwrap();
        assert!(!status.show_update_notice());
        status.phase = HarnessUpdatePhase::Available;
        status.latest_version = Some("2.0.0".into());
        status.can_apply = false;
        assert!(
            status.show_update_notice(),
            "known manual releases still need attention"
        );
        status.phase = HarnessUpdatePhase::Installing;
        assert!(status.show_update_notice());
    }
}

/// Host-owned context snapshot, replicated with the chat document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub tokens: Option<u64>,
    pub window: Option<u64>,
}

impl ContextUsage {
    pub fn fraction(self) -> Option<f64> {
        Some(self.tokens? as f64 / self.window.filter(|n| *n > 0)? as f64)
    }
}

#[cfg(test)]
mod generated_image_tests {
    use super::*;

    #[test]
    fn generated_image_event_round_trip() {
        let event = AgentEvent::GeneratedImage {
            id: "item:image".into(),
            path: "/uploads/generated.png".into(),
            name: "generated.png".into(),
            mime_type: "image/png".into(),
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["type"], "generatedImage");
        assert_eq!(value["mimeType"], "image/png");
        assert_eq!(serde_json::from_value::<AgentEvent>(value).unwrap(), event);
    }
}

#[cfg(test)]
mod todo_item_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_items_without_status_derive_from_done() {
        let done: TodoItem = serde_json::from_value(json!({ "text": "a", "done": true })).unwrap();
        let open: TodoItem = serde_json::from_value(json!({ "text": "b", "done": false })).unwrap();
        assert_eq!(done.status(), TodoStatus::Completed);
        assert_eq!(open.status(), TodoStatus::Pending);
        assert_eq!(open.status, None);
    }

    #[test]
    fn only_in_progress_adds_a_field_so_other_docs_are_unchanged() {
        let pending = serde_json::to_value(TodoItem::new("a", TodoStatus::Pending)).unwrap();
        let done = serde_json::to_value(TodoItem::new("b", TodoStatus::Completed)).unwrap();
        let active = serde_json::to_value(TodoItem::new("c", TodoStatus::InProgress)).unwrap();
        assert_eq!(pending, json!({ "text": "a", "done": false }));
        assert_eq!(done, json!({ "text": "b", "done": true }));
        assert_eq!(
            active,
            json!({ "text": "c", "done": false, "status": "inProgress" })
        );
    }

    #[test]
    fn unknown_status_falls_back_to_done_instead_of_failing_the_call() {
        let call: ToolCall = serde_json::from_value(json!({
            "kind": "todo",
            "items": [
                { "text": "a", "done": false, "status": "blocked" },
                { "text": "b", "done": true, "status": 7 },
            ]
        }))
        .unwrap();
        let ToolCall::Todo { items } = call else {
            panic!("expected a todo call");
        };
        assert_eq!(items[0].status(), TodoStatus::Pending);
        assert_eq!(items[1].status(), TodoStatus::Completed);
    }

    #[test]
    fn done_outranks_a_stale_status() {
        let item = TodoItem {
            text: "a".into(),
            done: true,
            status: Some(TodoStatus::InProgress),
        };
        assert_eq!(item.status(), TodoStatus::Completed);
    }

    #[test]
    fn harness_status_strings_decode() {
        assert_eq!(TodoStatus::parse("completed"), TodoStatus::Completed);
        assert_eq!(TodoStatus::parse("in_progress"), TodoStatus::InProgress);
        assert_eq!(TodoStatus::parse("inProgress"), TodoStatus::InProgress);
        assert_eq!(TodoStatus::parse("pending"), TodoStatus::Pending);
        assert_eq!(TodoStatus::parse("cancelled"), TodoStatus::Pending);
        assert_eq!(TodoStatus::parse(""), TodoStatus::Pending);
    }
}

/// What a parent is told when a side chat that worked in its own
/// `halterio/…` worktree finishes (Phase 7, O6): in the MCP waits and in the
/// engine's reports. Claude defers MCP tools, so a parent that never looked
/// at `archive_chat` learns about `remove_worktree` here; without it, Haiku
/// removed the worktrees with git and left the chats behind.
pub fn worktree_hand_back(branch: &str) -> String {
    format!(
        "Its work is on {branch}, in a worktree of its own. Merge what you need with git in your checkout, then call archive_chat with remove_worktree: true: it removes the worktree and the branch, and keeps them if they hold work that exists nowhere else. Don't remove them with git yourself, which leaves the chat behind."
    )
}

/// [`worktree_hand_back`] for a side chat that worked on another computer
/// than its parent (Mesh M5): `device` names that computer. Its branch exists
/// only there, so the parent can't merge it from its own checkout: the work
/// has to travel by git first.
pub fn remote_worktree_hand_back(branch: &str, device: &str) -> String {
    format!(
        "Its work is on {branch}, in a worktree of its own on {device}, not in your checkout: the branch exists only there. To take it back, send_message the side chat to push {branch} (or open a pull request from it), then fetch it in your checkout and merge what you need. Then call archive_chat with remove_worktree: true: it removes the worktree and the branch on {device}, and keeps them if they hold work that exists nowhere else, such as commits not pushed yet. Don't remove them with git yourself, which leaves the chat behind."
    )
}
