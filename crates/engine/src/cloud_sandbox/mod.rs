//! Cloud sandboxes (docs/design/cloud-sandboxes.md): an agent stays where it
//! is and runs builds, tests and servers on a short-lived Cloud machine of
//! its session's own.
//!
//! - [`CloudSandboxes`] is the host's manager: a session's first sandbox,
//!   and the ones it adds by name (`sandbox_run {sandbox: "b"}`) to split
//!   work across machines, each created on its first run, woken when
//!   stopped, resized when a run needs more, deleted with its session. It
//!   keeps its state in `{data}/cloud-sandbox/host/`, per [`Slot`], and
//!   writes the session's record ([`SessionSandbox`], all of its sandboxes)
//!   on every state change.
//! - [`side::SandboxSide`] is the sandbox engine's half: the
//!   `CloudSandboxEngine*` RPCs ([`exec`] runs, [`git`] checkouts).
//! - [`edge`] is the edge's sandbox routes, [`link`] the Direct Link to a
//!   sandbox's engine.
//!
//! Rules the manager keeps (the doc's "Sync" and "Concurrency"):
//!
//! - A sandbox's runs take turns to start: a blocking run holds the turn
//!   until it ends, so a second one waits (queued, not refused); a
//!   background run lets go once it started. Runs in different sandboxes of
//!   one session go side by side; what touches the session's folder
//!   (building a snapshot, applying a patch) takes the session's folder
//!   lock, briefly.
//! - While a background run is alive nothing is synced and nothing comes
//!   back: a new run uses the files the sandbox has, and says so. Stopping
//!   the background run syncs again on the next run.
//! - A blocking run's changes come back as a patch the host reads itself
//!   (`git::review_patch`): held for safety when it makes a symbolic link,
//!   writes an ignored file or anything else the review refuses; else put
//!   in the session's folder when every file it touches is still what the
//!   snapshot had, else held for the person to apply or drop. A Read only
//!   session's changes never come back.
//! - The edge hears whether the host is at work on a sandbox (`busy`): at
//!   the cap it stops one the host is done with to make room.

pub(crate) mod dispatch;
pub mod edge;
pub mod exec;
pub mod git;
mod idle;
pub mod link;
mod maximum;
pub mod side;
#[cfg(test)]
mod tests;
pub mod wiring;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use halterio_proto::SandboxLevel;
use halterio_proto::cloud_sandbox::{
    ChangedFile, CloudSandboxSettings, DEFAULT_TIMEOUT_SECS, HeldPatch, KEPT_RUNS,
    MAX_BACKGROUND_SECS, MAX_TIMEOUT_SECS, PatchOutcome, SandboxBrief, SandboxNeeds, SandboxPort,
    SandboxRun, SandboxRunInfo, SandboxRunResult, SandboxView, SessionSandbox, SessionSandboxState,
    TAIL_BYTES, valid_sandbox_name,
};
use halterio_rpc::{RpcClient, methods};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use edge::{Action, Activity, CreateSandbox, EdgeError, SandboxEdge};
use link::SandboxLink;
use maximum::{Notes, Refusal};

/// Bytes per bundle chunk on the wire (base64 makes it a third bigger; a
/// Direct Link envelope holds 16 MiB).
const CHUNK: usize = 4 * 1024 * 1024;
/// How often a long run tells the edge it is still busy.
const ACTIVITY_EVERY: Duration = Duration::from_secs(60);
/// Output of one run the host mirrors; past it, bytes are counted, not
/// kept (review finding 6: a hostile sandbox can't fill the host's disk).
pub const HOST_OUTPUT_CAP: u64 = 64 * 1024 * 1024;
/// How long a deleted sandbox's record stays, reading `deleted`, before it
/// goes (review finding 17).
pub const DELETED_KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest wait between redials while following a run.
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Why a Read only session's run brings nothing back.
pub const READ_ONLY_NOTE: &str = "This session is Read only, so the run’s changes stayed in the \
sandbox; nothing in the folder changed.";
/// Why a run the engine restarted under is held.
pub const RESTARTED_NOTE: &str = "The engine restarted while it ran, so its changes are kept for \
you to look at instead of applied.";
/// Why a run is held when the folder changed while it ran.
pub const FOLDER_CHANGED_NOTE: &str = "The folder changed while it ran.";

pub const SETTINGS_FILE: &str = "cloud-sandbox.json";

/// Which of a session's sandboxes: its first (no name), or one it added by
/// name to split work across machines. Everything the host keeps of one
/// sandbox (its entry in `state.json`, its turn, run logs, held patch,
/// snapshot ref, its folder on the sandbox) is keyed by [`Slot::key`]: the
/// chat id for the first, as before several, so a `state.json` from then
/// still loads; `<chat>~<name>` for a named one (`~` is never in a chat id).
/// What belongs to the session itself (its folder, title, permission, the
/// tools switch, the synced record) goes by [`Slot::chat`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot {
    pub chat: String,
    pub name: Option<String>,
}

const SLOT_SEPARATOR: char = '~';

impl Slot {
    pub fn first(chat: &str) -> Self {
        Self {
            chat: chat.to_string(),
            name: None,
        }
    }

    pub fn new(chat: &str, name: Option<String>) -> Self {
        Self {
            chat: chat.to_string(),
            name,
        }
    }

    pub fn key(&self) -> String {
        match &self.name {
            None => self.chat.clone(),
            Some(name) => format!("{}{SLOT_SEPARATOR}{name}", self.chat),
        }
    }

    pub fn parse(key: &str) -> Self {
        match key.rsplit_once(SLOT_SEPARATOR) {
            Some((chat, name)) if !chat.is_empty() && valid_sandbox_name(name) => {
                Self::new(chat, Some(name.to_string()))
            }
            _ => Self::first(key),
        }
    }

    /// How a message names it: "the session’s sandbox", "sandbox “b”".
    fn label(&self) -> String {
        match &self.name {
            None => "the session’s sandbox".into(),
            Some(name) => format!("sandbox “{name}”"),
        }
    }
}

/// A tool's or an RPC's `sandbox`: absent or empty is the session's first;
/// else a name as the edge takes it.
pub fn sandbox_name(name: Option<&str>) -> Result<Option<String>, String> {
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if valid_sandbox_name(name) {
        Ok(Some(name.to_string()))
    } else {
        Err(format!(
            "`sandbox` names another sandbox of this session: 1 to 24 lowercase letters, digits \
             and dashes, starting with a letter or digit (like \"tests\" or \"build-arm\"), not \
             {name:?}. Leave it out for the session’s first sandbox."
        ))
    }
}

/// What the manager knows of a session.
pub struct SessionFolder {
    /// The session's working folder on this host.
    pub cwd: PathBuf,
    pub title: Option<String>,
}

/// The sessions on this host: where they work, and where their record goes.
pub trait Sessions: Send + Sync {
    /// `chat_id`'s folder, or why it has none here.
    fn folder(&self, chat_id: &str) -> Result<SessionFolder, String>;
    /// Write `record` to the session's synced row.
    fn write(&self, record: &SessionSandbox);
    /// Drop the session's row.
    fn clear(&self, chat_id: &str);
    /// The permission the session's agent works with now: its own setting,
    /// narrowed by a held run's (`agent_gate::Enforcement`). `None`: not
    /// known, taken as full access.
    fn level(&self, chat_id: &str) -> Option<SandboxLevel> {
        let _ = chat_id;
        None
    }
}

/// Where the edge is, and as whom it is called.
pub trait EdgeSource: Send + Sync {
    fn edge(&self) -> Result<Arc<dyn SandboxEdge>, String>;
    /// Whether this engine is a Cloud computer (sessions here get sandboxes
    /// without the local setting).
    fn is_cloud_computer(&self) -> bool;
    /// This computer's name, for the edge's lists.
    fn host_name(&self) -> Option<String> {
        None
    }
}

/// How long the manager waits for things; shorter in tests.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    pub ready_wait: Duration,
    pub activity_every: Duration,
    /// How long a dropped link to a running sandbox is redialled (with
    /// backoff) before the run is given up on: long enough for a laptop's
    /// sleep or a Wi-Fi switch (review finding 10).
    pub reconnect_for: Duration,
    /// How often a run's follower asks the edge whether the sandbox still
    /// runs. A stop keeps the machine's memory, so neither end of the link
    /// closes it: asking is the only way to learn that someone stopped the
    /// sandbox under the run.
    pub state_every: Duration,
    /// How often the host says it is still here for an awake sandbox that
    /// the person lets idle for good (the edge gives up on a host silent for
    /// a day).
    pub alive_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(2),
            ready_wait: Duration::from_secs(5 * 60),
            activity_every: ACTIVITY_EVERY,
            reconnect_for: Duration::from_secs(15 * 60),
            state_every: Duration::from_secs(10),
            alive_every: Duration::from_secs(60 * 60),
        }
    }
}

/// `CloudSandboxRun` params (the `sandbox_run` tool's input, with the chat).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunParams {
    pub chat_id: String,
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub needs: Option<SandboxNeeds>,
    /// For this command only: never stored or logged.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Which of the session's sandboxes (a name); none: its first.
    #[serde(default)]
    pub sandbox: Option<String>,
}

/// What came of a blocking run's changes.
#[derive(Default)]
struct Brought {
    files: Vec<ChangedFile>,
    outcome: PatchOutcome,
    /// Why they were held, and whether for safety.
    held: Option<(String, bool)>,
    executables: Vec<String>,
}

/// One session, as the host keeps it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    sandbox: Option<SandboxView>,
    /// The snapshot the sandbox has checked out, as it last confirmed.
    #[serde(default)]
    synced: Option<String>,
    #[serde(default)]
    state: SessionSandboxState,
    #[serde(default)]
    message: Option<String>,
    /// Newest first.
    #[serde(default)]
    runs: Vec<SandboxRun>,
    #[serde(default)]
    ports: Vec<SandboxPort>,
    #[serde(default)]
    held: Option<HeldPatch>,
    /// Needs the edge already clamped to the biggest there is: not asked again.
    #[serde(default)]
    clamped_for: Option<SandboxNeeds>,
    /// The top of the session's checkout, for its snapshot ref and a run
    /// recovered after a restart.
    #[serde(default)]
    root: Option<PathBuf>,
    /// The snapshot tree a held patch was made against, and why the review
    /// refused it (then Apply refuses too).
    #[serde(default)]
    held_base: Option<String>,
    #[serde(default)]
    held_safety: Option<String>,
    /// What becomes of each live run's changes, kept so a restart knows.
    #[serde(default)]
    back: BTreeMap<String, RunBack>,
    /// Its sandbox was deleted (Unix ms), and which: the record reads
    /// `deleted` until [`DELETED_KEPT`] has passed.
    #[serde(default)]
    deleted_at: Option<i64>,
    #[serde(default)]
    deleted_id: Option<String>,
    /// When the host first kept it (Unix ms; none from before several per
    /// session): the record lists a session's sandboxes oldest first.
    #[serde(default)]
    since: Option<i64>,
}

/// What becomes of a live run's changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunBack {
    /// They never come back, and why (a Read only session).
    #[serde(default)]
    skip: Option<String>,
    /// The session's folder inside the checkout when the session may write
    /// only there (Can edit): changes outside it are held.
    #[serde(default)]
    confine: Option<String>,
}

/// Where a run's changes go when it ends.
#[derive(Clone)]
enum Back {
    /// A background run, or one beside one: nothing comes back.
    Skip(Option<String>),
    /// A blocking run that synced.
    Bring {
        root: PathBuf,
        snapshot: git::Snapshot,
        confine: Option<String>,
        /// Hold whatever comes back, and why (a restart).
        hold: Option<String>,
    },
}

impl Entry {
    fn run_mut(&mut self, run_id: &str) -> Option<&mut SandboxRun> {
        self.runs.iter_mut().find(|r| r.id == run_id)
    }

    /// A live run: a background one (the session's turn keeps blocking
    /// runs apart), or one found alive again on the sandbox.
    fn live_other(&self) -> Option<&SandboxRun> {
        self.runs.iter().find(|r| r.is_live())
    }

    fn is_deleted(&self) -> bool {
        self.deleted_at.is_some() && self.sandbox.is_none()
    }
}

/// Keyed by [`Slot::key`].
#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    sessions: BTreeMap<String, Entry>,
}

impl Store {
    /// `chat`'s sandboxes, by slot.
    fn of_chat<'a>(&'a self, chat: &'a str) -> impl Iterator<Item = (Slot, &'a Entry)> + 'a {
        self.sessions
            .iter()
            .map(|(key, entry)| (Slot::parse(key), entry))
            .filter(move |(slot, _)| slot.chat == chat)
    }
}

/// The host's sandbox manager. Clones share it.
#[derive(Clone)]
pub struct CloudSandboxes {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    settings_path: PathBuf,
    device_id: String,
    sessions: Arc<dyn Sessions>,
    edge: Mutex<Arc<dyn EdgeSource>>,
    link: Arc<dyn SandboxLink>,
    store: Mutex<Store>,
    shutdown: tokio_util::sync::CancellationToken,
    /// Per slot: a sandbox's runs take turns.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Per chat: what reads or writes the session's folder (a snapshot, a
    /// patch applied) goes one at a time, whichever sandbox it is for.
    folders: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Per slot: runs between "ready" and "started" (connecting, syncing),
    /// which keep the sandbox busy for the edge as a live run does.
    working: Mutex<HashMap<String, u32>>,
    /// Live runs' mirrored output: bytes so far, and whether it ended.
    output: Mutex<HashMap<String, watch::Sender<(u64, bool)>>>,
    /// How many sandboxes may run and how agents use Cloud, as the edge last
    /// said.
    limits: Mutex<Option<(Instant, Limits)>>,
    /// When the edge was last told that the host of an idle sandbox is here.
    heard: Mutex<idle::Heard>,
    timing: Timing,
}

