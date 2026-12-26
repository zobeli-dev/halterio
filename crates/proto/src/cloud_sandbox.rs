//! Cloud sandboxes (docs/design/cloud-sandboxes.md): short-lived Cloud
//! machines where a session's agent runs builds, tests and servers, while the
//! agent itself stays where it is.
//!
//! Three groups of types live here:
//!
//! - the edge's words ([`SandboxView`], [`CloudSandboxList`], …), as
//!   `/cloud/{org}/sandboxes` answers them;
//! - the per-session record every device reads ([`SessionSandbox`]), a
//!   `preferences` row `cloud-sandbox:<chatId>` that only the session's host
//!   writes, reaching clients on
//!   [`crate::SidebarPreferencesState::cloud_sandboxes`];
//! - what the host engine answers its agent and the apps ([`SandboxRun`],
//!   [`SandboxRunResult`], [`CloudSandboxSettings`]).

use serde::{Deserialize, Serialize};

use crate::cloud_use::CloudUse;

/// Prefix of the `preferences` row that holds a session's sandbox record.
pub const ROW_PREFIX: &str = "cloud-sandbox:";

/// How many runs the host keeps per session (newest first).
pub const KEPT_RUNS: usize = 20;
/// Runs the synced record lists, and the longest command it keeps.
pub const RECORD_RUNS: usize = 10;
pub const RECORD_COMMAND_CHARS: usize = 500;
/// Bytes of output a run's tail keeps (tool results, the record, status).
pub const TAIL_BYTES: usize = 16 * 1024;
/// Default and longest timeout of a blocking run, in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 600;
pub const MAX_TIMEOUT_SECS: u64 = 60 * 60;
/// Longest a background run may live, in seconds (then it's stopped).
pub const MAX_BACKGROUND_SECS: u64 = 12 * 60 * 60;
/// The longest name of a sandbox a session adds beside its first.
pub const SANDBOX_NAME_MAX: usize = 24;

/// Whether `name` may name a sandbox a session adds beside its first: 1 to
/// [`SANDBOX_NAME_MAX`] of `a-z 0-9 -`, starting with a letter or digit (the
/// edge's `SANDBOX_NAME_RE`).
pub fn valid_sandbox_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= SANDBOX_NAME_MAX
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

// ── The edge ────────────────────────────────────────────────────────────────

/// A machine size at the provider, as the edge lists it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxSize {
    /// `small` · `default` · `large` · `xlarge`.
    pub id: String,
    pub vcpu: u32,
    pub memory_gb: f64,
    /// What the provider asks for it: "$0.036 an hour".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
}

impl SandboxSize {
    /// "8 cores, 16 GB".
    pub fn label(&self) -> String {
        let cores = if self.vcpu == 1 { "core" } else { "cores" };
        format!("{} {cores}, {} GB", self.vcpu, trim_number(self.memory_gb))
    }
}

fn trim_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value:.1}")
    }
}

/// A run as the edge keeps it, for its idle check and the apps' lists.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxRunInfo {
    pub id: String,
    pub command: String,
    /// Unix ms.
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// `null` (or missing) while running and when the run was killed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// A port on the sandbox the edge made public.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPort {
    pub port: u16,
    pub url: String,
}

/// One sandbox, as the edge answers it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxView {
    /// `sb-<uuid>`.
    pub id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// Set for a sandbox its session added beside its first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub host_device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    /// `provisioning` · `ready` · `stopping` · `stopped` · `starting` ·
    /// `deleting` · `error`.
    pub state: String,
    /// `small` · `default` · `large` · `xlarge`.
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub size: SandboxSize,
    /// The needs asked for more than the provider offers: it got the biggest
    /// it could.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clamped: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_action: Option<String>,
    /// The engine's Direct Link address (`wss://…`), once it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The sandbox engine's device id, once it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Why it is stopping or stopped, as the edge says: `person` (a Stop in
    /// an app), `host`, `idle`, `room` (it gave way to another at the
    /// person's maximum), `provider`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awake_since: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<i64>,
    /// Seconds awake so far.
    #[serde(default)]
    pub seconds: f64,
    /// The cloud provider whose account it is in (`CloudProviderInfo::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<SandboxRunInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<SandboxPort>,
    /// Only on a resize's answer: the disk is new, so everything is synced
    /// again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh: Option<bool>,
    /// Only on the answer to making or starting it: many machines run now,
    /// in the edge's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl SandboxView {
    pub fn is_ready(&self) -> bool {
        self.state == "ready"
    }
}

/// `GET /cloud/{org}/sandboxes`, and the `CloudSandboxes` RPC's answer.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSandboxList {
    #[serde(default)]
    pub sandboxes: Vec<SandboxView>,
    /// How many may run at once (0: none, nothing to run them on). An edge
    /// that sends [`Self::r#use`] has no limit of its own: it is
    /// the person's maximum, or 1000 for older apps.
    #[serde(default)]
    pub limit: u32,
    /// How many run now.
    #[serde(default)]
    pub running: u32,
    /// How many one session may have (stopped ones count; 0: an edge from
    /// before several per session, which means one). As `limit` where there
    /// is a [`Self::r#use`].
    #[serde(default)]
    pub session_limit: u32,
    /// The sizes the default provider offers, smallest first.
    #[serde(default)]
    pub machines: Vec<SandboxSize>,
    /// Whether GPU machines can be had (not yet).
    #[serde(default)]
    pub gpu: bool,
    /// How agents use Cloud. `None` from an older edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#use: Option<CloudUse>,
    /// False when this engine can't reach the edge for the person (signed
    /// out, local profile, an edge without the route).
    #[serde(default)]
    pub available: bool,
}

/// What a run says it needs. The edge picks the size.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxNeeds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_gb: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gpu: bool,
}

impl SandboxNeeds {
    pub fn is_empty(&self) -> bool {
        self.cores.is_none() && self.memory_gb.is_none() && !self.gpu
    }

    /// Whether `size` already covers these needs (GPU never does yet).
    pub fn met_by(&self, size: &SandboxSize) -> bool {
        !self.gpu
            && self.cores.is_none_or(|c| size.vcpu >= c)
            && self.memory_gb.is_none_or(|m| size.memory_gb + 0.01 >= m)
    }

    /// The edge's `needs` body: `{vcpu?, memoryGb?, gpu?}`.
    pub fn edge_body(&self) -> serde_json::Value {
        let mut body = serde_json::Map::new();
        if let Some(cores) = self.cores {
            body.insert("vcpu".into(), cores.into());
        }
        if let Some(memory) = self.memory_gb {
            body.insert("memoryGb".into(), memory.into());
        }
        if self.gpu {
            body.insert("gpu".into(), true.into());
        }
        serde_json::Value::Object(body)
    }
}

// ── The session record every device reads ──────────────────────────────────

/// A session's sandbox, in plain terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionSandboxState {
    /// Asking for one, or waiting for it to boot.
    #[default]
    Creating,
    /// Waking a stopped one.
    Starting,
    /// Connecting to it, or sending the session's files.
    Syncing,
    /// Running a command.
    Running,
    /// Awake, nothing running.
    Idle,
    Stopping,
    /// Asleep: costs nothing, wakes on the next run.
    Stopped,
    /// Something failed; `message` says what.
    Error,
    /// Gone (deleted by the person, the agent or with the session).
    Deleted,
}

impl SessionSandboxState {
    /// What a UI shows: "Creating", "Running", …
    pub fn label(self) -> &'static str {
        match self {
            Self::Creating => "Creating",
            Self::Starting => "Starting",
            Self::Syncing => "Syncing",
            Self::Running => "Running",
            Self::Idle => "Idle",
            Self::Stopping => "Stopping",
            Self::Stopped => "Stopped",
            Self::Error => "Error",
            Self::Deleted => "Deleted",
        }
    }

    /// The session's plain state for an edge state.
    pub fn from_edge(state: &str) -> Self {
        match state {
            "provisioning" => Self::Creating,
            "starting" => Self::Starting,
            "ready" => Self::Idle,
            "stopping" => Self::Stopping,
            "stopped" => Self::Stopped,
            "deleting" => Self::Deleted,
            _ => Self::Error,
        }
    }
}