/// What the edge last said of the account's sandboxes.
#[derive(Debug, Clone, Default)]
struct Limits {
    /// How many may run; 0 with no cloud provider connected.
    at_once: u32,
    /// How many one session may have, at an older edge.
    per_session: u32,
    /// The person's own maximum, how many run and the warning. `None` from
    /// an older edge.
    r#use: Option<halterio_proto::CloudUse>,
    /// With 0: whether there is a provider to connect.
    offered: bool,
}

impl Limits {
    fn of(list: &halterio_proto::cloud_sandbox::CloudSandboxList) -> Self {
        Self {
            at_once: list.limit,
            per_session: list.session_limit,
            r#use: list.r#use.clone(),
            offered: true,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn new_run_id() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("r-{}", &id[..8])
}

/// "38 MB", "512 KB", "120 B".
fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// The last `max` bytes of `bytes`, cut at a line start when one is near,
/// as text.
fn tail_text(bytes: &[u8], max: usize) -> String {
    if bytes.len() <= max {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut start = bytes.len() - max;
    if let Some(newline) = bytes[start..].iter().position(|b| *b == b'\n')
        && newline < 512
    {
        start += newline + 1;
    }
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// Why `sandbox_id` no longer runs, when it doesn't: the edge's
/// `stopReason` for one stopping or stopped (`unknown` from an edge that
/// doesn't say), `deleted`, `error`. `None` while it runs or is on its way
/// up, and when the edge can't be asked (a network drop is not a stop).
async fn stopped_under(edge: &dyn SandboxEdge, sandbox_id: &str) -> Option<String> {
    let view = tokio::time::timeout(Duration::from_secs(8), edge.get(sandbox_id))
        .await
        .ok()?
        .ok()?;
    match view {
        None => Some("deleted".into()),
        Some(view) => match view.state.as_str() {
            "stopping" | "stopped" => Some(view.stop_reason.unwrap_or_else(|| "unknown".into())),
            "deleting" => Some("deleted".into()),
            "error" => Some("error".into()),
            _ => None,
        },
    }
}

/// What a run cut off by its sandbox stopping says: for the record
/// (`for_agent` false), or for the agent that waited on it, with what to
/// do next.
fn cut_note(why: &str, for_agent: bool) -> String {
    let (what, then) = match why {
        "person" => (
            "The user stopped the sandbox while a command ran, so it was cut off.",
            "Nothing came back from it. They stopped it on purpose: don’t run it again unless \
             they ask. Tell them what was cut off, and ask what they want next.",
        ),
        "provider" => (
            "The cloud provider stopped the sandbox while a command ran, so it was cut off.",
            "Nothing came back from it. Running it again starts the sandbox again; if the \
             provider refuses, tell the user what it says.",
        ),
        "deleted" => (
            "The sandbox was deleted while a command ran, so it was cut off.",
            "Nothing came back from it. Someone deleted it on purpose: ask the user before \
             running it again (the next run makes a new sandbox).",
        ),
        "error" => (
            "The sandbox’s machine failed while a command ran, so it was cut off.",
            "Nothing came back from it. Running it again starts the sandbox again.",
        ),
        _ => (
            "The sandbox was stopped while a command ran, so it was cut off.",
            "Nothing came back from it. Running it again wakes the sandbox.",
        ),
    };
    if for_agent {
        format!("{what} {then}")
    } else {
        what.to_string()
    }
}

/// What the agent reads for an edge refusal.
fn edge_message(error: &EdgeError) -> String {
    if error.at_agent_maximum() {
        return maximum::agent_message(error);
    }
    if error.is("sandbox_limit") {
        return edge::limit_message(error);
    }
    if error.is("gpu_unavailable") {
        return format!(
            "{} Run it without `gpu`, or on this computer.",
            error.message.trim_end_matches('.').to_owned() + "."
        );
    }
    if halterio_proto::cloud_provider_problem(&error.message).is_some() || error.nothing_connected()
    {
        return format!(
            "{} The command can run on this computer instead.",
            error.message
        );
    }
    error.message.clone()
}

/// A sandbox whose create failed before its machine ran: nothing to start
/// (`409 no_machine`), only to delete and make again.
fn never_ran(view: &SandboxView) -> bool {
    view.state == "error"
        && view.failed_action.as_deref() == Some("create")
        && view.address.is_none()
}

/// The end of the edge's message for a sandbox whose machine the provider
/// no longer has (`MACHINE_GONE` in `edge/src/cloud/sandboxes.ts`).
pub const MACHINE_GONE_HINT: &str = "Delete it and make a new one.";

/// A sandbox whose machine the provider lost (deleted after a long stop,
/// broken): starting it fails every time, so it is replaced (review
/// finding 13).
fn machine_gone(view: &SandboxView) -> bool {
    view.state == "error"
        && matches!(view.failed_action.as_deref(), Some("start" | "resize"))
        && view
            .error
            .as_deref()
            .is_some_and(|e| e.trim_end().ends_with(MACHINE_GONE_HINT))
}

/// `call`, again every `poll` while the edge answers `409 busy` (a lifecycle
/// of the sandbox is still running: an idle stop, a start, a create), until
/// `wait` has passed.
async fn when_not_busy<T, F, Fut>(
    poll: Duration,
    wait: Duration,
    mut call: F,
) -> Result<T, EdgeError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, EdgeError>>,
{
    let deadline = Instant::now() + wait;
    loop {
        match call().await {
            Err(error) if error.is("busy") && Instant::now() < deadline => {
                tokio::time::sleep(poll).await;
            }
            other => return other,
        }
    }
}

/// `cwd` inside the session: relative, no `..`.
fn relative_cwd(base: &Path, cwd: Option<&str>) -> Result<String, String> {
    let mut path = base.to_path_buf();
    if let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
        let cwd = Path::new(cwd);
        if cwd.is_absolute() {
            return Err("`cwd` is relative to the session’s folder".into());
        }
        for part in cwd.components() {
            match part {
                std::path::Component::Normal(part) => path.push(part),
                std::path::Component::CurDir => {}
                _ => return Err("`cwd` can’t leave the session’s folder".into()),
            }
        }
    }
    Ok(path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(part) => part.to_str().map(str::to_owned),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/"))
}

/// A run's deadline in seconds: the asked one, within the limits.
fn run_timeout(params: &RunParams) -> u64 {
    if params.background {
        params
            .timeout_secs
            .unwrap_or(MAX_BACKGROUND_SECS)
            .clamp(1, MAX_BACKGROUND_SECS)
    } else {
        params
            .timeout_secs
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS)
    }
}

impl CloudSandboxes {
    /// The manager for the engine whose data folder is `data_dir`.
    pub fn new(
        data_dir: &Path,
        device_id: &str,
        sessions: Arc<dyn Sessions>,
        edge: Arc<dyn EdgeSource>,
        link: Arc<dyn SandboxLink>,
    ) -> Self {
        Self::with_timing(data_dir, device_id, sessions, edge, link, Timing::default())
    }

    pub fn with_timing(
        data_dir: &Path,
        device_id: &str,
        sessions: Arc<dyn Sessions>,
        edge: Arc<dyn EdgeSource>,
        link: Arc<dyn SandboxLink>,
        timing: Timing,
    ) -> Self {
        let dir = data_dir.join("cloud-sandbox").join("host");
        let store = std::fs::read(dir.join("state.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                dir,
                settings_path: data_dir.join(SETTINGS_FILE),
                device_id: device_id.to_string(),
                sessions,
                edge: Mutex::new(edge),
                link,
                store: Mutex::new(store),
                shutdown: tokio_util::sync::CancellationToken::new(),
                turns: Mutex::default(),
                folders: Mutex::default(),
                working: Mutex::default(),
                output: Mutex::default(),
                limits: Mutex::default(),
                heard: Mutex::default(),
                timing,
            }),
        }
    }

    /// The Direct Link pairings file beside the state.
    pub fn links_file(data_dir: &Path) -> PathBuf {
        data_dir
            .join("cloud-sandbox")
            .join("host")
            .join("links.json")
    }

    /// Replace where the edge is (the engine attaches its sign-in after
    /// assembly).
    pub fn set_edge(&self, edge: Arc<dyn EdgeSource>) {
        *lock(&self.inner.edge) = edge;
        self.forget_limits();
    }

    fn edge_source(&self) -> Arc<dyn EdgeSource> {
        lock(&self.inner.edge).clone()
    }

    /// Follow runs left live by the last engine, and delete sandboxes of
    /// sessions archived or deleted here from now on.
    pub fn start(&self, workspace: crate::workspace_host::WorkspaceHost) {
        self.recover();
        wiring::spawn_sweeper(self.clone(), workspace, self.inner.shutdown.clone());
        wiring::spawn_idle_refresher(self.clone(), self.inner.shutdown.clone());
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    // ── Settings ────────────────────────────────────────────────────────────

    pub fn settings(&self) -> CloudSandboxSettings {
        std::fs::read(&self.inner.settings_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn set_settings(&self, change: &Value) -> Result<CloudSandboxSettings, String> {
        let mut settings = self.settings();
        if let Some(enabled) = change.get("enabled").and_then(Value::as_bool) {
            settings.enabled = enabled;
        }
        if let Some(local) = change.get("localSessions").and_then(Value::as_bool) {
            settings.local_sessions = local;
        }
        let bytes = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
        if let Some(dir) = self.inner.settings_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        halterio_rpc::private_fs::write_private_atomic(&self.inner.settings_path, &bytes)
            .map_err(|e| format!("saving {SETTINGS_FILE}: {e}"))?;
        self.forget_limits();
        Ok(settings)
    }

    /// Whether sessions here may use sandboxes at all, by the switches.
    fn switched_on(&self) -> Result<(), String> {
        let settings = self.settings();
        if !settings.enabled {
            return Err("Sandboxes are turned off on this computer (Settings → Cloud).".into());
        }
        if !self.edge_source().is_cloud_computer() && !settings.local_sessions {
            return Err(
                "Sandboxes are off for sessions on this computer (Settings → Cloud → Sandboxes)."
                    .into(),
            );
        }
        Ok(())
    }

    /// Whether `chat_id`'s agent gets the sandbox tools: the switches, an
    /// edge to call, and a cloud provider to run them on (`limit > 0`).
    pub async fn tools(&self, chat_id: &str) -> Result<(), String> {
        self.switched_on()?;
        self.inner.sessions.folder(chat_id)?;
        let limits = self.limits().await?;
        if limits.at_once > 0 {
            return Ok(());
        }
        Err(if limits.offered {
            "Sandboxes run in the user’s own cloud provider account, and none is \
             connected. They can connect one in Settings → Cloud."
                .into()
        } else {
            "Sandboxes aren’t available for this account yet.".into()
        })
    }

    /// How many sandboxes may run and how agents use Cloud, read from the
    /// edge at most every ten minutes. None at all is asked again
    /// after one: a provider connected on another device doesn't clear this.
    /// An edge that fails for a moment says nothing about the provider, and
    /// isn't remembered.
    async fn limits(&self) -> Result<Limits, String> {
        let kept = |at_once| Duration::from_secs(if at_once == 0 { 60 } else { 600 });
        if let Some((at, limits)) = &*lock(&self.inner.limits)
            && at.elapsed() < kept(limits.at_once)
        {
            return Ok(limits.clone());
        }
        let edge = self.edge_source().edge()?;
        let read = async {
            match edge.list().await {
                Ok(list) => Ok(Limits::of(&list)),
                Err(e) if e.nothing_connected() => Ok(Limits {
                    // Not told: as it always was.
                    offered: edge.offers_provider().await.unwrap_or(true),
                    ..Limits::default()
                }),
                Err(e) => Err(e.message),
            }
        };
        let limits = tokio::time::timeout(Duration::from_secs(8), read)
            .await
            .map_err(|_| "Halterio’s servers didn’t answer in time".to_string())??;
        *lock(&self.inner.limits) = Some((Instant::now(), limits.clone()));
        Ok(limits)
    }

    fn remember_limits(&self, list: &halterio_proto::cloud_sandbox::CloudSandboxList) {
        *lock(&self.inner.limits) = Some((Instant::now(), Limits::of(list)));
    }

    /// Ask the edge again next time: a provider was connected or
    /// disconnected here, or how agents use Cloud changed.
    pub fn forget_limits(&self) {
        *lock(&self.inner.limits) = None;
    }

    // ── State ───────────────────────────────────────────────────────────────

    fn save(&self, store: &Store) {
        let bytes = serde_json::to_vec_pretty(store).unwrap_or_default();
        let _ = std::fs::create_dir_all(&self.inner.dir);
        if let Err(error) = halterio_rpc::private_fs::write_private_atomic(
            &self.inner.dir.join("state.json"),
            &bytes,
        ) {
            tracing::warn!(%error, "cloud sandbox: saving the state failed");
        }
    }

    /// Change `slot`'s entry, save, and write its session's record.
    fn update<R>(&self, slot: &Slot, change: impl FnOnce(&mut Entry) -> R) -> R {
        let (result, record) = {
            let mut store = lock(&self.inner.store);
            let entry = store.sessions.entry(slot.key()).or_insert_with(|| Entry {
                since: Some(now_ms()),
                ..Default::default()
            });
            let result = change(entry);
            let record = self.record_in(&store, &slot.chat);
            self.save(&store);
            (result, record)
        };
        if let Some(record) = record {
            self.inner.sessions.write(&record);
        }
        result
    }

    fn entry(&self, slot: &Slot) -> Option<Entry> {
        lock(&self.inner.store).sessions.get(&slot.key()).cloned()
    }

    fn set_state(&self, slot: &Slot, state: SessionSandboxState, message: Option<&str>) {
        self.update(slot, |entry| {
            entry.state = state;
            entry.message = message.map(str::to_owned);
        });
    }

    fn record_of(&self, slot: &Slot, entry: &Entry) -> SessionSandbox {
        let size = entry.sandbox.as_ref().map(|s| &s.size);
        let run = entry
            .runs
            .iter()
            .find(|r| r.is_live() && !r.background)
            .or_else(|| entry.runs.first());
        SessionSandbox {
            session_id: slot.chat.clone(),
            sandbox_id: entry
                .sandbox
                .as_ref()
                .map(|s| s.id.clone())
                .or_else(|| entry.deleted_id.clone()),
            host_device_id: self.inner.device_id.clone(),
            state: entry.state,
            message: entry.message.clone(),
            machine: entry
                .sandbox
                .as_ref()
                .map(|s| s.machine.clone())
                .filter(|m| !m.is_empty()),
            cores: size.map(|s| s.vcpu).filter(|v| *v > 0),
            memory_gb: size.map(|s| s.memory_gb).filter(|m| *m > 0.0),
            run: run.map(SandboxRun::summary),
            runs: entry
                .runs
                .iter()
                .take(halterio_proto::cloud_sandbox::RECORD_RUNS)
                .map(SandboxRun::summary)
                .collect(),
            live_runs: entry
                .runs
                .iter()
                .filter(|r| r.is_live() && r.background)
                .count() as u32,
            ports: entry.ports.clone(),
            seconds: entry.sandbox.as_ref().map_or(0.0, |s| s.seconds),
            held_patch: entry.held.clone(),
            updated_at: now_ms(),
            name: slot.name.clone(),
            others: Vec::new(),
            more_sandboxes: 0,
            more_at_work: 0,
        }
    }

    /// `chat`'s record: its first sandbox at the top level (when it has
    /// none, or only a deleted one beside live named ones, its oldest named
    /// one), the others in `others`, oldest first.
    fn record_in(&self, store: &Store, chat: &str) -> Option<SessionSandbox> {
        let mut slots: Vec<(Slot, &Entry)> = store.of_chat(chat).collect();
        slots.sort_by_key(|(slot, entry)| {
            (
                entry.is_deleted(),
                slot.name.is_some(),
                entry.since.unwrap_or(0),
                slot.name.clone(),
            )
        });
        let mut slots = slots.into_iter();
        let (top, entry) = slots.next()?;
        let mut record = self.record_of(&top, entry);
        let mut others: Vec<SessionSandbox> = slots
            .map(|(slot, entry)| self.record_of(&slot, entry))
            .collect();
        // Oldest first among the others, the first sandbox ahead of them.
        others.sort_by_key(|o| o.name.is_some());
        record.others = others;
        Some(record)
    }

    /// `chat_id`'s record as it stands (all of its sandboxes), if it has a
    /// sandbox.
    pub fn record(&self, chat_id: &str) -> Option<SessionSandbox> {
        let store = lock(&self.inner.store);
        self.record_in(&store, chat_id)
    }

    /// One sandbox's record (no `others`).
    fn slot_record(&self, slot: &Slot) -> Option<SessionSandbox> {
        let store = lock(&self.inner.store);
        store
            .sessions
            .get(&slot.key())
            .map(|entry| self.record_of(slot, entry))
    }

    /// `chat`'s sandboxes the host keeps.
    fn slots_of(&self, chat: &str) -> Vec<Slot> {
        lock(&self.inner.store)
            .of_chat(chat)
            .map(|(slot, _)| slot)
            .collect()
    }

    fn turn(&self, slot: &Slot) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.inner.turns)
            .entry(slot.key())
            .or_default()
            .clone()
    }

    /// The session's folder lock (see [`Inner::folders`]).
    fn folder_lock(&self, chat: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.inner.folders)
            .entry(chat.to_string())
            .or_default()
            .clone()
    }

    fn run_dir(&self, slot: &Slot) -> PathBuf {
        self.inner
            .dir
            .join("runs")
            .join(git::safe_name(&slot.key()))
    }

    fn log_path(&self, slot: &Slot, run_id: &str) -> PathBuf {
        self.run_dir(slot)
            .join(format!("{}.log", git::safe_name(run_id)))
    }

    fn held_path(&self, slot: &Slot) -> PathBuf {
        self.inner
            .dir
            .join("held")
            .join(format!("{}.patch", git::safe_name(&slot.key())))
    }

    // ── Busy, for the edge ──────────────────────────────────────────────────

    fn working(&self, slot: &Slot, more: bool) {
        let mut working = lock(&self.inner.working);
        let count = working.entry(slot.key()).or_default();
        if more {
            *count += 1;
        } else {
            *count = count.saturating_sub(1);
            if *count == 0 {
                working.remove(&slot.key());
            }
        }
    }

    /// Whether the host is at work on `slot`'s sandbox: a run getting ready
    /// to start there, or one alive.
    fn is_busy(&self, slot: &Slot) -> bool {
        lock(&self.inner.working)
            .get(&slot.key())
            .is_some_and(|n| *n > 0)
            || self
                .entry(slot)
                .is_some_and(|e| e.runs.iter().any(SandboxRun::is_live))
    }

    /// Tell the edge whether the host is at work on `sandbox_id`.
    async fn post_busy(
        &self,
        edge: &dyn SandboxEdge,
        sandbox_id: &str,
        busy: bool,
        title: Option<&str>,
    ) {
        let activity = Activity {
            busy: Some(busy),
            session_title: title.map(str::to_owned),
            ..Default::default()
        };
        if let Err(error) = edge.activity(sandbox_id, &activity).await {
            tracing::debug!(%error, "cloud sandbox: busy post failed");
        }
    }

    // ── A run ───────────────────────────────────────────────────────────────

    /// The `sandbox_run` tool: get the sandbox ready, sync, run, and for a
    /// blocking run bring the changes back. `params.sandbox` names one the
    /// session adds beside its first (made on its first run).
    pub async fn run(&self, params: RunParams) -> Result<SandboxRunResult, String> {
        let slot = Slot::new(&params.chat_id, sandbox_name(params.sandbox.as_deref())?);
        let command = params.command.trim().to_string();
        if command.is_empty() {
            return Err("`command` is empty: say what to run.".into());
        }
        self.switched_on()?;
        let folder = self.inner.sessions.folder(&slot.chat)?;
        let root = git::toplevel(&folder.cwd).await?;
        let base = folder
            .cwd
            .canonicalize()
            .ok()
            .zip(root.canonicalize().ok())
            .and_then(|(cwd, root)| cwd.strip_prefix(&root).ok().map(Path::to_path_buf))
            .unwrap_or_default();
        let cwd = relative_cwd(&base, params.cwd.as_deref())?;
        let needs = params.needs.unwrap_or_default();
        let edge = self.edge_source().edge()?;
        // Review finding 4: the patch is applied outside the agent's own OS
        // sandbox, so it can't do more than the session may. Read only:
        // nothing comes back. Can edit: only inside the session's folder.
        let level = self.inner.sessions.level(&slot.chat);
        let read_only = level == Some(SandboxLevel::ReadOnly);
        let confine = (level == Some(SandboxLevel::WorkspaceWrite))
            .then(|| relative_cwd(&base, None).unwrap_or_default());
        let title = folder.title.clone();

        let mut notes = Notes::default();
        let turn = self.turn(&slot);
        let asked = Instant::now();
        let held_turn = turn.lock_owned().await;
        if asked.elapsed() > Duration::from_secs(1) {
            notes.steps.push(format!(
                "Waited {} s for {}’s other run to finish",
                asked.elapsed().as_secs(),
                match &slot.name {
                    None => "this session".to_string(),
                    Some(name) => format!("sandbox “{name}”"),
                }
            ));
        }
        // Review finding 9: a resize stops the machine, and a background
        // run with it. Say so instead.
        if let Some(entry) = self.entry(&slot)
            && let Some(view) = &entry.sandbox
            && let Some(live) = entry.live_other()
            && (needs.gpu || !needs.met_by(&view.size))
            && !needs.is_empty()
            && entry.clamped_for != Some(needs)
        {
            return Err(format!(
                "The sandbox would have to be resized for `needs`, which stops it, and background \
                 run {} is still going. Stop it first with sandbox_stop_run (or run this without \
                 `needs`).",
                live.id
            ));
        }
        self.update(&slot, |entry| entry.root = Some(root.clone()));
        let sandbox = match self
            .ready(&slot, title.as_deref(), &needs, edge.as_ref(), &mut notes)
            .await
        {
            Ok(sandbox) => sandbox,
            Err(refusal) => {
                self.failed(&slot, &refusal.person);
                return Err(refusal.agent);
            }
        };
        // From here until the run is alive (connecting, syncing) the host is
        // at work on it: the edge mustn't stop it to make room.
        self.working(&slot, true);
        self.post_busy(edge.as_ref(), &sandbox.id, true, title.as_deref())
            .await;
        let started = self
            .start_run(
                &slot,
                sandbox,
                &params,
                &command,
                &cwd,
                &root,
                &needs,
                title.as_deref(),
                read_only,
                confine.clone(),
                edge.as_ref(),
                &mut notes,
            )
            .await;
        self.working(&slot, false);
        let (run, sandbox, snapshot) = match started {
            Ok(started) => started,
            Err(refusal) => {
                self.failed(&slot, &refusal.person);
                // Done with it for now: it needn't be held for the edge's
                // silent window.
                if !self.is_busy(&slot)
                    && let Some(sandbox) = self.entry(&slot).and_then(|e| e.sandbox)
                {
                    self.post_busy(edge.as_ref(), &sandbox.id, false, title.as_deref())
                        .await;
                }
                return Err(refusal.agent);
            }
        };
        let run_id = run.id.clone();
        self.activity(edge.as_ref(), &sandbox.id, &run, title.as_deref(), true)
            .await;
        tracing::info!(chat = %slot.chat, sandbox = ?slot.name, run = %run_id, background = params.background, "cloud sandbox: run started");

        if params.background {
            drop(held_turn);
            let this = self.clone();
            let id = run_id.clone();
            let follow_slot = slot.clone();
            tokio::spawn(async move {
                this.follow(&follow_slot, &id, Back::Skip(None), title.as_deref())
                    .await;
            });
            let brief = self.brief(&slot);
            return Ok(SandboxRunResult {
                run_id: run_id.clone(),
                command,
                cwd,
                background: true,
                exit_code: None,
                timed_out: false,
                duration_ms: 0,
                output: String::new(),
                output_bytes: 0,
                output_complete: false,
                sandbox: brief,
                changed_files: Vec::new(),
                patch: PatchOutcome::Skipped,
                held_reason: None,
                executables: Vec::new(),
                next: notes.with_warning(format!(
                    "It runs in the background, as long as any process it started does. Read its \
                     output with sandbox_output {{run: \"{run_id}\"}}, stop it with \
                     sandbox_stop_run. Until it stops, other runs in {} don’t sync your edits. \
                     For a server, sandbox_expose gives a URL.",
                    match &slot.name {
                        None => "this sandbox".to_string(),
                        Some(name) => format!("sandbox “{name}”"),
                    }
                )),
                steps: notes.steps,
                warning: notes.warning,
            });
        }

        // A blocking run: follow it to the end, then bring its changes back.
        // In a task of its own, so a dropped call doesn't leave the run
        // unfollowed.
        let back = match (&snapshot, read_only) {
            (_, true) => Back::Skip(Some(READ_ONLY_NOTE.to_string())),
            (None, false) => Back::Skip(None),
            (Some(snapshot), false) => Back::Bring {
                root: root.clone(),
                snapshot: snapshot.clone(),
                confine,
                hold: None,
            },
        };
        let follower = {
            let this = self.clone();
            let follow_slot = slot.clone();
            let id = run_id.clone();
            let title = title.clone();
            tokio::spawn(
                async move { this.follow(&follow_slot, &id, back, title.as_deref()).await },
            )
        };
        let ended = follower.await.ok().flatten();
        drop(held_turn);
        let run = ended.unwrap_or_else(|| run.clone());
        let output = self.tail(&slot, &run);
        let output_complete = run.output_bytes as usize <= TAIL_BYTES;
        let timeout = run_timeout(&params);
        let mut next = Vec::new();
        if !output_complete {
            next.push(format!(
                "Output was {}; this is the end of it. Read the rest with sandbox_output {{run: \
                 \"{run_id}\", offset: 0}}.",
                human_bytes(run.output_bytes)
            ));
        }
        match run.patch {
            Some(PatchOutcome::Applied) => next.push(
                "Its changes to the session’s files are in your folder now (not committed).".into(),
            ),
            Some(PatchOutcome::Held) if run.held_for_safety => next.push(format!(
                "Its changes weren’t applied: {} They can’t be applied; tell the user, and run \
                 it again without whatever made them.",
                run.held_reason.as_deref().unwrap_or_default()
            )),
            Some(PatchOutcome::Held) => next.push(format!(
                "Its changes weren’t applied: {} They’re kept: sandbox_status{} shows them; the \
                 user can apply or drop them, or run it again.",
                run.held_reason.as_deref().unwrap_or(FOLDER_CHANGED_NOTE),
                match &slot.name {
                    None => String::new(),
                    Some(name) => format!(" {{sandbox: \"{name}\"}}"),
                }
            )),
            Some(PatchOutcome::Skipped) if read_only => next.push(READ_ONLY_NOTE.into()),
            _ => {}
        }
        if !run.executables.is_empty() {
            next.push(format!(
                "It made these files executable: {}.",
                run.executables.join(", ")
            ));
        }
        if run.stopped_leftovers {
            next.push(
                "It left processes running when its command ended; they were stopped with it. \
                 Start servers with background: true."
                    .into(),
            );
        }
        if let Some(why) = &run.sandbox_stopped {
            next.push(cut_note(why, true));
        }
        if run.timed_out {
            next.push(format!(
                "It hit its {timeout} s timeout and was stopped. For longer work pass \
                 timeout_secs, or background: true."
            ));
        }
        Ok(SandboxRunResult {
            run_id,
            command,
            cwd,
            background: false,
            exit_code: run.exit_code,
            timed_out: run.timed_out,
            duration_ms: run.duration_ms.unwrap_or_default(),
            output,
            output_bytes: run.output_bytes,
            output_complete,
            sandbox: self.brief(&slot),
            changed_files: run.changed_files.clone(),
            patch: run.patch.unwrap_or_default(),
            held_reason: run.held_reason.clone(),
            executables: run.executables.clone(),
            next: notes.with_warning(next.join(" ")),
            steps: notes.steps,
            warning: notes.warning,
        })
    }

    /// From a ready sandbox to a started run: connect (waking the sandbox
    /// once if the edge stopped it meanwhile), follow again what it still
    /// runs, sync, and start the command. The run is in the record, alive,
    /// when this returns; with the sandbox it runs on and the snapshot it
    /// synced (none beside a background run).
    #[allow(clippy::too_many_arguments)]
    async fn start_run(
        &self,
        slot: &Slot,
        mut sandbox: SandboxView,
        params: &RunParams,
        command: &str,
        cwd: &str,
        root: &Path,
        needs: &SandboxNeeds,
        title: Option<&str>,
        read_only: bool,
        confine: Option<String>,
        edge: &dyn SandboxEdge,
        notes: &mut Notes,
    ) -> Result<(SandboxRun, SandboxView, Option<git::Snapshot>), Refusal> {
        let (client, head) = match self.dial(slot, &sandbox, edge).await {
            Ok(dialled) => dialled,
            Err(error) => {
                // At the person's maximum the edge stops an idle sandbox to make
                // room for another; one stopped between `ready` and here is
                // woken and dialled again, once.
                let now = edge.get(&sandbox.id).await.ok().flatten();
                match now {
                    Some(view)
                        if matches!(view.state.as_str(), "stopped" | "stopping" | "starting") =>
                    {
                        tracing::info!(sandbox = %sandbox.id, state = %view.state, "cloud sandbox: stopped before the run; waking it");
                        self.inner.link.forget_connection(&sandbox.id);
                        sandbox = self.ready(slot, title, needs, edge, notes).await?;
                        self.post_busy(edge, &sandbox.id, true, title).await;
                        self.dial(slot, &sandbox, edge).await?
                    }
                    // Up, and it didn't answer: a link left from before its
                    // machine last stopped (a stop keeps the machine's
                    // memory, so nothing closed it), or the provider's relay
                    // still settling after a start. A new link, twice.
                    Some(view) if view.is_ready() => {
                        let mut dialled = Err(error);
                        for wait in [1u32, 4] {
                            tracing::info!(sandbox = %sandbox.id, error = ?dialled.as_ref().err(), "cloud sandbox: no answer from a ready sandbox; dialling again");
                            tokio::time::sleep(self.inner.timing.poll.saturating_mul(wait)).await;
                            self.inner.link.forget_connection(&sandbox.id);
                            dialled = self.dial(slot, &sandbox, edge).await;
                            if dialled.is_ok() {
                                break;
                            }
                        }
                        dialled?
                    }
                    _ => return Err(error.into()),
                }
            }
        };
        self.reconcile(slot, &client, &head, title).await;
        let background_alive = self
            .entry(slot)
            .and_then(|e| e.live_other().map(|r| r.id.clone()));
        let snapshot = match &background_alive {
            None => Some(
                self.sync(
                    slot,
                    root,
                    &client,
                    head["head"].as_str(),
                    (edge, &sandbox.id, title),
                    &mut notes.steps,
                )
                .await?,
            ),
            Some(live) => {
                notes.steps.push(format!(
                    "Didn’t sync: background run {live} is still going, so this ran on the files \
                     the sandbox already had"
                ));
                None
            }
        };

        let run_id = new_run_id();
        let started_at = now_ms();
        client
            .call(
                methods::CLOUD_SANDBOX_ENGINE_EXEC,
                json!({
                    "session": slot.key(),
                    "runId": run_id,
                    "command": command,
                    "cwd": cwd,
                    "env": params.env,
                    "timeoutSecs": run_timeout(params),
                    "background": params.background,
                }),
            )
            .await
            .map_err(|e| format!("The sandbox couldn’t start the command: {e}"))?;
        let run = SandboxRun {
            id: run_id.clone(),
            command: command.to_string(),
            cwd: cwd.to_string(),
            background: params.background,
            started_at,
            snapshot: snapshot.as_ref().map(|s| s.commit.clone()),
            cores: Some(sandbox.size.vcpu).filter(|c| *c > 0),
            ..Default::default()
        };
        let _ = std::fs::create_dir_all(self.run_dir(slot));
        let _ = std::fs::File::create(self.log_path(slot, &run_id));
        lock(&self.inner.output).insert(run_id.clone(), watch::channel((0, false)).0);
        let back_kept = RunBack {
            skip: read_only.then(|| READ_ONLY_NOTE.to_string()),
            confine,
        };
        let dropped = self.update(slot, |entry| {
            entry.runs.insert(0, run.clone());
            let dropped: Vec<String> = entry
                .runs
                .iter()
                .skip(KEPT_RUNS)
                .map(|r| r.id.clone())
                .collect();
            entry.runs.truncate(KEPT_RUNS);
            entry.back.insert(run_id.clone(), back_kept);
            entry.state = SessionSandboxState::Running;
            entry.message = None;
            dropped
        });
        // Review finding 6: a run that drops off the list takes its log.
        for id in dropped {
            let _ = std::fs::remove_file(self.log_path(slot, &id));
        }
        Ok((run, sandbox, snapshot))
    }

    /// Connect to `sandbox`'s engine and read what it has checked out.
    async fn dial(
        &self,
        slot: &Slot,
        sandbox: &SandboxView,
        edge: &dyn SandboxEdge,
    ) -> Result<(Arc<RpcClient>, Value), String> {
        let client = self.connect(slot, sandbox, edge).await?;
        match client
            .call(
                methods::CLOUD_SANDBOX_ENGINE_HEAD,
                json!({ "session": slot.key() }),
            )
            .await
        {
            Ok(head) => Ok((client, head)),
            Err(error) => {
                self.inner.link.forget_connection(&sandbox.id);
                Err(format!("The sandbox didn’t answer: {error}"))
            }
        }
    }

    /// Runs the sandbox says are alive that this host had given up on
    /// (a long network drop, a restart) are followed again; runs it doesn't
    /// know at all are stopped (review finding 10).
    async fn reconcile(&self, slot: &Slot, client: &RpcClient, head: &Value, title: Option<&str>) {
        let Some(live) = head.get("live").and_then(Value::as_array) else {
            return;
        };
        let mut stopped_any = false;
        let mut cut_ids: Vec<String> = Vec::new();
        for id in live.iter().filter_map(Value::as_str) {
            let known = self
                .entry(slot)
                .and_then(|e| e.runs.iter().find(|r| r.id == id).cloned());
            match known {
                Some(run) if run.is_live() => {}
                // Cut off when the sandbox was stopped under it, and its
                // caller was told so. A stop keeps the machine's memory, so
                // the command woke up with the machine: end it.
                Some(run) if run.sandbox_stopped.is_some() => {
                    tracing::info!(chat = %slot.chat, run = %id, "cloud sandbox: stopping a run the sandbox's stop cut off");
                    let _ = client
                        .call(
                            methods::CLOUD_SANDBOX_ENGINE_KILL,
                            json!({ "session": slot.key(), "runId": id }),
                        )
                        .await;
                    stopped_any = true;
                    cut_ids.push(id.to_string());
                }
                Some(_) => {
                    tracing::info!(chat = %slot.chat, run = %id, "cloud sandbox: a run given up on is still going; following it again");
                    self.update(slot, |entry| {
                        if let Some(run) = entry.run_mut(id) {
                            run.ended_at = None;
                            run.duration_ms = None;
                            run.stopped = false;
                            run.patch = None;
                        }
                        entry.back.insert(id.to_string(), RunBack::default());
                        entry.state = SessionSandboxState::Running;
                    });
                    lock(&self.inner.output).insert(id.to_string(), watch::channel((0, false)).0);
                    let this = self.clone();
                    let slot = slot.clone();
                    let run = id.to_string();
                    let title = title.map(str::to_owned);
                    tokio::spawn(async move {
                        this.follow(&slot, &run, Back::Skip(None), title.as_deref())
                            .await;
                    });
                }
                None => {
                    tracing::info!(chat = %slot.chat, run = %id, "cloud sandbox: stopping a run this host doesn't know");
                    let _ = client
                        .call(
                            methods::CLOUD_SANDBOX_ENGINE_KILL,
                            json!({ "session": slot.key(), "runId": id }),
                        )
                        .await;
                    stopped_any = true;
                }
            }
        }
        // The sandbox won't check files out while a run lives: wait for the
        // ones stopped to end (a TERM, then a KILL 5 s later).
        let deadline = Instant::now() + Duration::from_secs(15);
        while stopped_any && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let unknown = match client
                .call(
                    methods::CLOUD_SANDBOX_ENGINE_HEAD,
                    json!({ "session": slot.key() }),
                )
                .await
            {
                Ok(head) => head["live"].as_array().is_some_and(|live| {
                    let entry = self.entry(slot).unwrap_or_default();
                    live.iter().filter_map(Value::as_str).any(|id| {
                        cut_ids.iter().any(|cut| cut == id)
                            || !entry.runs.iter().any(|r| r.id == id)
                    })
                }),
                Err(_) => false,
            };
            stopped_any = unknown;
        }
    }

    fn brief(&self, slot: &Slot) -> SandboxBrief {
        let entry = self.entry(slot).unwrap_or_default();
        let view = entry.sandbox.unwrap_or_default();
        SandboxBrief {
            id: view.id,
            name: slot.name.clone(),
            state: entry.state,
            machine: view.machine,
            cores: view.size.vcpu,
            memory_gb: view.size.memory_gb,
            clamped: view.clamped,
        }
    }

    fn failed(&self, slot: &Slot, error: &str) {
        self.set_state(slot, SessionSandboxState::Error, Some(error));
    }

    /// The session's sandbox, created, woken or resized as `needs` asks,
    /// and ready.
    async fn ready(
        &self,
        slot: &Slot,
        title: Option<&str>,
        needs: &SandboxNeeds,
        edge: &dyn SandboxEdge,
        notes: &mut Notes,
    ) -> Result<SandboxView, Refusal> {
        let known = self.entry(slot).and_then(|e| e.sandbox);
        let mut view = match &known {
            Some(known) => edge
                .get(&known.id)
                .await
                .map_err(|e| Refusal::from(&e))?
                .filter(|v| v.state != "deleting"),
            None => None,
        };
        // A create that failed before the machine ran has nothing to start
        // (`409 no_machine`), and a machine the provider lost never starts
        // again: delete it, and make a new one once it's gone (until then
        // the same key answers the old one).
        if let Some(failed) = view
            .as_ref()
            .filter(|v| never_ran(v) || machine_gone(v))
            .cloned()
        {
            self.replace(slot, &failed, edge, &mut notes.steps).await?;
            view = None;
        }
        if view.is_none() {
            let mut made = self.create(slot, title, needs, edge, notes).await?;
            // The key answered an earlier create that failed and whose answer
            // never got here (the request timed out): this run asked for a
            // sandbox, not for that error, so replace it now.
            if never_ran(&made) {
                self.replace(slot, &made, edge, &mut notes.steps).await?;
                made = self.create(slot, title, needs, edge, notes).await?;
            }
            view = Some(made);
        }
        let mut view = view.unwrap_or_default();

        let clamped_before = self
            .entry(slot)
            .and_then(|e| e.clamped_for)
            .is_some_and(|c| c == *needs);
        if (needs.gpu || !needs.met_by(&view.size)) && !needs.is_empty() && !clamped_before {
            self.set_state(
                slot,
                SessionSandboxState::Starting,
                Some("Resizing the sandbox"),
            );
            let timing = &self.inner.timing;
            let mut resized = when_not_busy(timing.poll, timing.ready_wait, || {
                edge.resize(&view.id, needs)
            })
            .await
            .map_err(|e| Refusal::from(&e))?;
            notes.heed(&mut resized);
            let fresh = resized.fresh == Some(true);
            if fresh {
                self.inner.link.forget(&resized.id);
            }
            notes.steps.push(format!(
                "Resized the sandbox to {}{}{}",
                resized.size.label(),
                if resized.clamped {
                    " (the biggest there is)"
                } else {
                    ""
                },
                if fresh {
                    "; its disk is new, so everything syncs again"
                } else {
                    ""
                }
            ));
            let clamped = resized.clamped.then_some(*needs);
            let stored = resized.clone();
            self.update(slot, |entry| {
                entry.sandbox = Some(stored);
                entry.clamped_for = clamped;
                if fresh {
                    entry.synced = None;
                }
            });
            view = resized;
        }

        let deadline = Instant::now() + self.inner.timing.ready_wait;
        let mut started = false;
        let mut replaced = false;
        // Waited for it (a create, a start, a resize): an open connection
        // is to the machine as it was, which closed under it.
        let mut waited = false;
        loop {
            match view.state.as_str() {
                "ready" => break,
                // A create that failed has no machine to start: say why.
                // The next run replaces it (above).
                "error" if never_ran(&view) => {
                    return Err(format!(
                        "The sandbox couldn’t be created: {}",
                        view.error.as_deref().unwrap_or("no reason given")
                    )
                    .into());
                }
                // Its machine is gone (found on waking it): a new one, once.
                "error" if machine_gone(&view) && !replaced => {
                    replaced = true;
                    let gone = view.clone();
                    self.replace(slot, &gone, edge, &mut notes.steps).await?;
                    view = self.create(slot, title, needs, edge, notes).await?;
                    continue;
                }
                "stopped" | "error" if !started => {
                    started = true;
                    self.set_state(
                        slot,
                        SessionSandboxState::Starting,
                        Some("Waking the sandbox"),
                    );
                    let timing = &self.inner.timing;
                    view = when_not_busy(timing.poll, timing.ready_wait, || {
                        edge.action(&view.id, Action::Start)
                    })
                    .await
                    .map_err(|e| Refusal::from(&e))?;
                    notes.heed(&mut view);
                    notes.steps.push("Woke the sandbox".into());
                    continue;
                }
                "error" => {
                    return Err(format!(
                        "The sandbox failed: {}",
                        view.error.as_deref().unwrap_or("no reason given")
                    )
                    .into());
                }
                "deleting" => {
                    return Err("The sandbox is being deleted. Try again in a minute.".into());
                }
                "provisioning" => self.set_state(
                    slot,
                    SessionSandboxState::Creating,
                    Some("The sandbox is starting up"),
                ),
                _ => self.set_state(
                    slot,
                    SessionSandboxState::Starting,
                    Some("Waiting for the sandbox"),
                ),
            }
            if Instant::now() >= deadline {
                return Err(
                    "The sandbox didn’t become ready in time. Try again in a minute.".into(),
                );
            }
            waited = true;
            tokio::time::sleep(self.inner.timing.poll).await;
            view = edge
                .get(&view.id)
                .await
                .map_err(|e| Refusal::from(&e))?
                .ok_or("The sandbox went away while starting.")?;
        }
        if waited {
            self.inner.link.forget_connection(&view.id);
        }
        let stored = view.clone();
        self.update(slot, |entry| {
            entry.sandbox = Some(stored);
            entry.state = SessionSandboxState::Idle;
            entry.message = None;
        });
        Ok(view)
    }

    /// Ask the edge for the session's sandbox (the same key answers the
    /// same one).
    async fn create(
        &self,
        slot: &Slot,
        title: Option<&str>,
        needs: &SandboxNeeds,
        edge: &dyn SandboxEdge,
        notes: &mut Notes,
    ) -> Result<SandboxView, Refusal> {
        let known = self.entry(slot).and_then(|e| e.sandbox);
        self.set_state(
            slot,
            SessionSandboxState::Creating,
            Some("Asking for a sandbox"),
        );
        let mut created = edge
            .create(
                &CreateSandbox {
                    // The first keeps the key it always had, so a sandbox
                    // made before several per session still answers.
                    key: match &slot.name {
                        None => format!("{}:{}", self.inner.device_id, slot.chat),
                        Some(name) => format!("{}:{}:{name}", self.inner.device_id, slot.chat),
                    },
                    session_id: slot.chat.clone(),
                    session_title: title.map(str::to_owned),
                    name: slot.name.clone(),
                    host_device_id: self.inner.device_id.clone(),
                    host_name: self.edge_source().host_name(),
                    needs: None,
                }
                .with_needs(needs),
            )
            .await
            .map_err(|e| Refusal::from(&e))?;
        notes.heed(&mut created);
        if known.as_ref().is_some_and(|k| k.id != created.id) {
            self.inner
                .link
                .forget(&known.as_ref().map(|k| k.id.clone()).unwrap_or_default());
        }
        notes.steps.push(format!(
            "Created {} ({}{})",
            match &slot.name {
                None => "a sandbox".to_string(),
                Some(name) => format!("sandbox “{name}”"),
            },
            created.size.label(),
            if created.clamped {
                ", the biggest there is"
            } else {
                ""
            }
        ));
        let fresh = created.clone();
        self.update(slot, |entry| {
            if entry.sandbox.as_ref().is_none_or(|s| s.id != fresh.id) {
                entry.synced = None;
            }
            entry.sandbox = Some(fresh);
            entry.deleted_at = None;
            entry.deleted_id = None;
        });
        Ok(created)
    }

    /// Delete a sandbox that can't be started (its create failed, or the
    /// provider lost its machine) and wait until it's gone.
    async fn replace(
        &self,
        slot: &Slot,
        failed: &SandboxView,
        edge: &dyn SandboxEdge,
        steps: &mut Vec<String>,
    ) -> Result<(), String> {
        let id = failed.id.clone();
        let lost = machine_gone(failed);
        let timing = &self.inner.timing;
        self.set_state(
            slot,
            SessionSandboxState::Creating,
            Some(if lost {
                "Replacing a sandbox whose machine is gone"
            } else {
                "Replacing a sandbox that failed to start"
            }),
        );
        when_not_busy(timing.poll, timing.ready_wait, || edge.delete(&id))
            .await
            .map_err(|e| edge_message(&e))?;
        let deadline = Instant::now() + timing.ready_wait;
        while edge.get(&id).await.map_err(|e| edge_message(&e))?.is_some() {
            if Instant::now() >= deadline {
                return Err(
                    "The sandbox that failed is still being deleted. Try again in a minute.".into(),
                );
            }
            tokio::time::sleep(timing.poll).await;
        }
        self.inner.link.forget(&id);
        self.update(slot, |entry| {
            entry.sandbox = None;
            entry.synced = None;
        });
        steps.push(if lost {
            "The sandbox’s machine was gone, so this is a new one: what earlier runs left in \
             ignored files (installed dependencies, build caches) is gone too, and the first \
             install or build is slow again"
                .into()
        } else {
            "Deleted a sandbox whose creation had failed".into()
        });
        Ok(())
    }

    async fn connect(
        &self,
        slot: &Slot,
        sandbox: &SandboxView,
        edge: &dyn SandboxEdge,
    ) -> Result<Arc<RpcClient>, String> {
        self.set_state(
            slot,
            SessionSandboxState::Syncing,
            Some("Connecting to the sandbox"),
        );
        self.inner.link.client(sandbox, edge).await
    }

    /// Send the session's files: a snapshot, and the git objects the sandbox
    /// lacks. The snapshot and its bundle are made under the session's
    /// folder lock; sending them isn't. `beat` (the edge, the sandbox, the
    /// title) hears that the host is still at work during a long send.
    async fn sync(
        &self,
        slot: &Slot,
        root: &Path,
        client: &RpcClient,
        head: Option<&str>,
        beat: (&dyn SandboxEdge, &str, Option<&str>),
        steps: &mut Vec<String>,
    ) -> Result<git::Snapshot, String> {
        self.set_state(
            slot,
            SessionSandboxState::Syncing,
            Some("Syncing the session’s files"),
        );
        let head = head.map(str::to_owned);
        let _ = std::fs::create_dir_all(&self.inner.dir);
        let scratch = tempfile::tempdir_in(&self.inner.dir)
            .or_else(|_| tempfile::tempdir())
            .map_err(|e| format!("a temporary folder: {e}"))?;
        let file = scratch.path().join("sync.bundle");
        let (snapshot, sent) = {
            let folder = self.folder_lock(&slot.chat);
            let _folder = folder.lock().await;
            let snapshot = git::snapshot(root, &slot.key()).await?;
            if head.as_deref() == Some(snapshot.commit.as_str()) {
                (snapshot, None)
            } else {
                let sent = git::bundle(root, &slot.key(), head.as_deref(), &file).await?;
                (snapshot, Some(sent))
            }
        };
        let Some(sent) = sent else {
            steps.push("The sandbox already had these files".into());
            self.update(slot, |entry| entry.synced = Some(snapshot.commit.clone()));
            return Ok(snapshot);
        };
        let (edge, sandbox_id, title) = beat;
        let mut last_beat = Instant::now();
        let mut upload = None;
        let mut bytes_sent = 0u64;
        if sent {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let bytes = std::fs::read(&file).map_err(|e| format!("reading the bundle: {e}"))?;
            let mut offset = 0usize;
            for chunk in bytes.chunks(CHUNK) {
                client
                    .call(
                        methods::CLOUD_SANDBOX_ENGINE_PUT,
                        json!({
                            "session": slot.key(),
                            "upload": id,
                            "offset": offset,
                            "data": base64::engine::general_purpose::STANDARD.encode(chunk),
                        }),
                    )
                    .await
                    .map_err(|e| format!("Sending the files failed: {e}"))?;
                offset += chunk.len();
                if last_beat.elapsed() >= self.inner.timing.activity_every {
                    last_beat = Instant::now();
                    self.post_busy(edge, sandbox_id, true, title).await;
                }
            }
            bytes_sent = bytes.len() as u64;
            upload = Some(id);
        }
        // The host's own excludes go along (review finding 8): what only
        // this computer ignores is ignored there too, and never comes back.
        let exclude = git::host_excludes(root).await;
        client
            .call(
                methods::CLOUD_SANDBOX_ENGINE_CHECKOUT,
                json!({
                    "session": slot.key(),
                    "upload": upload,
                    "commit": snapshot.commit,
                    "exclude": exclude,
                }),
            )
            .await
            .map_err(|e| format!("The sandbox couldn’t check the files out: {e}"))?;
        steps.push(match (head.is_some(), bytes_sent) {
            (false, bytes) => format!(
                "Sent the session’s files and history ({})",
                human_bytes(bytes)
            ),
            (true, 0) => "Synced the session’s files (nothing new to send)".into(),
            (true, bytes) => format!("Synced the session’s files ({} sent)", human_bytes(bytes)),
        });
        self.update(slot, |entry| entry.synced = Some(snapshot.commit.clone()));
        Ok(snapshot)
    }

    /// Tell the edge about `run`, and whether the host is still at work on
    /// the sandbox (`busy`).
    async fn activity(
        &self,
        edge: &dyn SandboxEdge,
        sandbox_id: &str,
        run: &SandboxRun,
        title: Option<&str>,
        busy: bool,
    ) {
        let activity = Activity {
            run: Some(SandboxRunInfo {
                id: run.id.clone(),
                command: run.command.clone(),
                started_at: run.started_at,
                ended_at: run.ended_at,
                exit_code: run.exit_code,
            }),
            session_title: title.map(str::to_owned),
            busy: Some(busy),
            ..Default::default()
        };
        if let Err(error) = edge.activity(sandbox_id, &activity).await {
            tracing::debug!(%error, "cloud sandbox: activity post failed");
        }
    }

    /// Follow `run_id` to its end: mirror its output here, tell the edge
    /// it's busy, and once it ended record how (and, for a blocking run that
    /// synced, bring its changes back). The run as it ended; `None` when the
    /// sandbox couldn't be reached to the end.
    ///
    /// A dropped link is redialled with backoff for
    /// [`Timing::reconnect_for`]; a run given up on and found alive on the
    /// sandbox later is followed again (`reconcile`).
    async fn follow(
        &self,
        slot: &Slot,
        run_id: &str,
        back: Back,
        title: Option<&str>,
    ) -> Option<SandboxRun> {
        let log = self.log_path(slot, run_id);
        let mut kept = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
        // Where the sandbox's output is read from: the mirror's end, or past
        // it when the mirror hit its cap.
        let mut offset = if kept >= HOST_OUTPUT_CAP {
            self.entry(slot)
                .and_then(|e| e.runs.into_iter().find(|r| r.id == run_id))
                .map_or(kept, |r| r.output_bytes.max(kept))
        } else {
            kept
        };
        let mut failures = 0u32;
        let mut failing_since: Option<Instant> = None;
        let mut last_activity = Instant::now();
        let timing = self.inner.timing;
        let mut state_check = Instant::now() + timing.state_every;
        // Wait before the next dial; `false` once the link has been down
        // for longer than `reconnect_for`.
        let backoff = |failures: &mut u32, since: &mut Option<Instant>| {
            *failures += 1;
            let since = *since.get_or_insert_with(Instant::now);
            let wait = timing
                .poll
                .saturating_mul(1u32 << (*failures - 1).min(6))
                .min(MAX_BACKOFF.max(timing.poll));
            (since.elapsed() < timing.reconnect_for).then_some(wait)
        };
        let shutdown = self.inner.shutdown.clone();
        let exit: Option<Value> = 'follow: loop {
            // The engine is stopping: leave the run as it is; the next
            // engine follows it again (`recover`).
            if shutdown.is_cancelled() {
                return None;
            }
            let edge = match self.edge_source().edge() {
                Ok(edge) => edge,
                Err(_) => break 'follow None,
            };
            let sandbox = match self.entry(slot).and_then(|e| e.sandbox) {
                Some(sandbox) => sandbox,
                None => break 'follow None,
            };
            // Stopped here meanwhile (`sandbox_release`): nothing to follow.
            if self
                .entry(slot)
                .and_then(|e| e.runs.into_iter().find(|r| r.id == run_id))
                .is_some_and(|r| !r.is_live())
            {
                break 'follow None;
            }
            // Once the link is failing, ask before dialling: every dial to
            // a stopped machine waits at the provider's relay and fails when
            // the machine wakes.
            if failures > 0
                && let Some(why) = stopped_under(edge.as_ref(), &sandbox.id).await
            {
                break 'follow Some(json!({ "event": "exit", "cut": why }));
            }
            let client = match self.inner.link.client(&sandbox, edge.as_ref()).await {
                Ok(client) => client,
                Err(error) => {
                    if let Some(why) = stopped_under(edge.as_ref(), &sandbox.id).await {
                        break 'follow Some(json!({ "event": "exit", "cut": why }));
                    }
                    tracing::info!(run = %run_id, %error, "cloud sandbox: reconnecting to follow");
                    match backoff(&mut failures, &mut failing_since) {
                        Some(wait) => {
                            tokio::time::sleep(wait).await;
                            continue;
                        }
                        None => break 'follow None,
                    }
                }
            };
            let mut stream = match client
                .subscribe_scoped(
                    methods::CLOUD_SANDBOX_ENGINE_FOLLOW,
                    json!({ "session": slot.key(), "runId": run_id, "offset": offset }),
                )
                .await
            {
                Ok(stream) => stream,
                Err(_) => {
                    self.inner.link.forget_connection(&sandbox.id);
                    if let Some(why) = stopped_under(edge.as_ref(), &sandbox.id).await {
                        break 'follow Some(json!({ "event": "exit", "cut": why }));
                    }
                    match backoff(&mut failures, &mut failing_since) {
                        Some(wait) => {
                            tokio::time::sleep(wait).await;
                            continue;
                        }
                        None => break 'follow None,
                    }
                }
            };
            loop {
                let item = tokio::select! {
                    item = stream.recv() => item,
                    () = shutdown.cancelled() => return None,
                    () = tokio::time::sleep(state_check.saturating_duration_since(Instant::now())) => {
                        state_check = Instant::now() + timing.state_every;
                        if let Some(why) = stopped_under(edge.as_ref(), &sandbox.id).await {
                            break 'follow Some(json!({ "event": "exit", "cut": why }));
                        }
                        continue;
                    }
                    () = tokio::time::sleep(timing.activity_every) => {
                        if last_activity.elapsed() >= timing.activity_every
                            && let Some(run) = self.entry(slot).and_then(|e| e.runs.into_iter().find(|r| r.id == run_id))
                        {
                            last_activity = Instant::now();
                            self.activity(edge.as_ref(), &sandbox.id, &run, title, true).await;
                        }
                        continue;
                    }
                };
                let Some(item) = item else {
                    // The link dropped mid-run: follow again from here,
                    // unless the sandbox was stopped under it.
                    self.inner.link.forget_connection(&sandbox.id);
                    if let Some(why) = stopped_under(edge.as_ref(), &sandbox.id).await {
                        break 'follow Some(json!({ "event": "exit", "cut": why }));
                    }
                    match backoff(&mut failures, &mut failing_since) {
                        Some(wait) => {
                            tokio::time::sleep(wait).await;
                            continue 'follow;
                        }
                        None => break 'follow None,
                    }
                };
                if let Some(error) = item.get("error").filter(|_| item.get("event").is_none()) {
                    // The sandbox doesn't have the run (a new disk, its
                    // files gone): it ended there, how is unknown.
                    let text = error.to_string();
                    if text.contains("no run") {
                        break 'follow Some(json!({ "event": "exit", "lost": true }));
                    }
                    break 'follow None;
                }
                failures = 0;
                failing_since = None;
                match item["event"].as_str() {
                    Some("output") => {
                        let data = base64::engine::general_purpose::STANDARD
                            .decode(item["data"].as_str().unwrap_or_default())
                            .unwrap_or_default();
                        let at = item["offset"].as_u64().unwrap_or(offset);
                        if at == offset && !data.is_empty() {
                            // Mirrored up to the cap; past it, counted.
                            let room = HOST_OUTPUT_CAP.saturating_sub(kept) as usize;
                            if room > 0 {
                                use std::io::Write;
                                let take = data.len().min(room);
                                if let Ok(mut file) = std::fs::OpenOptions::new()
                                    .append(true)
                                    .create(true)
                                    .open(&log)
                                    && file.write_all(&data[..take]).is_ok()
                                {
                                    kept += take as u64;
                                }
                            }
                            offset += data.len() as u64;
                            if let Some(tx) = lock(&self.inner.output).get(run_id) {
                                tx.send_replace((kept, false));
                            }
                            let mut store = lock(&self.inner.store);
                            if let Some(run) = store
                                .sessions
                                .get_mut(&slot.key())
                                .and_then(|e| e.run_mut(run_id))
                            {
                                run.output_bytes = run.output_bytes.max(offset);
                            }
                        }
                        if last_activity.elapsed() >= timing.activity_every
                            && let Some(run) = self
                                .entry(slot)
                                .and_then(|e| e.runs.into_iter().find(|r| r.id == run_id))
                        {
                            last_activity = Instant::now();
                            self.activity(edge.as_ref(), &sandbox.id, &run, title, true)
                                .await;
                        }
                    }
                    Some("exit") => break 'follow Some(item),
                    _ => {}
                }
            }
        };

        // How it ended.
        let mut changed: Vec<ChangedFile> = Vec::new();
        let mut patch = None;
        let mut patch_note = None;
        let mut held: Option<(String, bool)> = None;
        let mut executables = Vec::new();
        let lost = exit
            .as_ref()
            .is_some_and(|e| e["lost"].as_bool().unwrap_or(false));
        // The sandbox stopped under it: the command was cut off, and with
        // the machine down nothing can come back.
        let cut = exit
            .as_ref()
            .and_then(|e| e["cut"].as_str().map(str::to_owned));
        match (&exit, &back) {
            _ if cut.is_some() => {}
            (Some(_), Back::Bring { .. }) if !lost => {
                match self.bring_back(slot, run_id, &back).await {
                    Ok(brought) => {
                        changed = brought.files;
                        patch = Some(brought.outcome);
                        held = brought.held;
                        executables = brought.executables;
                    }
                    Err(error) => patch_note = Some(error),
                }
            }
            (Some(_), Back::Skip(why)) => {
                patch = Some(PatchOutcome::Skipped);
                held = why.clone().map(|why| (why, false));
            }
            _ => {}
        }
        let ended = now_ms();
        let finished = self.update(slot, |entry| {
            entry.back.remove(run_id);
            let live_left = entry
                .runs
                .iter()
                .filter(|r| r.is_live() && r.id != run_id)
                .count();
            let run = entry.run_mut(run_id)?;
            // Already ended here (the sandbox was stopped under it).
            if run.ended_at.is_some() {
                return Some(run.clone());
            }
            run.ended_at = Some(ended);
            run.duration_ms = Some((ended - run.started_at).max(0) as u64);
            match &exit {
                Some(exit) => {
                    run.exit_code = exit["exitCode"].as_i64().map(|c| c as i32);
                    run.timed_out = exit["timedOut"].as_bool().unwrap_or(false);
                    run.stopped = exit["killed"].as_bool().unwrap_or(false)
                        || exit["lost"].as_bool().unwrap_or(false)
                        || cut.is_some();
                    run.sandbox_stopped = cut.clone();
                    run.stopped_leftovers = exit["leftovers"].as_bool().unwrap_or(false);
                    if let Some(bytes) = exit["bytes"].as_u64() {
                        run.output_bytes = bytes.max(offset);
                    }
                    if let Some(ms) = exit["durationMs"].as_u64() {
                        run.duration_ms = Some(ms);
                    }
                }
                None => run.stopped = true,
            }
            run.changed_files = changed.clone();
            run.patch = patch;
            run.held_reason = held.as_ref().map(|(why, _)| why.clone());
            run.held_for_safety = held.as_ref().is_some_and(|(_, safety)| *safety);
            run.executables = executables.clone();
            let run = run.clone();
            if entry.state == SessionSandboxState::Running && live_left == 0 {
                entry.state = SessionSandboxState::Idle;
            }
            entry.message = match (&exit, &patch_note) {
                _ if cut.is_some() => Some(cut_note(cut.as_deref().unwrap_or_default(), false)),
                (None, _) => Some(
                    "Lost touch with the sandbox during a run; if it’s still going there, the \
                     next run picks it up again"
                        .into(),
                ),
                (_, Some(note)) => Some(note.clone()),
                _ => None,
            };
            Some(run)
        });
        if let Some(tx) = lock(&self.inner.output).remove(run_id) {
            tx.send_replace((kept, true));
        }
        if let Some(why) = &cut {
            // The record says stopped now, not when the idle refresh gets
            // to it (which would also take the note above with it).
            tracing::info!(chat = %slot.chat, run = %run_id, %why, "cloud sandbox: the sandbox stopped under a run");
            self.inner.link.forget_connection(
                &self
                    .entry(slot)
                    .and_then(|e| e.sandbox)
                    .map(|s| s.id)
                    .unwrap_or_default(),
            );
            self.refresh(slot).await;
            // A deleted sandbox's record says so itself.
            if why != "deleted" {
                let note = cut_note(why, false);
                self.update(slot, |entry| entry.message = Some(note));
            }
        }
        if let (Some(run), Ok(edge), Some(sandbox)) = (
            &finished,
            self.edge_source().edge(),
            self.entry(slot).and_then(|e| e.sandbox),
        ) {
            // The last live run on it ended: the host is done with it, and
            // the edge may stop it to make room for another.
            let busy = self.is_busy(slot);
            self.activity(edge.as_ref(), &sandbox.id, run, title, busy)
                .await;
        }
        tracing::info!(chat = %slot.chat, run = %run_id, "cloud sandbox: run ended");
        finished
    }