/// The current or last run, as the record shows it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxRunSummary {
    /// `r-…`, the id `WatchCloudSandboxRun` and `sandbox_output` take.
    pub id: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// Unix ms.
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// Missing while running, and when it was stopped or timed out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// How many files it changed (the list: `CloudSandboxRuns`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub changed_files: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<PatchOutcome>,
    /// The sandbox's cores when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// Why its changes weren't put in the folder (`patch` `held`, or
    /// `skipped` for a Read only session), in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    /// Held for safety (a symbolic link, an ignored file, …): Apply refuses
    /// them; only Drop is offered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held_for_safety: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Changes a run made that weren't put in the session's folder, because the
/// folder changed while it ran. Apply or drop with `CloudSandboxPatch`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldPatch {
    /// The run that made them.
    pub run_id: String,
    pub files: Vec<ChangedFile>,
    /// Files beyond [`Self::files`], where a record was too long to list
    /// them all.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_files: u32,
    /// Unix ms.
    pub at: i64,
}

impl HeldPatch {
    /// How many files it changes.
    pub fn count(&self) -> usize {
        self.files.len() + self.more_files as usize
    }
}

/// One session's sandbox, as every device reads it: the `preferences` row
/// `cloud-sandbox:<chatId>`, written only by the session's host, on state
/// changes (never on output).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSandbox {
    /// The session (the row's key).
    pub session_id: String,
    /// The edge's `sb-…`, once there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_id: Option<String>,
    /// The engine that owns it: the session's host.
    #[serde(default)]
    pub host_device_id: String,
    pub state: SessionSandboxState,
    /// One line on what is happening ("Sending 12 MB of files") or what
    /// failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `small` · `default` · `large` · `xlarge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_gb: Option<f64>,
    /// The current run, else the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<SandboxRunSummary>,
    /// The last [`RECORD_RUNS`] runs, newest first (commands cut at
    /// [`RECORD_COMMAND_CHARS`]): what a transcript's command cards read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<SandboxRunSummary>,
    /// Background runs still going.
    #[serde(default)]
    pub live_runs: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<SandboxPort>,
    /// Seconds awake so far, as of the edge's last answer.
    #[serde(default)]
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_patch: Option<HeldPatch>,
    /// Unix ms of this write.
    #[serde(default)]
    pub updated_at: i64,
    /// The name of a sandbox the session added beside its first one; none
    /// for its first. The record's top level is the session's first sandbox
    /// (or, when it has none, its oldest named one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The session's other sandboxes, each with its `name` (the first one's
    /// has none), oldest first. Never nested further. Left out when the
    /// session has one, so an app that doesn't know them shows the first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<SessionSandbox>,
    /// The session's sandboxes beyond [`Self::others`], and how many of those
    /// are at work: a record lists what fits ([`crate::cloud_sandbox_fit`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_sandboxes: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_at_work: u32,
}

// The floats are sizes and counters, never NaN: the preferences state
// compares records whole.
impl Eq for SessionSandbox {}

impl SessionSandbox {
    /// Hours it has been awake so far.
    pub fn hours_used(&self) -> f64 {
        self.seconds / 3600.0
    }

    /// The session's sandboxes: this one, then [`Self::others`].
    pub fn all(&self) -> impl Iterator<Item = &SessionSandbox> {
        std::iter::once(self).chain(self.others.iter())
    }

    /// How many sandboxes the session has.
    pub fn count(&self) -> usize {
        1 + self.others.len() + self.more_sandboxes as usize
    }

    /// The one named `name` (`None`: the session's first).
    pub fn find(&self, name: Option<&str>) -> Option<&SessionSandbox> {
        self.all().find(|s| s.name.as_deref() == name)
    }