    /// The patch of a run's changes, from the sandbox in chunks (review
    /// finding 5: one reply can't carry more than Direct Link's 16 MiB),
    /// with the sandbox's own list of files. `Ok(None)`: too big to bring
    /// back ([`side::MAX_PATCH`]), with the size.
    async fn fetch_patch(
        &self,
        client: &RpcClient,
        slot: &Slot,
        base: &str,
    ) -> Result<(Vec<ChangedFile>, Option<Vec<u8>>, u64), String> {
        let mut patch = Vec::new();
        let mut files = Vec::new();
        let mut total = 0u64;
        let mut digest = None;
        loop {
            let reply = client
                .call(
                    methods::CLOUD_SANDBOX_ENGINE_CHANGES,
                    json!({
                        "session": slot.key(),
                        "base": base,
                        "offset": patch.len(),
                        "limit": side::PATCH_CHUNK,
                    }),
                )
                .await
                .map_err(|e| format!("Couldn’t read the run’s changes: {e}"))?;
            if patch.is_empty() {
                files = serde_json::from_value(reply["files"].clone()).unwrap_or_default();
                total = reply["bytes"].as_u64().unwrap_or_default();
                digest = reply["sha256"].as_str().map(str::to_owned);
            }
            let Some(chunk) = reply["patch"].as_str() else {
                return Ok((files, None, total));
            };
            let chunk = base64::engine::general_purpose::STANDARD
                .decode(chunk)
                .map_err(|e| format!("The run’s changes came back garbled: {e}"))?;
            if chunk.is_empty() && (patch.len() as u64) < total {
                return Err("The run’s changes came back short.".into());
            }
            patch.extend_from_slice(&chunk);
            if patch.len() as u64 > total || patch.len() > side::MAX_PATCH {
                return Err("The run’s changes came back longer than the sandbox said.".into());
            }
            // An engine before chunks sends the whole patch at once.
            if patch.len() as u64 >= total || digest.is_none() {
                break;
            }
        }
        if let Some(digest) = digest {
            use sha2::Digest as _;
            let got: String = sha2::Sha256::digest(&patch)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if got != digest {
                return Err("The run’s changes came back damaged; run it again.".into());
            }
        }
        Ok((files, Some(patch), total))
    }

    /// A blocking run's changes, read by this host
    /// ([`git::review_patch`]): held for safety when the review refuses
    /// them, held when the folder changed (or `hold` says so), else applied.
    async fn bring_back(&self, slot: &Slot, run_id: &str, back: &Back) -> Result<Brought, String> {
        let Back::Bring {
            root,
            snapshot,
            confine,
            hold,
        } = back
        else {
            return Err("nothing to bring back".into());
        };
        let edge = self.edge_source().edge()?;
        let sandbox = self
            .entry(slot)
            .and_then(|e| e.sandbox)
            .ok_or("the sandbox is gone")?;
        let client = self.inner.link.client(&sandbox, edge.as_ref()).await?;
        let (claimed, patch, bytes) = self.fetch_patch(&client, slot, &snapshot.commit).await?;
        let Some(patch) = patch else {
            return Err(format!(
                "The run changed {} files, too much to bring back ({}).",
                claimed.len(),
                human_bytes(bytes)
            ));
        };
        if patch.is_empty() && claimed.is_empty() {
            return Ok(Brought::default());
        }
        // The session's folder lock from the review to the apply: the review
        // reads this computer's ignore rules as they are, so another
        // sandbox's patch (one that changes a `.gitignore`, say) must not
        // land between the two.
        let folder = self.folder_lock(&slot.chat);
        let _folder = folder.lock().await;
        let (files, executables, refusals) =
            match git::review_patch(root, &snapshot.tree, &patch, &claimed).await {
                Ok(review) => (review.files, review.executables, review.refusals),
                Err(why) => (claimed.clone(), Vec::new(), vec![why]),
            };
        if files.is_empty() && refusals.is_empty() {
            return Ok(Brought::default());
        }
        let outside: Vec<String> = match confine {
            Some(folder) if !folder.is_empty() => files
                .iter()
                .filter(|f| !f.path.starts_with(&format!("{folder}/")))
                .map(|f| f.path.clone())
                .collect(),
            _ => Vec::new(),
        };
        let reason = if !refusals.is_empty() {
            Some((
                format!(
                    "Held for safety: {}. Nothing was applied.",
                    refusals.join("; ")
                ),
                true,
            ))
        } else if !outside.is_empty() {
            Some((
                format!(
                    "This session can only change files in its own folder, and the run changed \
                     others ({}).",
                    outside
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                false,
            ))
        } else {
            hold.clone().map(|why| (why, false))
        };
        if reason.is_none() {
            // Applied when every file it touches is, in the folder, still
            // what the snapshot had (the same bytes and mode, or absent in
            // both): another sandbox's changes to other files, or the
            // person's, don't hold it. Still under the session's folder
            // lock, so another sandbox's patch can't land between the check
            // and the apply. All or nothing (`git apply` checks every hunk
            // first).
            let untouched = match git::worktree_tree(root).await {
                Ok(now) => git::changed_between(root, &snapshot.tree, &now)
                    .await
                    .is_ok_and(|changed| files.iter().all(|f| !changed.contains(&f.path))),
                Err(_) => false,
            };
            if untouched && git::apply_patch(root, &patch).await.is_ok() {
                return Ok(Brought {
                    files,
                    outcome: PatchOutcome::Applied,
                    held: None,
                    executables,
                });
            }
        }
        let (why, safety) = reason.unwrap_or_else(|| (FOLDER_CHANGED_NOTE.to_string(), false));
        let path = self.held_path(slot);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        halterio_rpc::private_fs::write_private_atomic(&path, &patch)
            .map_err(|e| format!("keeping the run’s changes: {e}"))?;
        let held = HeldPatch {
            run_id: run_id.to_string(),
            files: files.clone(),
            at: now_ms(),
            ..Default::default()
        };
        let base = snapshot.tree.clone();
        let safety_note = safety.then(|| why.clone());
        self.update(slot, |entry| {
            entry.held = Some(held);
            entry.held_base = Some(base);
            entry.held_safety = safety_note;
        });
        Ok(Brought {
            files,
            outcome: PatchOutcome::Held,
            held: Some((why, safety)),
            executables,
        })
    }

    // ── Runs, output, patches ───────────────────────────────────────────────

    /// One sandbox's runs, newest first.
    fn slot_runs(&self, slot: &Slot) -> Vec<SandboxRun> {
        let runs = self.entry(slot).map(|e| e.runs).unwrap_or_default();
        runs.into_iter()
            .map(|mut run| {
                run.tail = self.tail(slot, &run);
                run
            })
            .collect()
    }

    /// The runs of `chat_id`'s sandbox `name` (none: its first), newest
    /// first.
    pub fn runs(&self, chat_id: &str, name: Option<&str>) -> Vec<SandboxRun> {
        self.slot_runs(&Slot::new(chat_id, name.map(str::to_owned)))
    }

    /// The end of a run's output as this host mirrored it: at most
    /// [`TAIL_BYTES`], from a line start when one is near.
    fn tail(&self, slot: &Slot, run: &SandboxRun) -> String {
        use std::io::{Read, Seek};
        let path = self.log_path(slot, &run.id);
        let Ok(mut file) = std::fs::File::open(&path) else {
            return String::new();
        };
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        // One byte more than fits, so a cut tail is seen as cut.
        let start = size.saturating_sub(TAIL_BYTES as u64 + 1);
        let mut bytes = Vec::new();
        if file.seek(std::io::SeekFrom::Start(start)).is_ok() {
            let _ = file.read_to_end(&mut bytes);
        }
        tail_text(&bytes, TAIL_BYTES)
    }

    /// Which of `chat_id`'s sandboxes has run `run_id`: a run id names its
    /// sandbox, so the tools that take one need no `sandbox`.
    fn slot_of_run(&self, chat_id: &str, run_id: &str) -> Result<Slot, String> {
        lock(&self.inner.store)
            .of_chat(chat_id)
            .find(|(_, entry)| entry.runs.iter().any(|r| r.id == run_id))
            .map(|(slot, _)| slot)
            .ok_or_else(|| format!("This session has no sandbox run {run_id}."))
    }

    fn known_run(&self, slot: &Slot, run_id: &str) -> Result<SandboxRun, String> {
        self.entry(slot)
            .and_then(|e| e.runs.into_iter().find(|r| r.id == run_id))
            .ok_or_else(|| format!("This session has no sandbox run {run_id}."))
    }

    /// A run as §10.4 answers it: with the end of its output.
    fn answered_run(&self, slot: &Slot, run_id: &str) -> Result<SandboxRun, String> {
        let mut run = self.known_run(slot, run_id)?;
        run.tail = self.tail(slot, &run);
        Ok(run)
    }

    /// `CloudSandboxOutput`: a run's output from `offset` (or its last
    /// `limit` bytes, `from_end`), as this host mirrored it, in whichever of
    /// the session's sandboxes ran it. A UTF-8 character is never cut at
    /// either end, so `nextOffset` resumes exactly (review findings 15, 16).
    pub async fn output(
        &self,
        chat_id: &str,
        run_id: &str,
        offset: u64,
        limit: Option<usize>,
        from_end: bool,
    ) -> Result<Value, String> {
        let slot = self.slot_of_run(chat_id, run_id)?;
        let run = self.known_run(&slot, run_id)?;
        let limit = limit.unwrap_or(64 * 1024).clamp(1, 1024 * 1024);
        let path = self.log_path(&slot, run_id);
        let total = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut offset = if from_end {
            total.saturating_sub(limit as u64)
        } else {
            offset
        };
        let mut data = exec::read_at(&path, offset, limit)
            .await
            .map_err(|e| e.to_string())?;
        if from_end && offset > 0 {
            let skip = exec::utf8_lead(&data);
            data.drain(..skip);
            offset += skip as u64;
        }
        let at_end = offset + data.len() as u64 >= total;
        if !(at_end && !run.is_live()) {
            let keep = exec::utf8_complete(&data);
            if keep > 0 {
                data.truncate(keep);
            }
        }
        let next = offset + data.len() as u64;
        Ok(json!({
            "runId": run_id,
            "data": String::from_utf8_lossy(&data),
            "offset": offset,
            "nextOffset": next,
            "total": total,
            "outputBytes": run.output_bytes.max(total),
            "done": !run.is_live() && next >= total,
            "exitCode": run.exit_code,
            "live": run.is_live(),
        }))
    }

    /// `WatchCloudSandboxRun`: the output from `offset` as it comes, then
    /// the run as it ended. Each item says where the next starts
    /// (`nextOffset`), and never ends inside a UTF-8 character.
    pub fn watch_run(
        &self,
        chat_id: &str,
        run_id: &str,
        offset: u64,
    ) -> Result<futures::stream::BoxStream<'static, Value>, String> {
        use futures::StreamExt;
        let slot = self.slot_of_run(chat_id, run_id)?;
        let this = self.clone();
        let run = run_id.to_string();
        let changes = lock(&self.inner.output)
            .get(run_id)
            .map(watch::Sender::subscribe);
        Ok(futures::stream::unfold(
            (this, slot, run, offset, changes, false),
            |(this, slot, run, mut offset, mut changes, done)| async move {
                if done {
                    return None;
                }
                loop {
                    let ended = match &changes {
                        Some(rx) => rx.borrow().1,
                        None => true,
                    };
                    let path = this.log_path(&slot, &run);
                    let mut data = exec::read_at(&path, offset, 64 * 1024)
                        .await
                        .unwrap_or_default();
                    // Hold back a character cut at the end until the rest
                    // of it comes (or the run ended without it).
                    let keep = exec::utf8_complete(&data);
                    if keep < data.len() && (keep > 0 || !ended) {
                        data.truncate(keep);
                    }
                    if !data.is_empty() {
                        let at = offset;
                        offset += data.len() as u64;
                        let item = json!({
                            "event": "output",
                            "offset": at,
                            "nextOffset": offset,
                            "data": String::from_utf8_lossy(&data),
                        });
                        return Some((item, (this, slot, run, offset, changes, false)));
                    }
                    if ended {
                        let run_now = this.answered_run(&slot, &run).ok();
                        let item = json!({ "event": "end", "run": run_now });
                        return Some((item, (this, slot, run, offset, None, true)));
                    }
                    if let Some(rx) = changes.as_mut()
                        && rx.changed().await.is_err()
                    {
                        changes = None;
                    }
                }
            },
        )
        .boxed())
    }