    /// Hours all of the session's sandboxes have been awake.
    pub fn total_hours_used(&self) -> f64 {
        self.all().map(SessionSandbox::hours_used).sum()
    }
}

// ── The host's answers ──────────────────────────────────────────────────────

/// How a file changed in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    /// Only its mode (executable bit) changed.
    Mode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    pub change: FileChange,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
}

/// What became of a run's changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatchOutcome {
    /// It changed nothing in the session's files.
    #[default]
    None,
    /// Put in the session's folder.
    Applied,
    /// Kept ([`HeldPatch`]): the folder changed while it ran, the engine
    /// restarted during it, or the host's checks held it for safety (the
    /// run's `heldReason` says which).
    Held,
    /// Not brought back: a background run, one that ran beside a
    /// background run, or any run of a Read only session.
    Skipped,
}

/// One run, as the host keeps it (`CloudSandboxRuns`, `sandbox_status`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxRun {
    pub id: String,
    pub command: String,
    /// Relative to the session's folder; empty for its root.
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Bytes of output so far.
    #[serde(default)]
    pub output_bytes: u64,
    /// The last [`TAIL_BYTES`] of output (lossy UTF-8).
    #[serde(default)]
    pub tail: String,
    /// The snapshot commit it ran on, when it synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_files: Vec<ChangedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<PatchOutcome>,
    /// The sandbox's cores when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// Why its changes weren't put in the folder, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    /// Held for safety: Apply refuses them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held_for_safety: bool,
    /// Files its changes leave executable that weren't (new ones, or the
    /// bit set): allowed, and listed so they're seen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub executables: Vec<String>,
    /// A blocking run that left processes behind (a server started with
    /// `&`): they were stopped when its command ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped_leftovers: bool,
    /// The sandbox stopped under it, and why (the edge's `stopReason`:
    /// `person`, `idle`, `provider`…; `deleted` or `error` when it went
    /// another way): the command was cut off and nothing came back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_stopped: Option<String>,
}

impl SandboxRun {
    pub fn is_live(&self) -> bool {
        self.ended_at.is_none()
    }

    pub fn summary(&self) -> SandboxRunSummary {
        SandboxRunSummary {
            id: self.id.clone(),
            command: self.command.chars().take(RECORD_COMMAND_CHARS).collect(),
            background: self.background,
            started_at: self.started_at,
            ended_at: self.ended_at,
            exit_code: self.exit_code,
            timed_out: self.timed_out,
            stopped: self.stopped,
            duration_ms: self.duration_ms,
            changed_files: self.changed_files.len() as u32,
            patch: self.patch,
            cores: self.cores,
            held_reason: self.held_reason.clone(),
            held_for_safety: self.held_for_safety,
        }
    }
}

/// The `sandbox_run` tool's result (and `CloudSandboxRun`'s answer).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxRunResult {
    pub run_id: String,
    pub command: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// Missing for a background run, and when stopped or timed out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    #[serde(default)]
    pub duration_ms: u64,
    /// The last [`TAIL_BYTES`] of output.
    pub output: String,
    pub output_bytes: u64,
    /// Whether `output` is the whole output.
    pub output_complete: bool,
    pub sandbox: SandboxBrief,
    #[serde(default)]
    pub changed_files: Vec<ChangedFile>,
    pub patch: PatchOutcome,
    /// Why the changes weren't put in the folder, when they weren't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    /// Files its changes leave executable that weren't.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub executables: Vec<String>,
    /// What happened before the command ran, in order: "Created a sandbox
    /// (4 cores, 8 GB)", "Synced 1,204 files (38 MB)", "Waited 12 s for
    /// run r-1a2b".
    #[serde(default)]
    pub steps: Vec<String>,
    /// One or two sentences for the agent: how to read more, what to do
    /// with held changes.
    #[serde(default)]
    pub next: String,
    /// Making or waking the sandbox left many machines running: the edge's
    /// sentence, for the agent to tell the person or use fewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// The sandbox a run used, in a tool result.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxBrief {
    pub id: String,
    /// Which of the session's sandboxes: none for its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: SessionSandboxState,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub cores: u32,
    #[serde(default)]
    pub memory_gb: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clamped: bool,
}

/// This engine's sandbox switches (`cloud-sandbox.json` in its data folder).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSandboxSettings {
    /// Off: no session on this engine gets sandboxes.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Sessions on the person's own computer get them too (needs a sign-in
    /// and a cloud provider). Cloud computers ignore it.
    #[serde(default)]
    pub local_sessions: bool,
}

fn yes() -> bool {
    true
}

impl Default for CloudSandboxSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            local_sessions: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_view_parses_with_the_fields_it_may_leave_out() {
        let view: SandboxView = serde_json::from_value(serde_json::json!({
            "id": "sb-1", "sessionId": "c1", "hostDeviceId": "mac", "state": "ready",
            "machine": "default", "size": {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1},
            "createdAt": 1, "seconds": 30,
            "run": {"id": "r-1", "command": "make", "startedAt": 5, "exitCode": null}
        }))
        .unwrap();
        assert!(view.is_ready());
        assert_eq!(view.size.label(), "4 cores, 8 GB");
        assert_eq!(view.run.unwrap().exit_code, None);
        assert_eq!(
            SessionSandboxState::from_edge("provisioning"),
            SessionSandboxState::Creating
        );
    }

    #[test]
    fn needs_are_met_by_a_big_enough_size_and_never_for_a_gpu() {
        let size = SandboxSize {
            id: "large".into(),
            vcpu: 8,
            memory_gb: 16.0,
            price: None,
        };
        let needs = SandboxNeeds {
            cores: Some(8),
            memory_gb: Some(16.0),
            gpu: false,
        };
        assert!(needs.met_by(&size));
        assert!(
            !SandboxNeeds {
                cores: Some(16),
                ..needs
            }
            .met_by(&size)
        );
        assert!(
            !SandboxNeeds {
                gpu: true,
                ..Default::default()
            }
            .met_by(&size)
        );
        assert_eq!(
            needs.edge_body(),
            serde_json::json!({"vcpu": 8, "memoryGb": 16.0})
        );
    }

    #[test]
    fn sandbox_names_follow_the_edges_pattern() {
        for good in ["b", "tests", "build-arm64", "0", &"a".repeat(24)] {
            assert!(valid_sandbox_name(good), "{good}");
        }
        for bad in ["", "-a", "Tests", "a_b", "a b", "a.b", &"a".repeat(25), "ü"] {
            assert!(!valid_sandbox_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_record_with_one_sandbox_reads_as_before_and_others_nest_once() {
        let one = SessionSandbox {
            session_id: "c".into(),
            state: SessionSandboxState::Idle,
            ..Default::default()
        };
        let json = serde_json::to_value(&one).unwrap();
        assert!(json.get("name").is_none() && json.get("others").is_none());
        let several = SessionSandbox {
            others: vec![SessionSandbox {
                session_id: "c".into(),
                name: Some("b".into()),
                state: SessionSandboxState::Running,
                seconds: 3600.0,
                ..Default::default()
            }],
            seconds: 1800.0,
            ..one
        };
        let back: SessionSandbox =
            serde_json::from_value(serde_json::to_value(&several).unwrap()).unwrap();
        assert_eq!(back, several);
        assert_eq!(back.count(), 2);
        assert_eq!(
            back.find(Some("b")).map(|s| s.state),
            Some(SessionSandboxState::Running)
        );
        assert!(back.find(None).is_some_and(|s| s.name.is_none()));
        assert!((back.total_hours_used() - 1.5).abs() < 1e-9);
    }

    #[test]
    fn settings_default_to_cloud_computers_on_and_local_sessions_off() {
        let settings: CloudSandboxSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, CloudSandboxSettings::default());
        assert!(settings.enabled && !settings.local_sessions);
    }
}