    /// `CloudSandboxStopRun`, in whichever of the session's sandboxes runs
    /// it. The kill goes to the sandbox whatever this host's record says
    /// (review finding 10: a record can say a run ended that a long network
    /// drop only lost touch with).
    pub async fn stop_run(&self, chat_id: &str, run_id: &str) -> Result<SandboxRun, String> {
        let slot = self.slot_of_run(chat_id, run_id)?;
        let run = self.answered_run(&slot, run_id)?;
        let entry = self.entry(&slot).unwrap_or_default();
        let awake = !matches!(
            entry.state,
            SessionSandboxState::Stopped | SessionSandboxState::Deleted
        );
        let Some(sandbox) = entry.sandbox.filter(|_| awake) else {
            if run.is_live() {
                return Err("This session has no sandbox awake to stop it on.".into());
            }
            return Ok(run);
        };
        let edge = self.edge_source().edge()?;
        let killed = async {
            let client = self.inner.link.client(&sandbox, edge.as_ref()).await?;
            client
                .call(
                    methods::CLOUD_SANDBOX_ENGINE_KILL,
                    json!({ "session": slot.key(), "runId": run_id }),
                )
                .await
                .map_err(|e| format!("Couldn’t stop it: {e}"))
        };
        let reply = match tokio::time::timeout(Duration::from_secs(20), killed).await {
            Ok(reply) => reply,
            Err(_) => Err("The sandbox didn’t answer in time.".to_string()),
        };
        if !run.is_live() {
            return Ok(run);
        }
        reply?;
        // The follower records the end; wait for it briefly.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let run = self.answered_run(&slot, run_id)?;
            if !run.is_live() || Instant::now() >= deadline {
                return Ok(run);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// `CloudSandboxPatch`: apply or drop the changes held for `chat_id`'s
    /// sandbox `name` (none: its first). Apply reads the patch again with
    /// the same checks (`git::review_patch`) and refuses one they refuse: a
    /// symbolic link, an ignored file, … is never put in the folder, not
    /// even by the person (they can drop it, or run the command again
    /// without what made it).
    pub async fn patch(
        &self,
        chat_id: &str,
        name: Option<&str>,
        apply: bool,
    ) -> Result<Value, String> {
        let slot = Slot::new(chat_id, name.map(str::to_owned));
        let entry = self.entry(&slot).unwrap_or_default();
        let held = entry.held.ok_or(match &slot.name {
            None => "No changes are held for this session.".to_string(),
            Some(name) => format!("No changes are held for sandbox “{name}”."),
        })?;
        let path = self.held_path(&slot);
        if apply {
            if let Some(why) = &entry.held_safety {
                return Err(format!("These changes can’t be applied. {why}"));
            }
            let patch =
                std::fs::read(&path).map_err(|e| format!("The held changes are gone: {e}"))?;
            let folder = self.inner.sessions.folder(chat_id)?;
            let root = git::toplevel(&folder.cwd).await?;
            if let Some(base) = &entry.held_base {
                let review = git::review_patch(&root, base, &patch, &held.files).await?;
                if !review.refusals.is_empty() {
                    return Err(format!(
                        "These changes can’t be applied: {}.",
                        review.refusals.join("; ")
                    ));
                }
            }
            let folder = self.folder_lock(chat_id);
            let _folder = folder.lock().await;
            git::apply_patch(&root, &patch).await?;
        }
        let _ = std::fs::remove_file(&path);
        self.update(&slot, |entry| {
            entry.held = None;
            entry.held_base = None;
            entry.held_safety = None;
        });
        Ok(json!({ "applied": apply, "files": held.files }))
    }

    /// Read `slot`'s sandbox again from the edge, and put what it says in
    /// the record (state, size, seconds, ports; a sandbox gone reads
    /// deleted).
    async fn refresh(&self, slot: &Slot) {
        self.refresh_all(std::slice::from_ref(slot)).await;
    }

    /// [`Self::refresh`] for several, in one read of the edge's list. How
    /// agents use Cloud comes with it.
    async fn refresh_all(&self, slots: &[Slot]) {
        let known: Vec<(&Slot, String)> = slots
            .iter()
            .filter_map(|slot| Some((slot, self.entry(slot)?.sandbox?.id)))
            .collect();
        if known.is_empty() {
            return;
        }
        let Ok(edge) = self.edge_source().edge() else {
            return;
        };
        let Ok(Ok(list)) = tokio::time::timeout(Duration::from_secs(8), edge.list()).await else {
            return;
        };
        self.remember_limits(&list);
        for (slot, id) in known {
            self.apply(slot, list.sandboxes.iter().find(|view| view.id == id))
                .await;
        }
    }

    /// Put what the edge says of `slot`'s sandbox in its record; `None`:
    /// the edge no longer has it.
    async fn apply(&self, slot: &Slot, view: Option<&SandboxView>) {
        let Some(view) = view else {
            self.tombstone(
                slot,
                "The sandbox was deleted (on another device, at your cloud provider, or \
                 after it had been stopped for long). The next run makes a new one.",
            )
            .await;
            return;
        };
        self.update(slot, |entry| {
            let busy = entry.runs.iter().any(SandboxRun::is_live);
            let state = SessionSandboxState::from_edge(&view.state);
            if !(busy && state == SessionSandboxState::Idle)
                && entry.state != SessionSandboxState::Syncing
            {
                entry.state = state;
            }
            entry.ports = if view.ports.is_empty() {
                std::mem::take(&mut entry.ports)
            } else {
                view.ports.clone()
            };
            // Review finding 18: asleep, nothing answers at its ports; the
            // edge drops them from its list on a stop too, and a
            // sandbox_expose after the next run brings the same URL back.
            if !view.is_ready() && view.state != "starting" {
                entry.ports.clear();
            }
            entry.sandbox = Some(view.clone());
        });
    }

    /// `sandbox_status` and `CloudSandboxRuns`: the record, refreshed from
    /// the edge when there is a sandbox, and the runs with their tails.
    ///
    /// `name` none: the session's first sandbox (`sandbox`, `runs`, as
    /// before several), and beside it its other sandboxes (`others`, each
    /// with its name, state, size, live runs and last run) and how many
    /// machines run in the account (`running`), the most the person lets
    /// agents run (`maximum`, null for no maximum) and the warning when many
    /// do; from an older edge how many one session may have (`sessionLimit`).
    /// `name` given: that sandbox alone.
    pub async fn status(&self, chat_id: &str, name: Option<&str>) -> Value {
        let slot = Slot::new(chat_id, name.map(str::to_owned));
        let slots = match &slot.name {
            Some(_) => vec![slot.clone()],
            None => self.slots_of(chat_id),
        };
        self.refresh_all(&slots).await;
        let record = self.slot_record(&slot);
        let runs = self.slot_runs(&slot);
        let mut status = json!({
            "sandbox": record,
            "hoursUsed": record.as_ref().map(SessionSandbox::hours_used),
            "runs": runs,
        });
        if slot.name.is_none() {
            let mut others: Vec<SessionSandbox> = self
                .record(chat_id)
                .map(|r| r.all().cloned().collect())
                .unwrap_or_default();
            others.retain(|o| o.name.is_some());
            for other in &mut others {
                other.others.clear();
                other.runs.clear();
            }
            status["others"] = json!(others);
            let limits = lock(&self.inner.limits)
                .as_ref()
                .map(|(_, limits)| limits.clone())
                .unwrap_or_default();
            match limits.r#use {
                Some(set) => {
                    status["maximum"] = json!(set.max_running);
                    status["running"] = json!(set.running);
                    if let Some(warning) = set.warning() {
                        status["warning"] = json!(warning);
                    }
                }
                None => {
                    status["sessionLimit"] =
                        json!((limits.per_session > 0).then_some(limits.per_session));
                }
            }
        }
        status
    }

    /// `sandbox_expose`: a public URL for `port` on `chat_id`'s sandbox
    /// `name` (none: its first).
    pub async fn expose(
        &self,
        chat_id: &str,
        name: Option<&str>,
        port: u16,
    ) -> Result<SandboxPort, String> {
        if port == 0 {
            return Err("`port` is a TCP port number".into());
        }
        let slot = Slot::new(chat_id, name.map(str::to_owned));
        let sandbox = self.entry(&slot).and_then(|e| e.sandbox).ok_or_else(|| {
            format!(
                "{} doesn’t exist yet: start the server with sandbox_run first.",
                capitalized(&slot.label())
            )
        })?;
        let edge = self.edge_source().edge()?;
        let exposed = edge
            .port(&sandbox.id, port)
            .await
            .map_err(|e| edge_message(&e))?;
        let ports = self.update(&slot, |entry| {
            entry.ports.retain(|p| p.port != exposed.port);
            entry.ports.push(exposed.clone());
            entry.ports.sort_by_key(|p| p.port);
            entry.ports.clone()
        });
        let _ = edge
            .activity(
                &sandbox.id,
                &Activity {
                    ports: Some(ports),
                    ..Default::default()
                },
            )
            .await;
        Ok(exposed)
    }

    /// `sandbox_release` and `CloudSandboxRelease`: stop `chat_id`'s
    /// sandbox `name` (none: its first) now (it wakes on the next run), or
    /// delete it. The session's record as it stands after (none when its
    /// last sandbox was deleted).
    pub async fn release(
        &self,
        chat_id: &str,
        name: Option<&str>,
        delete: bool,
    ) -> Result<Option<SessionSandbox>, String> {
        let slot = Slot::new(chat_id, name.map(str::to_owned));
        self.release_slot(&slot, delete).await?;
        Ok(self.after_release(chat_id, delete))
    }

    /// Release every sandbox of `chat_id`. Every one is tried; the first
    /// failure is the answer.
    pub async fn release_all(
        &self,
        chat_id: &str,
        delete: bool,
    ) -> Result<Option<SessionSandbox>, String> {
        let mut failed = None;
        for slot in self.slots_of(chat_id) {
            if let Err(error) = self.release_slot(&slot, delete).await {
                failed.get_or_insert(match &slot.name {
                    None => error,
                    Some(name) => format!("Sandbox “{name}”: {error}"),
                });
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(self.after_release(chat_id, delete)),
        }
    }

    fn after_release(&self, chat_id: &str, delete: bool) -> Option<SessionSandbox> {
        let record = self.record(chat_id)?;
        // Deleted, and nothing else left: as before several, nothing.
        (!delete
            || record
                .all()
                .any(|s| s.state != SessionSandboxState::Deleted))
        .then_some(record)
    }

    async fn release_slot(&self, slot: &Slot, delete: bool) -> Result<(), String> {
        let Some(sandbox) = self.entry(slot).and_then(|e| e.sandbox) else {
            if delete {
                self.forget_now(slot).await;
            }
            return Ok(());
        };
        let edge = self.edge_source().edge()?;
        if delete {
            // A lifecycle in flight (an idle stop, a start) answers `409
            // busy`: delete when it's done.
            let timing = &self.inner.timing;
            when_not_busy(timing.poll, timing.ready_wait, || edge.delete(&sandbox.id))
                .await
                .map_err(|e| edge_message(&e))?;
            self.inner.link.forget(&sandbox.id);
            self.tombstone(
                slot,
                "The sandbox was deleted. The next run makes a new one.",
            )
            .await;
            tracing::info!(chat = %slot.chat, name = ?slot.name, sandbox = %sandbox.id, "cloud sandbox: deleted");
            return Ok(());
        }
        let view = edge
            .action(&sandbox.id, Action::Stop)
            .await
            .map_err(|e| edge_message(&e))?;
        let ended = now_ms();
        self.update(slot, |entry| {
            entry.state = SessionSandboxState::from_edge(&view.state);
            entry.sandbox = Some(view);
            entry.ports.clear();
            for run in entry.runs.iter_mut().filter(|r| r.is_live()) {
                run.ended_at = Some(ended);
                run.stopped = true;
            }
        });
        self.inner.link.forget_connection(&sandbox.id);
        Ok(())
    }

    /// The sandbox is gone: drop its logs, held changes and snapshot ref,
    /// and leave a record that reads `deleted` with `message` for
    /// [`DELETED_KEPT`], so another device can tell it from "never had one"
    /// (review finding 17).
    async fn tombstone(&self, slot: &Slot, message: &str) {
        let root = self.entry(slot).and_then(|e| e.root);
        self.drop_files(slot, root.as_deref()).await;
        self.update(slot, |entry| {
            if let Some(sandbox) = entry.sandbox.take() {
                entry.deleted_id = Some(sandbox.id);
            }
            entry.deleted_at = Some(now_ms());
            entry.state = SessionSandboxState::Deleted;
            entry.message = Some(message.to_string());
            entry.synced = None;
            entry.ports.clear();
            entry.held = None;
            entry.held_base = None;
            entry.held_safety = None;
            entry.clamped_for = None;
            entry.back.clear();
            let ended = now_ms();
            for run in entry.runs.iter_mut().filter(|r| r.is_live()) {
                run.ended_at = Some(ended);
                run.stopped = true;
            }
        });
    }

    /// Drop everything this host keeps for `slot`; the session's row goes
    /// with its last sandbox.
    async fn forget_now(&self, slot: &Slot) {
        let (root, record) = {
            let mut store = lock(&self.inner.store);
            let root = store.sessions.remove(&slot.key()).and_then(|e| e.root);
            self.save(&store);
            (root, self.record_in(&store, &slot.chat))
        };
        self.drop_files(slot, root.as_deref()).await;
        match record {
            Some(record) => self.inner.sessions.write(&record),
            None => self.inner.sessions.clear(&slot.chat),
        }
    }

    /// A sandbox's run logs, held patch and snapshot ref (review findings
    /// 6, 7).
    async fn drop_files(&self, slot: &Slot, root: Option<&Path>) {
        let _ = std::fs::remove_dir_all(self.run_dir(slot));
        let _ = std::fs::remove_file(self.held_path(slot));
        if let Some(root) = root {
            git::delete_snapshot_ref(root, &slot.key()).await;
        }
    }

    /// The sandboxes kept here, by [`Slot::key`].
    pub fn sessions(&self) -> Vec<String> {
        lock(&self.inner.store).sessions.keys().cloned().collect()
    }

    /// Delete the sandboxes of sessions that are archived or gone (all of a
    /// session's), and the records of deleted sandboxes older than
    /// [`DELETED_KEPT`]. `live` says whether a session is still open here.
    pub async fn sweep(&self, live: impl Fn(&str) -> bool) {
        let kept_since = now_ms() - DELETED_KEPT.as_millis() as i64;
        for key in self.sessions() {
            let slot = Slot::parse(&key);
            let entry = self.entry(&slot).unwrap_or_default();
            if entry.is_deleted() {
                if !live(&slot.chat) || entry.deleted_at.is_some_and(|at| at < kept_since) {
                    self.forget_now(&slot).await;
                }
                continue;
            }
            if live(&slot.chat) {
                continue;
            }
            match self.release_slot(&slot, true).await {
                Ok(()) => {
                    // The session is gone too: no record to keep.
                    self.forget_now(&slot).await;
                    tracing::info!(chat = %slot.chat, name = ?slot.name, "cloud sandbox: deleted with its session")
                }
                Err(error) => {
                    tracing::warn!(chat = %slot.chat, name = ?slot.name, %error, "cloud sandbox: deleting with the session failed")
                }
            }
        }
    }

    /// After an engine restart: follow the runs that were live. A blocking
    /// run's changes come back held, against the snapshot it ran on (review
    /// finding 11): nobody waits for them now, and the folder may have
    /// changed in between.
    pub fn recover(&self) {
        let live: Vec<(Slot, SandboxRun, Option<RunBack>, Option<PathBuf>)> =
            lock(&self.inner.store)
                .sessions
                .iter()
                .flat_map(|(key, entry)| {
                    entry
                        .runs
                        .iter()
                        .filter(|r| r.is_live())
                        .map(|r| {
                            (
                                Slot::parse(key),
                                r.clone(),
                                entry.back.get(&r.id).cloned(),
                                entry.root.clone(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
        for (slot, run, kept, root) in live {
            lock(&self.inner.output).insert(run.id.clone(), watch::channel((0, false)).0);
            let this = self.clone();
            tokio::spawn(async move {
                tracing::info!(chat = %slot.chat, name = ?slot.name, run = %run.id, "cloud sandbox: following a run again after a restart");
                let kept = kept.unwrap_or_default();
                let back = match (&kept.skip, run.background, &run.snapshot, &root) {
                    (Some(why), _, _, _) => Back::Skip(Some(why.clone())),
                    (None, false, Some(commit), Some(root)) => {
                        match git::tree_of(root, commit).await {
                            Ok(tree) => Back::Bring {
                                root: root.clone(),
                                snapshot: git::Snapshot {
                                    commit: commit.clone(),
                                    tree,
                                },
                                confine: kept.confine.clone(),
                                hold: Some(RESTARTED_NOTE.to_string()),
                            },
                            Err(_) => Back::Skip(None),
                        }
                    }
                    _ => Back::Skip(None),
                };
                this.follow(&slot, &run.id, back, None).await;
            });
        }
    }

    // ── The account's sandboxes ─────────────────────────────────────────────

    pub async fn list(&self) -> Result<halterio_proto::cloud_sandbox::CloudSandboxList, String> {
        let Ok(edge) = self.edge_source().edge() else {
            return Ok(Default::default());
        };
        match edge.list().await {
            Ok(list) => {
                self.remember_limits(&list);
                Ok(list)
            }
            // Any other 503 is the edge in trouble, not an account without.
            Err(error) if matches!(error.status, 404 | 501) || error.nothing_connected() => {
                Ok(Default::default())
            }
            Err(error) => Err(edge_message(&error)),
        }
    }

    /// Start or stop one of the account's sandboxes by its id.
    pub async fn account_action(&self, id: &str, start: bool) -> Result<SandboxView, String> {
        let edge = self.edge_source().edge()?;
        let action = if start { Action::Start } else { Action::Stop };
        let view = edge
            .action(id, action)
            .await
            .map_err(|e| maximum::person_message(&e))?;
        if let Some(slot) = self.slot_of(id) {
            let stored = SandboxView {
                warning: None,
                ..view.clone()
            };
            self.update(&slot, |entry| {
                entry.state = SessionSandboxState::from_edge(&stored.state);
                if !stored.is_ready() {
                    entry.ports.clear();
                }
                entry.sandbox = Some(stored);
            });
        }
        Ok(view)
    }

    pub async fn account_delete(&self, id: &str) -> Result<(), String> {
        if let Some(slot) = self.slot_of(id) {
            return self.release_slot(&slot, true).await;
        }
        let edge = self.edge_source().edge()?;
        edge.delete(id)
            .await
            .map_err(|e| maximum::person_message(&e))
    }

    pub async fn screen(&self, id: &str, view: &str, theme: Option<&str>) -> Result<Value, String> {
        let edge = self.edge_source().edge()?;
        edge.screen(id, view, theme)
            .await
            .map_err(|e| maximum::person_message(&e))
    }

    /// The sandbox of this host whose edge id is `sandbox_id`.
    fn slot_of(&self, sandbox_id: &str) -> Option<Slot> {
        lock(&self.inner.store)
            .sessions
            .iter()
            .find(|(_, e)| e.sandbox.as_ref().is_some_and(|s| s.id == sandbox_id))
            .map(|(key, _)| Slot::parse(key))
    }
}

/// "Sandbox “b”" for "sandbox “b”".
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Whether the engine's sandbox side is busy, for `halterio idle`.
pub fn busy_reason() -> Option<String> {
    exec::busy_reason()
}

/// Unix ms the last sandbox run here ended.
pub fn last_run_end_ms() -> i64 {
    exec::last_end_ms()
}
