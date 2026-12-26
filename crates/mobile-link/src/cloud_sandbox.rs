//! Cloud sandboxes on the phones (docs/design/cloud-sandboxes.md §10): a
//! short-lived Cloud machine a session's agent runs builds, tests and
//! servers on. Both apps read the same things here, in the web app's words
//! (`apps/web/src/lib/model/cloud-sandbox.ts`), so the three read as one
//! product:
//!
//! - the per-session record (§10.2), from the sidebar preferences
//!   ([`sandbox_records`], `cloudSandboxes` on `WatchSidebarPreferences`) or
//!   a host's answer ([`sandbox_runs_reply`]);
//! - the host's answers (§10.4): runs, an output page, a watch item, settings;
//! - the words: states (§10.3), the dock's line, sizes, time awake, durations,
//!   outcomes;
//! - the transcript (§10.6): which sandbox tool a call is, and which of the
//!   record's runs each `sandbox_run` call of a message is
//!   ([`match_sandbox_runs`]);
//! - ANSI escapes stripped from output ([`sandbox_strip_ansi`]).
//!
//! The account's list and the Computers tab's grouping are in
//! [`crate::cloud_sandbox_picture`].
//!
//! Every parser is lenient like the web's: a bad entry in a list costs the
//! entry, not the record, and a state this build doesn't know reads
//! neutrally.

use serde_json::Value;

// ── Types ───────────────────────────────────────────────────────────────────

/// §10.3. `Unknown` is a state a newer host wrote: it reads "Sandbox".
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxState {
    Creating,
    Starting,
    Syncing,
    Running,
    Idle,
    Stopping,
    Stopped,
    Error,
    Deleted,
    Unknown,
}

impl SandboxState {
    fn parse(raw: &str) -> Self {
        match raw {
            "creating" => Self::Creating,
            "starting" => Self::Starting,
            "syncing" => Self::Syncing,
            "running" => Self::Running,
            "idle" => Self::Idle,
            "stopping" => Self::Stopping,
            "stopped" => Self::Stopped,
            "error" => Self::Error,
            "deleted" => Self::Deleted,
            _ => Self::Unknown,
        }
    }
}

/// What became of a run's changes to the session's files (§10.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxPatch {
    /// It changed nothing.
    None,
    Applied,
    /// Kept: the folder changed while it ran.
    Held,
    /// Not brought back: a background run, one beside one, or any run of a
    /// Read only session.
    Skipped,
}

impl SandboxPatch {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::None),
            "applied" => Some(Self::Applied),
            "held" => Some(Self::Held),
            "skipped" => Some(Self::Skipped),
            _ => None,
        }
    }
}

/// A file a run changed. `change`: added, modified, deleted, or mode.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxFile {
    pub path: String,
    pub change: String,
    pub binary: bool,
}

/// A run: the record's summary (`full` false: `changed_files` is a count,
/// no files, tail or cwd) or the host's whole run (`CloudSandboxRuns`,
/// `CloudSandboxStopRun`, a watch's `end`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SandboxRunInfo {
    pub id: String,
    /// Cut at 500 characters in the record.
    pub command: String,
    pub background: bool,
    /// Unix ms.
    pub started_at: i64,
    /// Missing: still running.
    pub ended_at: Option<i64>,
    /// Missing when stopped, timed out or running.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stopped: bool,
    pub duration_ms: Option<u64>,
    /// A count (the length of `files` on a whole run).
    pub changed_files: u32,
    pub patch: Option<SandboxPatch>,
    /// Its size when it ran.
    pub cores: Option<u32>,
    /// The host's whole run: the fields below are filled.
    pub full: bool,
    /// Relative to the session's folder; empty for its root.
    pub cwd: String,
    pub output_bytes: u64,
    /// The last 16 KB of output.
    pub tail: String,
    pub files: Vec<SandboxFile>,
    /// Why its changes weren't put in the folder, in the host's words: held,
    /// or skipped for a Read only session. Absent on older hosts.
    pub held_reason: Option<String>,
    /// Apply refuses its held changes: only Drop works.
    pub held_for_safety: bool,
    /// Files its changes made executable (a whole run).
    pub executables: Vec<String>,
    /// A blocking run left processes running; they were stopped with it.
    pub stopped_leftovers: bool,
}

impl SandboxRunInfo {
    pub(crate) fn live(&self) -> bool {
        self.ended_at.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxPortInfo {
    pub port: u16,
    pub url: String,
}

/// Changes not applied because the session's folder changed while the run
/// ran: Apply or Drop (`CloudSandboxPatch`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxHeld {
    pub run_id: String,
    pub files: Vec<SandboxFile>,
    pub at: i64,
    /// Files beyond `files`: a long record doesn't list them all.
    #[uniffi(default = 0)]
    pub more_files: u32,
}

impl SandboxHeld {
    /// How many files it changes.
    pub(crate) fn count(&self) -> u32 {
        self.files.len() as u32 + self.more_files
    }
}

/// One session's sandbox (§10.2).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SandboxRecord {
    pub session_id: String,
    /// The edge's `sb-…`; missing while the first one is asked for.
    pub sandbox_id: Option<String>,
    /// The engine that owns it: the §10.4 calls go there.
    pub host_device_id: String,
    pub state: SandboxState,
    /// The row's own word, for a state this build doesn't know.
    pub raw_state: String,
    /// One line: progress, or what failed.
    pub message: Option<String>,
    pub machine: Option<String>,
    pub cores: Option<u32>,
    pub memory_gb: Option<f64>,
    /// The run going now (a blocking one first), else the last one.
    pub run: Option<SandboxRunInfo>,
    /// The last 10, newest first.
    pub runs: Vec<SandboxRunInfo>,
    /// Background runs still going.
    pub live_runs: u32,
    pub ports: Vec<SandboxPortInfo>,
    /// Seconds it has been awake, as the edge counted them.
    pub seconds: f64,
    pub held_patch: Option<SandboxHeld>,
    pub updated_at: i64,
    /// The name of a sandbox the session added beside its first; none for
    /// its first (§3, "Several sandboxes").
    #[uniffi(default)]
    pub name: Option<String>,
    /// The session's other sandboxes, oldest first, each with its `name`
    /// (the first one's has none) and no `others` of its own. Empty when the
    /// session has one. [`crate::sandbox_pick`] picks one.
    #[uniffi(default)]
    pub others: Vec<SandboxRecord>,
    /// Sandboxes beyond `others`, and how many of those are at work: a
    /// record lists what fits it. The host's answer has them all.
    #[uniffi(default = 0)]
    pub more_sandboxes: u32,
    #[uniffi(default = 0)]
    pub more_at_work: u32,
}

/// `CloudSandboxRuns`: the record fresh from the edge, and the host's runs.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SandboxRuns {
    pub sandbox: Option<SandboxRecord>,
    /// Hours awake, freshly read from the edge; none when the host couldn't ask.
    pub hours_used: Option<f64>,
    /// Newest first, up to 20.
    pub runs: Vec<SandboxRunInfo>,
}

/// `CloudSandboxOutput`: one page of a run's output. Offsets are bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxOutputPage {
    pub run_id: String,
    /// Lossy UTF-8.
    pub data: String,
    pub offset: u64,
    pub next_offset: u64,
    /// Bytes there are now.
    pub total: u64,
    pub done: bool,
    pub exit_code: Option<i32>,
    pub live: bool,
}

/// One item of `WatchCloudSandboxRun`.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum SandboxWatchItem {
    /// Output from byte `offset`; the next item starts at `next_offset`
    /// (the host's, or `offset` plus the bytes of `data` from an older host):
    /// a dropped watch resumes from it.
    Output {
        offset: u64,
        data: String,
        next_offset: u64,
    },
    /// The run ended (or had): the stream is over.
    End { run: Option<SandboxRunInfo> },
}

/// A computer's sandbox switches (`GetCloudSandboxSettings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SandboxSettings {
    /// Off: no session on that computer gets sandboxes.
    pub enabled: bool,
    /// Sessions on the person's own computer get them.
    pub local_sessions: bool,
}

// ── Parsing ─────────────────────────────────────────────────────────────────

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}

fn non_negative(value: &Value) -> Option<f64> {
    number(value).filter(|n| *n >= 0.0)
}

fn whole(value: &Value) -> Option<i64> {
    number(value).filter(|n| n.fract() == 0.0).map(|n| n as i64)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn file(value: &Value) -> Option<SandboxFile> {
    let path = text(&value["path"])?;
    Some(SandboxFile {
        path,
        change: text(&value["change"]).unwrap_or_else(|| "modified".into()),
        binary: value["binary"] == true,
    })
}

/// A run, the record's summary or the host's whole one; none without an
/// id, a command and a start.
fn run(value: &Value) -> Option<SandboxRunInfo> {
    let id = text(&value["id"])?;
    let command = value["command"].as_str()?.to_string();
    let started_at = whole(&value["startedAt"])?;
    let files: Vec<SandboxFile> = list(&value["changedFiles"])
        .iter()
        .filter_map(file)
        .collect();
    let full = value["changedFiles"].is_array()
        || value.get("tail").is_some()
        || value.get("outputBytes").is_some();
    let changed_files = if value["changedFiles"].is_array() {
        files.len() as u32
    } else {
        non_negative(&value["changedFiles"]).unwrap_or(0.0).floor() as u32
    };
    Some(SandboxRunInfo {
        id,
        command,
        background: value["background"] == true,
        started_at,
        ended_at: whole(&value["endedAt"]),
        exit_code: whole(&value["exitCode"]).and_then(|c| i32::try_from(c).ok()),
        timed_out: value["timedOut"] == true,
        stopped: value["stopped"] == true,
        duration_ms: non_negative(&value["durationMs"]).map(|ms| ms as u64),
        changed_files,
        patch: value["patch"].as_str().and_then(SandboxPatch::parse),
        cores: non_negative(&value["cores"])
            .filter(|c| *c > 0.0)
            .map(|c| c as u32),
        full,
        cwd: value["cwd"].as_str().unwrap_or_default().to_string(),
        output_bytes: non_negative(&value["outputBytes"]).unwrap_or(0.0) as u64,
        tail: value["tail"].as_str().unwrap_or_default().to_string(),
        files,
        held_reason: text(&value["heldReason"])
            .map(|m| m.split_whitespace().collect::<Vec<_>>().join(" ")),
        held_for_safety: value["heldForSafety"] == true,
        executables: list(&value["executables"])
            .iter()
            .filter_map(text)
            .collect(),
        stopped_leftovers: value["stoppedLeftovers"] == true,
    })
}

fn port(value: &Value) -> Option<SandboxPortInfo> {
    let port = whole(&value["port"]).filter(|p| (1..=65535).contains(p))?;
    let url = text(&value["url"])?;
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return None;
    }
    Some(SandboxPortInfo {
        port: port as u16,
        url,
    })
}

/// A record from its fields (the row's, or `sessionId` beside them), with
/// the session's other sandboxes (`others`). A row without a host or a state
/// is none; `null` fields are absent; a bad entry in `others` is dropped.
pub(crate) fn record(session_id: &str, value: &Value) -> Option<SandboxRecord> {
    let mut top = one_record(session_id, value)?;
    top.others = list(&value["others"])
        .iter()
        .filter_map(|other| one_record(session_id, other))
        .collect();
    let count = |key: &str| non_negative(&value[key]).unwrap_or(0.0) as u32;
    top.more_sandboxes = count("moreSandboxes");
    top.more_at_work = count("moreAtWork").min(top.more_sandboxes);
    Some(top)
}

/// One sandbox's record, without `others`.
fn one_record(session_id: &str, value: &Value) -> Option<SandboxRecord> {
    if session_id.is_empty() || !value.is_object() {
        return None;
    }
    let host_device_id = text(&value["hostDeviceId"])?;
    let raw_state = text(&value["state"])?;
    let state = SandboxState::parse(&raw_state);
    let held = &value["heldPatch"];
    Some(SandboxRecord {
        session_id: session_id.to_string(),
        sandbox_id: text(&value["sandboxId"]),
        host_device_id,
        state,
        raw_state,
        message: text(&value["message"]).map(|m| {
            crate::cloud_use::on_the_phone(&m.split_whitespace().collect::<Vec<_>>().join(" "))
        }),
        machine: text(&value["machine"]),
        cores: non_negative(&value["cores"])
            .filter(|c| *c > 0.0)
            .map(|c| c as u32),
        memory_gb: non_negative(&value["memoryGb"]).filter(|m| *m > 0.0),
        run: run(&value["run"]),
        runs: list(&value["runs"]).iter().filter_map(run).collect(),
        live_runs: non_negative(&value["liveRuns"]).unwrap_or(0.0).floor() as u32,
        // A sandbox on its way to sleep, asleep or deleted has no links, even
        // from a host that still lists the last ones.
        ports: if matches!(
            state,
            SandboxState::Stopping | SandboxState::Stopped | SandboxState::Deleted
        ) {
            Vec::new()
        } else {
            list(&value["ports"]).iter().filter_map(port).collect()
        },
        seconds: non_negative(&value["seconds"]).unwrap_or(0.0),
        held_patch: text(&held["runId"]).map(|run_id| SandboxHeld {
            run_id,
            files: list(&held["files"]).iter().filter_map(file).collect(),
            at: whole(&held["at"]).unwrap_or(0),
            more_files: non_negative(&held["moreFiles"]).unwrap_or(0.0) as u32,
        }),
        updated_at: whole(&value["updatedAt"]).unwrap_or(0),
        name: text(&value["name"]),
        others: Vec::new(),
        more_sandboxes: 0,
        more_at_work: 0,
    })
}

fn parse(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or(Value::Null)
}

/// The sessions' records in a `WatchSidebarPreferences` answer
/// (`cloudSandboxes`, each with its `sessionId`). An older host publishes
/// none.
#[uniffi::export]
pub fn sandbox_records(preferences_json: String) -> Vec<SandboxRecord> {
    let value = parse(&preferences_json);
    list(&value["cloudSandboxes"])
        .iter()
        .filter_map(|row| record(row["sessionId"].as_str().unwrap_or_default(), row))
        .collect()
}

/// A record as a host's answer carries it (`CloudSandboxRelease`'s
/// `sandbox`), for session `session_id`.
#[uniffi::export]
pub fn sandbox_record(session_id: String, json: String) -> Option<SandboxRecord> {
    record(&session_id, &parse(&json))
}

/// `CloudSandboxRuns {chatId, sandbox?}`'s answer. None when it isn't one.
/// Asked without `sandbox`, the host answers the session's first and lists
/// its named ones beside it (`others`, without runs): they come back in the
/// record's `others`. Asked for one by name, that one alone.
#[uniffi::export]
pub fn sandbox_runs_reply(chat_id: String, json: String) -> Option<SandboxRuns> {
    let value = parse(&json);
    if !value.is_object() {
        return None;
    }
    let mut sandbox = record(&chat_id, &value["sandbox"]);
    if let Some(sandbox) = sandbox.as_mut().filter(|s| s.others.is_empty()) {
        sandbox.others = list(&value["others"])
            .iter()
            .filter_map(|other| one_record(&chat_id, other))
            .collect();
    }
    // No first: its oldest named one stands at the top, as in the record.
    if sandbox.is_none() {
        let mut named = list(&value["others"])
            .iter()
            .filter_map(|other| one_record(&chat_id, other));
        sandbox = named.next().map(|mut top| {
            top.others = named.collect();
            top
        });
    }
    Some(SandboxRuns {
        sandbox,
        hours_used: non_negative(&value["hoursUsed"]),
        runs: list(&value["runs"]).iter().filter_map(run).collect(),
    })
}

/// A whole run (`CloudSandboxStopRun`'s answer).
#[uniffi::export]
pub fn sandbox_run_reply(json: String) -> Option<SandboxRunInfo> {
    run(&parse(&json))
}

/// `CloudSandboxOutput`'s answer, for `run_id` read from `offset`.
#[uniffi::export]
pub fn sandbox_output_page(json: String, run_id: String, offset: u64) -> Option<SandboxOutputPage> {
    let value = parse(&json);
    if !value.is_object() {
        return None;
    }
    let data = value["data"].as_str().unwrap_or_default().to_string();
    let at = non_negative(&value["offset"])
        .map(|n| n as u64)
        .unwrap_or(offset);
    let next = non_negative(&value["nextOffset"])
        .map(|n| n as u64)
        .unwrap_or(at + data.len() as u64);
    Some(SandboxOutputPage {
        run_id: text(&value["runId"]).unwrap_or(run_id),
        data,
        offset: at,
        next_offset: next,
        total: non_negative(&value["total"])
            .or_else(|| non_negative(&value["outputBytes"]))
            .map(|n| n as u64)
            .unwrap_or(next),
        done: value["done"] == true,
        exit_code: whole(&value["exitCode"]).and_then(|c| i32::try_from(c).ok()),
        live: value["live"] == true,
    })
}

/// Where to read again when a first page asked with `fromEnd` came from the
/// start: an older host ignores `fromEnd`, and its answer starts at 0 with
/// more after it. Then the last `limit` bytes start here; none when the page
/// already holds the end.
#[uniffi::export]
pub fn sandbox_output_end_offset(page: SandboxOutputPage, limit: u64) -> Option<u64> {
    (page.offset == 0 && page.total > page.next_offset).then(|| page.total.saturating_sub(limit))
}

/// One `WatchCloudSandboxRun` item; none for anything else.
#[uniffi::export]
pub fn sandbox_watch_item(json: String) -> Option<SandboxWatchItem> {
    let value = parse(&json);
    match value["event"].as_str()? {
        "output" => {
            let offset = non_negative(&value["offset"])? as u64;
            let data = value["data"].as_str().unwrap_or_default().to_string();
            let next_offset = non_negative(&value["nextOffset"])
                .map(|n| n as u64)
                .filter(|n| *n >= offset)
                .unwrap_or(offset + data.len() as u64);
            Some(SandboxWatchItem::Output {
                offset,
                data,
                next_offset,
            })
        }
        "end" => Some(SandboxWatchItem::End {
            run: run(&value["run"]),
        }),
        _ => None,
    }
}

/// `Get/SetCloudSandboxSettings`' answer; the defaults where a field is
/// missing.
#[uniffi::export]
pub fn sandbox_settings(json: String) -> Option<SandboxSettings> {
    let value = parse(&json);
    if !value.is_object() {
        return None;
    }
    Some(SandboxSettings {
        enabled: value["enabled"].as_bool().unwrap_or(true),
        local_sessions: value["localSessions"].as_bool().unwrap_or(false),
    })
}

// ── Words ───────────────────────────────────────────────────────────────────

/// The state in words (§10.3).
#[uniffi::export]
pub fn sandbox_state_label(state: SandboxState) -> String {
    match state {
        SandboxState::Creating => "Creating sandbox…",
        SandboxState::Starting => "Starting sandbox…",
        SandboxState::Syncing => "Syncing files…",
        SandboxState::Running => "Running",
        SandboxState::Idle => "Ready",
        SandboxState::Stopping => "Stopping sandbox…",
        SandboxState::Stopped => "Stopped",
        SandboxState::Error => "Couldn’t run",
        SandboxState::Deleted => "Deleted",
        SandboxState::Unknown => "Sandbox",
    }
    .into()
}

/// Something is happening: a spinner, and the busy poll.
#[uniffi::export]
pub fn sandbox_busy(state: SandboxState) -> bool {
    matches!(
        state,
        SandboxState::Creating
            | SandboxState::Starting
            | SandboxState::Syncing
            | SandboxState::Running
            | SandboxState::Stopping
    )
}

/// Awake: its provider bills for it.
#[uniffi::export]
pub fn sandbox_awake(state: SandboxState) -> bool {
    !matches!(
        state,
        SandboxState::Stopped | SandboxState::Deleted | SandboxState::Error | SandboxState::Unknown
    )
}

/// `n` with at most `digits` decimals, trailing zeros dropped.
fn trim_number(n: f64, digits: usize) -> String {
    let fixed = format!("{n:.digits$}");
    if fixed.contains('.') {
        fixed
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        fixed
    }
}

/// "8 cores, 16 GB"; "8 cores" without memory; none without cores.
#[uniffi::export]
pub fn sandbox_size_text(cores: Option<u32>, memory_gb: Option<f64>) -> Option<String> {
    let cores = sandbox_cores_text(cores)?;
    Some(match memory_gb {
        Some(memory) => format!("{cores}, {} GB", trim_number(memory, 1)),
        None => cores,
    })
}

/// "8 cores", "1 core".
#[uniffi::export]
pub fn sandbox_cores_text(cores: Option<u32>) -> Option<String> {
    cores.map(|c| format!("{c} {}", if c == 1 { "core" } else { "cores" }))
}

/// "Awake 1 h 30 min in total"; none when it hasn't been.
#[uniffi::export]
pub fn sandbox_awake_text(seconds: f64) -> Option<String> {
    (seconds >= 1.0).then(|| {
        format!(
            "Awake {} in total",
            sandbox_duration_text((seconds * 1000.0) as i64)
        )
    })
}

/// "12 s", "4 min", "1 h 5 min", "2 h".
#[uniffi::export]
pub fn sandbox_duration_text(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    if secs < 60 {
        return format!("{secs} s");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins} min");
    }
    let (h, m) = (mins / 60, mins % 60);
    if m == 0 {
        format!("{h} h")
    } else {
        format!("{h} h {m} min")
    }
}

/// A command on one line, cut in the middle to `max` characters so its
/// start and end both show.
#[uniffi::export]
pub fn sandbox_middle_truncate(value: String, max: u32) -> String {
    let one = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = one.chars().collect();
    let max = max as usize;
    if chars.len() <= max || max < 5 {
        return one;
    }
    let keep = max - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// How a run ended, or that it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxOutcomeKind {
    Running,
    /// Exit code 0.
    Passed,
    /// Another exit code: the error colour.
    Failed,
    TimedOut,
    Stopped,
    /// Ended without a code the record kept.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxOutcome {
    pub kind: SandboxOutcomeKind,
    /// "Passed", "Exit 101", "Timed out", "Stopped", "Ended"; empty while
    /// it runs (a spinner).
    pub label: String,
    /// What a screen reader says: "Passed", "Exit code 101", "Running".
    pub spoken: String,
}

/// A run's outcome. The web's card shows the bare code; the phones say
/// "Passed" and "Exit 101", which read without a colour.
#[uniffi::export]
pub fn sandbox_run_outcome(run: SandboxRunInfo) -> SandboxOutcome {
    let (kind, label, spoken) = if run.ended_at.is_none() {
        (
            SandboxOutcomeKind::Running,
            String::new(),
            "Running".to_string(),
        )
    } else if run.timed_out {
        (
            SandboxOutcomeKind::TimedOut,
            "Timed out".into(),
            "Timed out".into(),
        )
    } else if run.stopped {
        (
            SandboxOutcomeKind::Stopped,
            "Stopped".into(),
            "Stopped".into(),
        )
    } else {
        match run.exit_code {
            Some(0) => (SandboxOutcomeKind::Passed, "Passed".into(), "Passed".into()),
            Some(code) => (
                SandboxOutcomeKind::Failed,
                format!("Exit {code}"),
                format!("Failed, exit code {code}"),
            ),
            None => (SandboxOutcomeKind::Ended, "Ended".into(), "Ended".into()),
        }
    };
    SandboxOutcome {
        kind,
        label,
        spoken,
    }
}

/// A run's length: its own `durationMs`, or the time since it started while
/// it runs.
#[uniffi::export]
pub fn sandbox_run_duration(run: SandboxRunInfo, now_ms: i64) -> i64 {
    if let Some(ms) = run.duration_ms {
        return ms as i64;
    }
    (run.ended_at.unwrap_or(now_ms) - run.started_at).max(0)
}

/// "2 files changed · applied", "1 file changed · held"; none when it
/// changed nothing.
#[uniffi::export]
pub fn sandbox_changes_text(changed_files: u32, patch: Option<SandboxPatch>) -> Option<String> {
    if changed_files == 0 {
        return None;
    }
    let files = format!(
        "{changed_files} {} changed",
        if changed_files == 1 { "file" } else { "files" }
    );
    Some(match patch {
        Some(SandboxPatch::Applied) => format!("{files} · applied"),
        Some(SandboxPatch::Held) => format!("{files} · held"),
        _ => files,
    })
}

/// A run row's facts after its status: "In the background", its duration,
/// its changes, and its size when it differs from now ("ran on 4 cores").
#[uniffi::export]
pub fn sandbox_run_facts(run: SandboxRunInfo, now_cores: Option<u32>, now_ms: i64) -> Vec<String> {
    let mut facts = Vec::new();
    if run.background {
        facts.push("In the background".to_string());
    }
    facts.push(sandbox_duration_text(sandbox_run_duration(
        run.clone(),
        now_ms,
    )));
    if let Some(changes) = sandbox_changes_text(run.changed_files, run.patch) {
        facts.push(changes);
    }
    if let (Some(cores), Some(now)) = (run.cores, now_cores)
        && cores != now
        && let Some(text) = sandbox_cores_text(Some(cores))
    {
        facts.push(format!("ran on {text}"));
    }
    facts
}

/// "3 changed files weren’t applied".
#[uniffi::export]
pub fn sandbox_held_text(files: u32) -> String {
    match files {
        0 => "Changes weren’t applied".into(),
        1 => "1 changed file wasn’t applied".into(),
        n => format!("{n} changed files weren’t applied"),
    }
}

/// The held changes' section: its title, why they were held, and whether
/// Apply is offered.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxHeldView {
    /// "3 changed files weren’t applied".
    pub title: String,
    /// The run's `heldReason`, or the folder-changed sentence from an older
    /// host.
    pub reason: String,
    /// False when they were held for safety: Apply would refuse, only Drop.
    pub can_apply: bool,
}

/// What the held section says, from the run that left them (found in
/// `runs`, the host's or the record's).
#[uniffi::export]
pub fn sandbox_held_view(held: SandboxHeld, runs: Vec<SandboxRunInfo>) -> SandboxHeldView {
    let run = runs.iter().find(|r| r.id == held.run_id);
    SandboxHeldView {
        title: sandbox_held_text(held.count()),
        reason: run.and_then(|r| r.held_reason.clone()).unwrap_or_else(|| {
            "The session’s folder changed while the run ran, so these were held back.".into()
        }),
        can_apply: !run.is_some_and(|r| r.held_for_safety),
    }
}

/// The run's detail under its facts: why its changes weren't applied or
/// brought back, the files it made executable, and the processes it left.
#[uniffi::export]
pub fn sandbox_run_notes(run: SandboxRunInfo) -> Vec<String> {
    let mut notes = Vec::new();
    match run.patch {
        Some(SandboxPatch::Held) => notes.push(run.held_reason.clone().unwrap_or_else(|| {
            "Its changes weren’t applied: the folder changed while it ran.".into()
        })),
        Some(SandboxPatch::Skipped) => notes.push(match (&run.held_reason, run.background) {
            (Some(reason), _) => format!("Its changes weren’t brought back. {reason}"),
            (None, true) => "Its changes weren’t brought back: it ran in the background.".into(),
            (None, false) => "Its changes weren’t brought back: another run was going.".into(),
        }),
        _ => {}
    }
    if !run.executables.is_empty() {
        const SHOWN: usize = 5;
        let mut names = run.executables[..run.executables.len().min(SHOWN)].join(", ");
        if run.executables.len() > SHOWN {
            names.push_str(&format!(" and {} more", run.executables.len() - SHOWN));
        }
        notes.push(format!("Made executable: {names}."));
    }
    if run.stopped_leftovers {
        notes.push("Processes it left running were stopped.".into());
    }
    notes
}

/// What a changed file's kind reads as.
#[uniffi::export]
pub fn sandbox_change_label(change: String) -> String {
    match change.as_str() {
        "added" => "Added",
        "deleted" => "Deleted",
        "mode" => "Mode changed",
        _ => "Modified",
    }
    .into()
}

/// Live runs first (the newest of them on top), then the rest, newest
/// first.
#[uniffi::export]
pub fn sandbox_order_runs(runs: Vec<SandboxRunInfo>) -> Vec<SandboxRunInfo> {
    let mut runs = runs;
    runs.sort_by(|a, b| {
        a.ended_at
            .is_some()
            .cmp(&b.ended_at.is_some())
            .then(b.started_at.cmp(&a.started_at))
    });
    runs
}

/// How a line or row is coloured: running, an error, or quiet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxTone {
    Running,
    Error,
    Muted,
}

/// The dock's line (§10.3 in a sentence).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxLine {
    /// "Creating sandbox…", "Sandbox", "Sandbox ready", "Sandbox stopped",
    /// "Sandbox · couldn’t run".
    pub lead: String,
    /// The command of the run going now, uncut.
    pub command: Option<String>,
    /// "8 cores".
    pub size: Option<String>,
    /// When the run going now started, for the ticking time.
    pub since: Option<i64>,
    /// "+2 in background".
    pub background: Option<String>,
    /// The record's one line, under an error or as progress.
    pub message: Option<String>,
    pub busy: bool,
    pub tone: SandboxTone,
    /// The run Stop stops.
    pub stop_run_id: Option<String>,
    /// "3 changed files weren’t applied", when changes are held (of all of
    /// the session's sandboxes together).
    pub held: Option<String>,
    /// After the rest with several sandboxes: "1 couldn’t run".
    #[uniffi(default)]
    pub trail: Option<String>,
    /// Which sandbox holds the changes Review opens: its name, none for the
    /// session's first.
    #[uniffi(default)]
    pub held_sandbox: Option<String>,
    /// How many sandboxes the line speaks for (deleted ones aren't counted;
    /// 1 when it names one).
    #[uniffi(default = 1)]
    pub count: u32,
}

/// The dock's line for a session's record. With several sandboxes one line
/// counts them ("3 sandboxes · 2 running"), as the desktop's does; the sheet
/// has each one. A deleted one isn't counted; with one left (a named one,
/// say) the line is that one's.
#[uniffi::export]
pub fn sandbox_line(record: SandboxRecord) -> SandboxLine {
    let live = crate::cloud_sandbox_several::live_sandboxes(&record);
    let held = crate::cloud_sandbox_several::held_of_all(&record);
    let several = live.len() + record.more_sandboxes as usize > 1;
    let mut line = if several {
        crate::cloud_sandbox_several::several_line(&record, &live)
    } else {
        let only = live.first().cloned().unwrap_or_else(|| SandboxRecord {
            others: Vec::new(),
            ..record.clone()
        });
        one_line(only)
    };
    if line.held.is_some() || several {
        line.held = held.as_ref().map(|(files, _)| sandbox_held_text(*files));
        line.held_sandbox = held.and_then(|(_, name)| name);
    }
    line
}

/// One sandbox's line.
fn one_line(record: SandboxRecord) -> SandboxLine {
    let size = sandbox_cores_text(record.cores);
    let live = record.run.as_ref().filter(|r| r.live());
    // Background runs besides the one the line names.
    let others = record
        .live_runs
        .saturating_sub(u32::from(live.is_some_and(|r| r.background)));
    let mut line = SandboxLine {
        lead: sandbox_state_label(record.state),
        command: None,
        size: None,
        since: None,
        background: (others > 0).then(|| format!("+{others} in background")),
        message: None,
        busy: sandbox_busy(record.state),
        tone: SandboxTone::Muted,
        stop_run_id: None,
        held: record
            .held_patch
            .as_ref()
            .map(|h| sandbox_held_text(h.count())),
        trail: None,
        held_sandbox: record.held_patch.as_ref().and(record.name.clone()),
        count: 1,
    };
    match record.state {
        SandboxState::Running => {
            line.tone = SandboxTone::Running;
            line.size = size;
            if let Some(run) = live {
                line.lead = "Sandbox".into();
                line.command = Some(run.command.clone());
                line.since = Some(run.started_at);
                line.stop_run_id = Some(run.id.clone());
            } else {
                line.lead = "Sandbox running".into();
            }
        }
        SandboxState::Idle => {
            line.lead = "Sandbox ready".into();
            line.size = size;
            line.busy = false;
        }
        SandboxState::Stopped => {
            line.lead = "Sandbox stopped".into();
            line.busy = false;
        }
        SandboxState::Error => {
            line.lead = "Sandbox · couldn’t run".into();
            line.message = record.message.clone();
            line.tone = SandboxTone::Error;
            line.busy = false;
        }
        SandboxState::Deleted => {
            // Quiet and without actions: the record stays a day to say so.
            line.lead = "Sandbox deleted".into();
            line.message = Some(deleted_message(&record));
            line.busy = false;
            line.held = None;
            line.background = None;
        }
        SandboxState::Unknown => {
            line.lead = "Sandbox".into();
            line.size = size;
            line.busy = false;
        }
        _ => line.message = record.message.clone(),
    }
    line
}

/// The Sandbox sheet's head: the state, the size, how long it has been awake.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxHeader {
    /// "Running", "Ready", "Stopped", "Creating sandbox…".
    pub state: String,
    /// "8 cores, 16 GB".
    pub size: Option<String>,
    /// "Awake 1 h 30 min in total"; none when it hasn't been.
    pub awake: Option<String>,
    /// Awake and not on its way to sleep: Stop sandbox is offered.
    pub can_stop: bool,
    /// Delete sandbox is offered (not once it is deleted).
    pub can_delete: bool,
    pub busy: bool,
    /// The line under the head: the record's `message` (progress, what
    /// failed, why it was deleted).
    pub message: Option<String>,
}

/// A deleted sandbox's line: the host's words, else what happens next.
fn deleted_message(record: &SandboxRecord) -> String {
    record
        .message
        .clone()
        .unwrap_or_else(|| "The next run in a sandbox makes a new one.".into())
}

/// The sheet's head for a record; `hours_used` is the host's fresh figure
/// when it has one.
#[uniffi::export]
pub fn sandbox_header(record: SandboxRecord, hours_used: Option<f64>) -> SandboxHeader {
    let seconds = hours_used.map_or(record.seconds, |h| h * 3600.0);
    let deleted = record.state == SandboxState::Deleted;
    SandboxHeader {
        state: if deleted {
            "Sandbox deleted".into()
        } else {
            sandbox_state_label(record.state)
        },
        size: (!deleted)
            .then(|| sandbox_size_text(record.cores, record.memory_gb))
            .flatten(),
        awake: sandbox_awake_text(seconds),
        can_stop: sandbox_awake(record.state) && record.state != SandboxState::Stopping,
        can_delete: !deleted,
        busy: sandbox_busy(record.state),
        message: if deleted {
            Some(deleted_message(&record))
        } else {
            record.message.clone()
        },
    }
}

/// How often a screen showing `record` asks again, in ms: 3 s while
/// something is happening, 15 s otherwise. The phones never ask from the
/// background.
#[uniffi::export]
pub fn sandbox_poll_ms(record: Option<SandboxRecord>) -> u64 {
    let busy = |r: &SandboxRecord| sandbox_busy(r.state) || r.live_runs > 0;
    match record {
        Some(r) if busy(&r) || r.others.iter().any(busy) => 3_000,
        _ => 15_000,
    }
}

/// A scope refusal from the session's computer ("CloudSandboxPatch needs
/// the workspace scope") as the person reads it; none for anything else.
#[uniffi::export]
pub fn sandbox_scope_text(error: String, computer: String) -> Option<String> {
    let (_, rest) = error.split_once(" needs the ")?;
    let scope = rest
        .strip_suffix(" scope")
        .or_else(|| rest.split(" scope").next())?;
    let what = match scope.trim() {
        "workspace" => "Workspace",
        "admin" => "Admin",
        "drive" => "Drive",
        "observe" => "Observe",
        _ => return None,
    };
    Some(format!(
        "This phone needs {what} access on {computer}. Allow it there in Settings → Remote access."
    ))
}

// ── The transcript (§10.6) ──────────────────────────────────────────────────

/// The `halterio` server's sandbox tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SandboxToolKind {
    Run,
    Status,
    Output,
    StopRun,
    Expose,
    Release,
}

/// What the app read from a tool call's `input`: the fields the sandbox
/// tools use.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SandboxToolInput {
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub background: bool,
    pub cores: Option<u32>,
    pub port: Option<i64>,
    /// `run` or `runId`.
    pub run: Option<String>,
    pub delete: bool,
    /// Which of the session's sandboxes: its name, none for the first.
    #[uniffi(default)]
    pub sandbox: Option<String>,
}

/// A sandbox tool's line: "Sandbox" and what it did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxToolChip {
    pub tool: SandboxToolKind,
    /// "Sandbox".
    pub label: String,
    /// The command, "status", "expose port 3000", "output of r-1", "stop",
    /// "delete".
    pub detail: String,
    /// A `sandbox_run`'s command (what runs are matched on).
    pub command: Option<String>,
    /// The sandbox it acted on: its name, none for the session's first.
    #[uniffi(default)]
    pub sandbox: Option<String>,
}

/// The sandbox tool a call is (`kind` `mcp` on server `halterio`, or a
/// harness's own name `mcp__halterio__sandbox_run`), or none.
#[uniffi::export]
pub fn sandbox_tool(
    kind: String,
    server: Option<String>,
    tool: Option<String>,
    name: Option<String>,
    input: SandboxToolInput,
) -> Option<SandboxToolChip> {
    const PREFIX: &str = "mcp__halterio__";
    let named = match (kind.as_str(), server.as_deref(), tool.as_deref()) {
        ("mcp", Some("halterio"), Some(tool)) => Some(tool.to_string()),
        ("mcp", _, Some(tool)) if tool.starts_with(PREFIX) => {
            Some(tool[PREFIX.len()..].to_string())
        }
        _ => name
            .as_deref()
            .and_then(|n| n.strip_prefix(PREFIX))
            .map(str::to_string),
    }?;
    let tool = match named.as_str() {
        "sandbox_run" => SandboxToolKind::Run,
        "sandbox_status" => SandboxToolKind::Status,
        "sandbox_output" => SandboxToolKind::Output,
        "sandbox_stop_run" => SandboxToolKind::StopRun,
        "sandbox_expose" => SandboxToolKind::Expose,
        "sandbox_release" => SandboxToolKind::Release,
        _ => return None,
    };
    let run = input.run.clone().filter(|r| !r.trim().is_empty());
    let (detail, command) = match tool {
        SandboxToolKind::Run => {
            let command = input.command.clone().unwrap_or_default();
            (
                if command.is_empty() {
                    "run".to_string()
                } else {
                    command.clone()
                },
                Some(command),
            )
        }
        SandboxToolKind::Status => ("status".into(), None),
        SandboxToolKind::Output => (
            run.map_or("output".into(), |r| format!("output of {r}")),
            None,
        ),
        SandboxToolKind::StopRun => (
            run.map_or("stop a run".into(), |r| format!("stop {r}")),
            None,
        ),
        SandboxToolKind::Expose => (
            input
                .port
                .map_or("expose a port".into(), |p| format!("expose port {p}")),
            None,
        ),
        SandboxToolKind::Release => (if input.delete { "delete" } else { "stop" }.into(), None),
    };
    let sandbox = input.sandbox.clone().filter(|s| !s.trim().is_empty());
    Some(SandboxToolChip {
        tool,
        label: crate::cloud_sandbox_several::sandbox_label(sandbox.clone()),
        detail,
        command,
        sandbox,
    })
}

/// One `sandbox_run` call of a message, in part order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SandboxCall {
    /// The part's id (or any key the app likes).
    pub id: String,
    pub command: String,
    /// The part's `isError`.
    pub failed: bool,
    /// The sandbox the call names: its name, none for the session's first.
    #[uniffi(default)]
    pub sandbox: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SandboxMatch {
    pub id: String,
    pub run: SandboxRunInfo,
    /// The call's sandbox (what its row opens): none for the first.
    #[uniffi(default)]
    pub sandbox: Option<String>,
}

/// Both sides cut at 500 characters (§10.6), by characters as the host cuts.
fn cut(command: &str) -> String {
    command.chars().take(500).collect()
}

/// Which run of the record each `sandbox_run` call of one message is
/// (§10.6), the web's `matchSandboxRuns`: the newest run whose command
/// equals the call's (both cut at 500 characters) and that started at or
/// after the message's `createdAt`. Several calls of one command in one
/// message match in order: the last n such runs, oldest first, go to the n
/// calls in part order. With fewer runs than calls, the calls that didn't
/// fail take them first (a failed call most likely never started). A call
/// with no run left gets none.
#[uniffi::export]
pub fn match_sandbox_runs(
    created_at: i64,
    calls: Vec<SandboxCall>,
    runs: Vec<SandboxRunInfo>,
) -> Vec<SandboxMatch> {
    let mut by_command: Vec<(String, Vec<&SandboxCall>)> = Vec::new();
    for call in &calls {
        let key = cut(&call.command);
        match by_command.iter_mut().find(|(k, _)| *k == key) {
            Some((_, same)) => same.push(call),
            None => by_command.push((key, vec![call])),
        }
    }
    let mut out = Vec::new();
    for (command, all) in by_command {
        let mut candidates: Vec<&SandboxRunInfo> = runs
            .iter()
            .filter(|r| cut(&r.command) == command && r.started_at >= created_at)
            .collect();
        candidates.sort_by(|a, b| a.started_at.cmp(&b.started_at).then(a.id.cmp(&b.id)));
        let mine = &candidates[candidates.len().saturating_sub(all.len())..];
        let ok: Vec<&SandboxCall> = all.iter().copied().filter(|c| !c.failed).collect();
        let takers = if mine.len() < all.len() && mine.len() <= ok.len() {
            ok
        } else {
            all
        };
        let offset = takers.len() - mine.len();
        for (i, run) in mine.iter().enumerate() {
            if let Some(call) = takers.get(offset + i) {
                out.push(SandboxMatch {
                    id: call.id.clone(),
                    run: (*run).clone(),
                    sandbox: call.sandbox.clone(),
                });
            }
        }
    }
    out
}

// ── Output ──────────────────────────────────────────────────────────────────

/// The text without escape sequences (CSI, OSC, two-byte ones) or carriage
/// returns. A carriage return inside a line keeps what came after the last
/// one (a progress bar redrawn in place).
#[uniffi::export]
pub fn sandbox_strip_ansi(text: String) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let clean = strip_escapes(line);
        let kept = match clean.trim_end_matches('\r').rfind('\r') {
            Some(at) => &clean[at + 1..],
            None => clean.as_str(),
        };
        out.push_str(&kept.replace('\r', ""));
    }
    out
}

fn strip_escapes(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\u{1b}' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        match chars.get(i + 1) {
            // CSI: parameters 0x30–0x3F, intermediates 0x20–0x2F, a final 0x40–0x7E.
            Some('[') => {
                let mut j = i + 2;
                while j < chars.len() && ('0'..='?').contains(&chars[j]) {
                    j += 1;
                }
                while j < chars.len() && (' '..='/').contains(&chars[j]) {
                    j += 1;
                }
                i = if j < chars.len() && ('@'..='~').contains(&chars[j]) {
                    j + 1
                } else {
                    j
                };
            }
            // OSC: up to BEL or ESC \.
            Some(']') => {
                let mut j = i + 2;
                while j < chars.len() {
                    if chars[j] == '\u{7}' {
                        j += 1;
                        break;
                    }
                    if chars[j] == '\u{1b}' && chars.get(j + 1) == Some(&'\\') {
                        j += 2;
                        break;
                    }
                    j += 1;
                }
                i = j;
            }
            Some(c) if ('@'..='Z').contains(c) || ('\\'..='_').contains(c) => i += 2,
            _ => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// §10.2's live example, as the sidebar preferences carry it.
    fn live_example() -> Value {
        json!({
          "sessionId": "de524049-60ed-43e7-9842-18156c6a986e",
          "sandboxId": "sb-d45dc0c9-df71-4e28-a23e-0dca4160cff5",
          "hostDeviceId": "9257ef5f-3a8f-4f12-a604-504562af0b3c",
          "state": "running", "machine": "default", "cores": 4, "memoryGb": 8, "rate": 1,
          "run": { "background": true, "command": "python3 -m http.server 8000", "cores": 4, "id": "r-7cf96d92", "startedAt": 1796704003153u64 },
          "runs": [
            { "background": true, "command": "python3 -m http.server 8000", "cores": 4, "id": "r-7cf96d92", "startedAt": 1796704003153u64 },
            { "changedFiles": 1, "command": "sleep 15; echo \"from the long run\" >> notes.txt", "cores": 2, "durationMs": 15006,
              "endedAt": 1796701975726u64, "exitCode": 0, "id": "r-61021a36", "patch": "held", "startedAt": 1796701960359u64 },
            { "changedFiles": 2, "command": "echo hi", "cores": 2, "durationMs": 17, "endedAt": 1796701937979u64,
              "exitCode": 0, "id": "r-d087307d", "patch": "applied", "startedAt": 1796701937596u64 }
          ],
          "liveRuns": 1,
          "ports": [
            { "port": 8000, "url": "https://box-node-982dcf1c2436f2b6-8000.on.boat.dev" },
            { "port": 8001, "url": "https://box-node-982dcf1c2436f2b6-8001.on.boat.dev" }
          ],
          "seconds": 1561,
          "heldPatch": { "runId": "r-61021a36", "files": [{ "path": "notes.txt", "change": "modified" }], "at": 1796701975713u64 },
          "updatedAt": 1796704004092u64
        })
    }

    fn summary(id: &str, command: &str, started_at: i64) -> SandboxRunInfo {
        run(&json!({ "id": id, "command": command, "startedAt": started_at, "endedAt": started_at + 10, "exitCode": 0 })).unwrap()
    }

    #[test]
    fn the_record_reads_the_contracts_live_example() {
        let prefs = json!({ "hive": [], "cloudSandboxes": [live_example()] }).to_string();
        let records = sandbox_records(prefs);
        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.session_id, "de524049-60ed-43e7-9842-18156c6a986e");
        assert_eq!(r.state, SandboxState::Running);
        assert_eq!(r.cores, Some(4));
        assert_eq!(r.memory_gb, Some(8.0));
        assert_eq!(r.runs.len(), 3);
        assert!(r.runs[0].background && r.runs[0].live());
        assert_eq!(r.runs[1].patch, Some(SandboxPatch::Held));
        assert_eq!(r.runs[1].changed_files, 1);
        assert!(!r.runs[1].full);
        assert_eq!(r.ports.len(), 2);
        assert_eq!(r.held_patch.as_ref().unwrap().files[0].path, "notes.txt");
        assert_eq!(r.seconds, 1561.0);
        // An older host publishes none; a bad answer is none too.
        assert!(sandbox_records(json!({ "hive": [] }).to_string()).is_empty());
        assert!(sandbox_records("not json".into()).is_empty());
    }

    #[test]
    fn null_fields_are_absent_and_a_row_without_host_or_state_is_none() {
        let r = record("s", &json!({ "hostDeviceId": "h", "state": "idle", "cores": null, "run": null, "runs": null, "ports": null, "sandboxId": null, "message": null })).unwrap();
        assert_eq!(
            (r.cores, r.run, r.sandbox_id, r.message),
            (None, None, None, None)
        );
        assert!(r.runs.is_empty() && r.ports.is_empty());
        assert!(record("s", &json!({ "state": "idle" })).is_none());
        assert!(record("s", &json!({ "hostDeviceId": "h" })).is_none());
        assert!(record("s", &Value::Null).is_none());
        assert!(record("", &json!({ "hostDeviceId": "h", "state": "idle" })).is_none());
    }

    #[test]
    fn an_unknown_state_reads_neutrally_and_bad_entries_are_dropped() {
        let r = record("s", &json!({
            "hostDeviceId": "h", "state": "hibernating",
            "runs": [{ "id": "a" }, "x", { "id": "b", "command": "ls", "startedAt": 1 }],
            "ports": [{ "port": 0, "url": "https://x" }, { "port": 80, "url": "javascript:alert(1)" }, { "port": 8080, "url": "https://ok" }],
            "heldPatch": { "runId": "r", "files": [{ "path": "a.ts", "change": "modified" }, { "change": "added" }], "at": 5 },
            "message": "  Sending   the session’s files \n"
        })).unwrap();
        assert_eq!(r.state, SandboxState::Unknown);
        assert_eq!(r.raw_state, "hibernating");
        assert_eq!(sandbox_state_label(r.state), "Sandbox");
        assert!(!sandbox_busy(r.state));
        assert_eq!(
            r.runs.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
        assert_eq!(
            r.ports,
            vec![SandboxPortInfo {
                port: 8080,
                url: "https://ok".into()
            }]
        );
        assert_eq!(r.held_patch.unwrap().files.len(), 1);
        assert_eq!(r.message.as_deref(), Some("Sending the session’s files"));
        // The host's words for the person's own maximum: where a phone has it.
        let full = json!({ "hostDeviceId": "h", "state": "error",
            "message": "That is your own setting: How agents use Cloud, on the Cloud page of Settings." });
        assert_eq!(
            record("s", &full).unwrap().message.as_deref(),
            Some("That is your own setting: How agents use Cloud, under Computers.")
        );
    }

    #[test]
    fn the_hosts_answers() {
        let runs = sandbox_runs_reply("s".into(), json!({
            "sandbox": live_example(), "hoursUsed": 0.43,
            "runs": [{ "changedFiles": [{ "change": "added", "path": "made-there.txt" }, { "change": "modified", "path": "notes.txt" }],
                       "command": "echo", "cores": 2, "cwd": "", "durationMs": 17, "endedAt": 1796701937979u64, "exitCode": 0,
                       "id": "r-d087307d", "outputBytes": 31, "patch": "applied", "startedAt": 1796701937596u64, "tail": " M notes.txt\n" }]
        }).to_string()).unwrap();
        assert_eq!(runs.sandbox.unwrap().session_id, "s");
        assert_eq!(runs.hours_used, Some(0.43));
        let full = &runs.runs[0];
        assert!(full.full);
        assert_eq!(full.changed_files, 2);
        assert_eq!(full.files[0].change, "added");
        assert_eq!(full.output_bytes, 31);
        assert!(
            sandbox_runs_reply(
                "s".into(),
                json!({ "sandbox": null, "hoursUsed": null, "runs": [] }).to_string()
            )
            .unwrap()
            .sandbox
            .is_none()
        );

        let page = sandbox_output_page(json!({ "runId": "r-1", "data": "abc", "offset": 0, "nextOffset": 3, "total": 48211, "outputBytes": 48211, "done": false, "exitCode": null, "live": true }).to_string(), "r-1".into(), 0).unwrap();
        assert_eq!(
            (
                page.next_offset,
                page.total,
                page.done,
                page.live,
                page.exit_code
            ),
            (3, 48211, false, true, None)
        );

        assert_eq!(
            sandbox_watch_item(
                json!({ "data": "04:01:45\n", "event": "output", "offset": 9 }).to_string()
            ),
            Some(SandboxWatchItem::Output {
                offset: 9,
                data: "04:01:45\n".into(),
                next_offset: 18,
            })
        );
        // A newer host says where the next item starts: that wins.
        assert_eq!(
            sandbox_watch_item(
                json!({ "data": "é\n", "event": "output", "offset": 18, "nextOffset": 21 })
                    .to_string()
            ),
            Some(SandboxWatchItem::Output {
                offset: 18,
                data: "é\n".into(),
                next_offset: 21,
            })
        );
        let SandboxWatchItem::End { run: Some(end) } = sandbox_watch_item(json!({ "event": "end", "run": { "command": "date", "durationMs": 420018, "endedAt": 1796702926017u64, "exitCode": 0, "id": "r-0841dfac", "outputBytes": 18, "patch": "none", "startedAt": 1796702505660u64, "tail": "x" } }).to_string()).unwrap() else {
            panic!("an end with its run")
        };
        assert_eq!(end.exit_code, Some(0));
        assert!(sandbox_watch_item(json!({ "event": "other" }).to_string()).is_none());

        assert_eq!(
            sandbox_settings(json!({ "enabled": false }).to_string()),
            Some(SandboxSettings {
                enabled: false,
                local_sessions: false
            })
        );
        assert!(
            sandbox_run_reply(
                json!({ "id": "r", "command": "x", "startedAt": 1, "stopped": true, "endedAt": 2 })
                    .to_string()
            )
            .unwrap()
            .stopped
        );
    }

    #[test]
    fn states_sizes_and_time_awake() {
        assert_eq!(
            sandbox_state_label(SandboxState::Creating),
            "Creating sandbox…"
        );
        assert_eq!(
            sandbox_state_label(SandboxState::Starting),
            "Starting sandbox…"
        );
        assert_eq!(sandbox_state_label(SandboxState::Syncing), "Syncing files…");
        assert_eq!(sandbox_state_label(SandboxState::Running), "Running");
        assert_eq!(sandbox_state_label(SandboxState::Idle), "Ready");
        assert_eq!(
            sandbox_state_label(SandboxState::Stopping),
            "Stopping sandbox…"
        );
        assert_eq!(sandbox_state_label(SandboxState::Stopped), "Stopped");
        assert_eq!(sandbox_state_label(SandboxState::Error), "Couldn’t run");
        assert_eq!(sandbox_state_label(SandboxState::Deleted), "Deleted");
        assert!(sandbox_busy(SandboxState::Running) && !sandbox_busy(SandboxState::Stopped));
        assert!(sandbox_awake(SandboxState::Idle) && !sandbox_awake(SandboxState::Stopped));

        assert_eq!(
            sandbox_size_text(Some(8), Some(16.0)).as_deref(),
            Some("8 cores, 16 GB")
        );
        assert_eq!(
            sandbox_size_text(Some(2), Some(4.5)).as_deref(),
            Some("2 cores, 4.5 GB")
        );
        assert_eq!(sandbox_size_text(Some(1), None).as_deref(), Some("1 core"));
        assert_eq!(sandbox_size_text(None, Some(4.0)), None);

        assert_eq!(
            sandbox_awake_text(5400.0).as_deref(),
            Some("Awake 1 h 30 min in total")
        );
        assert_eq!(sandbox_awake_text(0.0), None);
        assert_eq!(sandbox_awake_text(f64::NAN), None);
    }

    #[test]
    fn durations_and_cut_commands() {
        assert_eq!(sandbox_duration_text(0), "0 s");
        assert_eq!(sandbox_duration_text(42_400), "42 s");
        assert_eq!(sandbox_duration_text(4 * 60_000 + 5_000), "4 min");
        assert_eq!(sandbox_duration_text(65 * 60_000), "1 h 5 min");
        assert_eq!(sandbox_duration_text(120 * 60_000), "2 h");
        assert_eq!(
            sandbox_middle_truncate("cargo test --workspace".into(), 40),
            "cargo test --workspace"
        );
        let cut = sandbox_middle_truncate(
            "cargo test --workspace --all-features -- --nocapture".into(),
            21,
        );
        assert_eq!(cut.chars().count(), 21);
        assert!(cut.starts_with("cargo test") && cut.ends_with("nocapture") && cut.contains('…'));
        assert_eq!(sandbox_middle_truncate("a\n  b".into(), 10), "a b");
    }

    #[test]
    fn outcomes_facts_and_changes() {
        let mut r = summary("r", "make", 1_000);
        assert_eq!(sandbox_run_outcome(r.clone()).label, "Passed");
        r.exit_code = Some(101);
        let failed = sandbox_run_outcome(r.clone());
        assert_eq!(
            (failed.kind, failed.label.as_str(), failed.spoken.as_str()),
            (
                SandboxOutcomeKind::Failed,
                "Exit 101",
                "Failed, exit code 101"
            )
        );
        r.timed_out = true;
        assert_eq!(
            sandbox_run_outcome(r.clone()).kind,
            SandboxOutcomeKind::TimedOut
        );
        r.timed_out = false;
        r.stopped = true;
        assert_eq!(sandbox_run_outcome(r.clone()).label, "Stopped");
        r.ended_at = None;
        assert_eq!(
            sandbox_run_outcome(r.clone()).kind,
            SandboxOutcomeKind::Running
        );
        // Running: the time since it started.
        assert_eq!(sandbox_run_duration(r.clone(), 61_000), 60_000);

        assert_eq!(
            sandbox_changes_text(2, Some(SandboxPatch::Applied)).as_deref(),
            Some("2 files changed · applied")
        );
        assert_eq!(
            sandbox_changes_text(1, Some(SandboxPatch::Held)).as_deref(),
            Some("1 file changed · held")
        );
        assert_eq!(sandbox_changes_text(0, Some(SandboxPatch::None)), None);
        assert_eq!(sandbox_held_text(1), "1 changed file wasn’t applied");
        assert_eq!(sandbox_held_text(3), "3 changed files weren’t applied");

        let mut bg = summary("b", "npm run dev", 0);
        bg.background = true;
        bg.duration_ms = Some(600_000);
        bg.cores = Some(4);
        bg.changed_files = 2;
        bg.patch = Some(SandboxPatch::Applied);
        assert_eq!(
            sandbox_run_facts(bg, Some(8), 0),
            [
                "In the background",
                "10 min",
                "2 files changed · applied",
                "ran on 4 cores"
            ]
        );

        let ordered = sandbox_order_runs(vec![
            summary("old", "a", 1),
            {
                let mut l = summary("live", "b", 0);
                l.ended_at = None;
                l
            },
            summary("new", "c", 5),
        ]);
        assert_eq!(
            ordered.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["live", "new", "old"]
        );
    }

    #[test]
    fn the_docks_line_in_every_state() {
        let base = record(
            "s",
            &json!({
                "hostDeviceId": "h", "state": "running", "cores": 8, "memoryGb": 16,
                "run": { "id": "r-1", "command": "cargo test --workspace", "startedAt": 100 },
                "runs": [], "liveRuns": 0
            }),
        )
        .unwrap();
        let running = sandbox_line(base.clone());
        assert_eq!(running.lead, "Sandbox");
        assert_eq!(running.command.as_deref(), Some("cargo test --workspace"));
        assert_eq!(running.size.as_deref(), Some("8 cores"));
        assert_eq!(
            (
                running.tone,
                running.busy,
                running.stop_run_id.as_deref(),
                running.since
            ),
            (SandboxTone::Running, true, Some("r-1"), Some(100))
        );
        assert_eq!(
            sandbox_line(SandboxRecord {
                live_runs: 2,
                ..base.clone()
            })
            .background
            .as_deref(),
            Some("+2 in background")
        );
        let with = |state: SandboxState, message: Option<&str>| {
            sandbox_line(SandboxRecord {
                state,
                message: message.map(str::to_string),
                ..base.clone()
            })
        };
        let idle = with(SandboxState::Idle, None);
        assert_eq!(
            (idle.lead.as_str(), idle.size.as_deref(), idle.busy),
            ("Sandbox ready", Some("8 cores"), false)
        );
        assert_eq!(with(SandboxState::Stopped, None).lead, "Sandbox stopped");
        let creating = with(SandboxState::Creating, None);
        assert_eq!(
            (creating.lead.as_str(), creating.busy),
            ("Creating sandbox…", true)
        );
        assert_eq!(with(SandboxState::Starting, None).lead, "Starting sandbox…");
        let syncing = with(SandboxState::Syncing, Some("Sending the session’s files"));
        assert_eq!(
            (syncing.lead.as_str(), syncing.message.as_deref()),
            ("Syncing files…", Some("Sending the session’s files"))
        );
        let error = with(
            SandboxState::Error,
            Some("16 sandboxes run at once, and all of them are busy."),
        );
        assert_eq!(
            (error.lead.as_str(), error.tone, error.message.as_deref()),
            (
                "Sandbox · couldn’t run",
                SandboxTone::Error,
                Some("16 sandboxes run at once, and all of them are busy.")
            )
        );
        // A background run going is named, not counted again.
        let bg = run(
            &json!({ "id": "r-bg", "command": "npm run dev", "background": true, "startedAt": 1 }),
        )
        .unwrap();
        let line = sandbox_line(SandboxRecord {
            run: Some(bg),
            live_runs: 1,
            ..base.clone()
        });
        assert_eq!(
            (
                line.command.as_deref(),
                line.stop_run_id.as_deref(),
                line.background
            ),
            (Some("npm run dev"), Some("r-bg"), None)
        );
        // Held changes add their own line.
        let held = SandboxRecord {
            state: SandboxState::Idle,
            held_patch: Some(SandboxHeld {
                more_files: 0,
                run_id: "r".into(),
                files: vec![
                    SandboxFile {
                        path: "a".into(),
                        change: "added".into(),
                        binary: false
                    };
                    3
                ],
                at: 0,
            }),
            ..base.clone()
        };
        assert_eq!(
            sandbox_line(held).held.as_deref(),
            Some("3 changed files weren’t applied")
        );

        let head = sandbox_header(base.clone(), Some(1.5));
        assert_eq!(
            (
                head.state.as_str(),
                head.size.as_deref(),
                head.awake.as_deref(),
                head.can_stop
            ),
            (
                "Running",
                Some("8 cores, 16 GB"),
                Some("Awake 1 h 30 min in total"),
                true
            )
        );
        assert!(
            !sandbox_header(
                SandboxRecord {
                    state: SandboxState::Stopped,
                    ..base.clone()
                },
                None
            )
            .can_stop
        );
        assert_eq!(sandbox_poll_ms(Some(base.clone())), 3_000);
        assert_eq!(
            sandbox_poll_ms(Some(SandboxRecord {
                state: SandboxState::Idle,
                ..base
            })),
            15_000
        );
        assert_eq!(sandbox_poll_ms(None), 15_000);
    }

    #[test]
    fn a_scope_refusal_says_where_to_allow_it() {
        assert_eq!(
            sandbox_scope_text(
                "CloudSandboxPatch needs the workspace scope".into(),
                "Studio".into()
            )
            .as_deref(),
            Some(
                "This phone needs Workspace access on Studio. Allow it there in Settings → Remote access."
            )
        );
        assert!(sandbox_scope_text("the connection closed".into(), "Studio".into()).is_none());
    }

    fn input(command: &str) -> SandboxToolInput {
        SandboxToolInput {
            command: Some(command.into()),
            ..Default::default()
        }
    }

    fn call(id: &str, command: &str, failed: bool) -> SandboxCall {
        SandboxCall {
            id: id.into(),
            command: command.into(),
            failed,
            sandbox: None,
        }
    }

    fn matched(m: &[SandboxMatch], id: &str) -> Option<String> {
        m.iter().find(|x| x.id == id).map(|x| x.run.id.clone())
    }

    #[test]
    fn the_six_tools_and_their_lines() {
        let chip = |tool: &str, input: SandboxToolInput| {
            sandbox_tool(
                "mcp".into(),
                Some("halterio".into()),
                Some(tool.into()),
                None,
                input,
            )
        };
        assert_eq!(
            chip("sandbox_run", input("ls")).unwrap().tool,
            SandboxToolKind::Run
        );
        assert_eq!(
            chip("sandbox_run", input("ls")).unwrap().command.as_deref(),
            Some("ls")
        );
        assert_eq!(
            sandbox_tool(
                "unknown".into(),
                None,
                None,
                Some("mcp__halterio__sandbox_status".into()),
                Default::default()
            )
            .unwrap()
            .detail,
            "status"
        );
        assert_eq!(
            sandbox_tool(
                "mcp".into(),
                Some("claude".into()),
                Some("mcp__halterio__sandbox_run".into()),
                None,
                input("x")
            )
            .unwrap()
            .tool,
            SandboxToolKind::Run
        );
        assert!(
            sandbox_tool(
                "mcp".into(),
                Some("github".into()),
                Some("sandbox_run".into()),
                None,
                input("x")
            )
            .is_none()
        );
        assert!(chip("set_title", Default::default()).is_none());
        assert_eq!(
            chip(
                "sandbox_expose",
                SandboxToolInput {
                    port: Some(3000),
                    ..Default::default()
                }
            )
            .unwrap()
            .detail,
            "expose port 3000"
        );
        assert_eq!(
            chip(
                "sandbox_release",
                SandboxToolInput {
                    delete: true,
                    ..Default::default()
                }
            )
            .unwrap()
            .detail,
            "delete"
        );
        assert_eq!(
            chip(
                "sandbox_stop_run",
                SandboxToolInput {
                    run: Some("r-1".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .detail,
            "stop r-1"
        );
        assert_eq!(
            chip(
                "sandbox_output",
                SandboxToolInput {
                    run: Some("r-1".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .detail,
            "output of r-1"
        );
    }

    #[test]
    fn a_call_matches_the_newest_run_of_its_command_after_the_message() {
        let runs = vec![
            summary("new", "cargo test", 3000),
            summary("mid", "cargo test", 2000),
            summary("old", "cargo test", 500),
            summary("other", "make", 2500),
        ];
        assert_eq!(
            matched(
                &match_sandbox_runs(1000, vec![call("p1", "cargo test", false)], runs),
                "p1"
            )
            .as_deref(),
            Some("new")
        );
        // A run before the message is no match.
        assert!(
            match_sandbox_runs(
                1000,
                vec![call("p1", "cargo test", true)],
                vec![summary("old", "cargo test", 999)]
            )
            .is_empty()
        );
    }

    #[test]
    fn two_identical_commands_in_one_message_match_in_order() {
        let m = match_sandbox_runs(
            1000,
            vec![
                call("p1", "cargo test", false),
                call("p2", "cargo test", false),
            ],
            vec![
                summary("second", "cargo test", 2000),
                summary("first", "cargo test", 1500),
            ],
        );
        assert_eq!(matched(&m, "p1").as_deref(), Some("first"));
        assert_eq!(matched(&m, "p2").as_deref(), Some("second"));
    }

    #[test]
    fn a_call_that_failed_to_start_leaves_the_run_to_the_one_that_didnt() {
        let m = match_sandbox_runs(
            1000,
            vec![
                call("p1", "cargo test", false),
                call("p2", "cargo test", true),
            ],
            vec![summary("only", "cargo test", 1500)],
        );
        assert_eq!(matched(&m, "p1").as_deref(), Some("only"));
        assert_eq!(matched(&m, "p2"), None);
    }

    #[test]
    fn commands_are_compared_cut_at_500_characters() {
        let long = format!("echo {}", "x".repeat(700));
        let m = match_sandbox_runs(
            0,
            vec![call("p1", &long, false)],
            vec![summary("cut", &long[..500], 10)],
        );
        assert_eq!(matched(&m, "p1").as_deref(), Some("cut"));
        let other = match_sandbox_runs(
            0,
            vec![call("p1", &long, false)],
            vec![summary("diff", &format!("{}y", &long[..499]), 10)],
        );
        assert!(other.is_empty());
    }

    #[test]
    fn ansi_escapes_and_carriage_returns_go() {
        assert_eq!(
            sandbox_strip_ansi("\u{1b}[1;32mok\u{1b}[0m done".into()),
            "ok done"
        );
        assert_eq!(sandbox_strip_ansi("\u{1b}]0;title\u{7}text".into()), "text");
        assert_eq!(
            sandbox_strip_ansi("10%\r50%\r100%\nnext\r\n".into()),
            "100%\nnext\n"
        );
        assert_eq!(
            sandbox_strip_ansi("a\u{1b}[38;5;196mred\u{1b}[39m".into()),
            "ared"
        );
        assert_eq!(sandbox_strip_ansi("plain ünïcode".into()), "plain ünïcode");
    }

    #[test]
    fn the_additions_after_hc20_are_read() {
        let r = run(&json!({
            "id": "r-1", "command": "make", "startedAt": 1, "endedAt": 2, "exitCode": 0,
            "changedFiles": [{ "path": "a.sh", "change": "mode" }], "patch": "held",
            "heldReason": "Held for safety: a symbolic link (a.txt).  Nothing was applied.",
            "heldForSafety": true, "executables": ["a.sh", "", 3], "stoppedLeftovers": true
        }))
        .unwrap();
        assert_eq!(
            r.held_reason.as_deref(),
            Some("Held for safety: a symbolic link (a.txt). Nothing was applied.")
        );
        assert!(r.held_for_safety && r.stopped_leftovers);
        assert_eq!(r.executables, ["a.sh"]);
        // An older host has none of them.
        let old = summary("r-2", "make", 1);
        assert!(old.held_reason.is_none() && !old.held_for_safety && old.executables.is_empty());
    }

    #[test]
    fn the_held_section_says_why_and_offers_drop_only_when_held_for_safety() {
        let held = SandboxHeld {
            more_files: 0,
            run_id: "r-1".into(),
            files: vec![SandboxFile {
                path: "a".into(),
                change: "modified".into(),
                binary: false,
            }],
            at: 1,
        };
        let mut r = summary("r-1", "make", 1);
        let old = sandbox_held_view(held.clone(), vec![r.clone()]);
        assert_eq!(old.title, "1 changed file wasn’t applied");
        assert!(old.reason.contains("folder changed") && old.can_apply);
        r.held_reason =
            Some("Held for safety: a file in .git (.git/hooks/x). Nothing was applied.".into());
        r.held_for_safety = true;
        let safety = sandbox_held_view(held.clone(), vec![r.clone()]);
        assert!(safety.reason.starts_with("Held for safety") && !safety.can_apply);
        // The run isn't listed (cut from the record's ten): Apply stays, the host decides.
        assert!(sandbox_held_view(held, vec![]).can_apply);
    }

    #[test]
    fn a_runs_notes_say_what_became_of_its_changes() {
        let mut r = summary("r-1", "make", 1);
        assert!(sandbox_run_notes(r.clone()).is_empty());
        r.patch = Some(SandboxPatch::Skipped);
        r.held_reason = Some("This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed.".into());
        assert_eq!(
            sandbox_run_notes(r.clone()),
            [
                "Its changes weren’t brought back. This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed."
            ]
        );
        r.held_reason = None;
        r.background = true;
        assert_eq!(
            sandbox_run_notes(r.clone()),
            ["Its changes weren’t brought back: it ran in the background."]
        );
        r.background = false;
        r.patch = Some(SandboxPatch::Held);
        r.executables = (1..=7).map(|i| format!("bin/{i}")).collect();
        r.stopped_leftovers = true;
        assert_eq!(
            sandbox_run_notes(r),
            [
                "Its changes weren’t applied: the folder changed while it ran.",
                "Made executable: bin/1, bin/2, bin/3, bin/4, bin/5 and 2 more.",
                "Processes it left running were stopped.",
            ]
        );
    }

    #[test]
    fn a_deleted_sandbox_is_quiet_and_offers_nothing() {
        let mut value = live_example();
        value["state"] = json!("deleted");
        value["message"] = json!("Deleted on another device. The next run makes a new one.");
        let r = record("s", &value).unwrap();
        assert!(r.ports.is_empty(), "no links once deleted");
        let line = sandbox_line(r.clone());
        assert_eq!(line.lead, "Sandbox deleted");
        assert_eq!(
            line.message.as_deref(),
            Some("Deleted on another device. The next run makes a new one.")
        );
        assert!(
            !line.busy
                && line.stop_run_id.is_none()
                && line.held.is_none()
                && line.background.is_none()
        );
        assert_eq!(line.tone, SandboxTone::Muted);
        let head = sandbox_header(r.clone(), None);
        assert_eq!(head.state, "Sandbox deleted");
        assert!(!head.can_stop && !head.can_delete && head.size.is_none());
        assert_eq!(head.message, line.message);
        // Its runs stay readable.
        assert_eq!(r.runs.len(), 3);
        // Without a message it says what happens next.
        value["message"] = Value::Null;
        let quiet = sandbox_line(record("s", &value).unwrap());
        assert_eq!(
            quiet.message.as_deref(),
            Some("The next run in a sandbox makes a new one.")
        );
    }

    #[test]
    fn a_stopped_sandbox_lists_no_links() {
        for state in ["stopping", "stopped", "deleted"] {
            let mut value = live_example();
            value["state"] = json!(state);
            assert!(record("s", &value).unwrap().ports.is_empty(), "{state}");
        }
        assert_eq!(record("s", &live_example()).unwrap().ports.len(), 2);
        let mut idle = live_example();
        idle["state"] = json!("idle");
        assert_eq!(record("s", &idle).unwrap().ports.len(), 2);
    }

    #[test]
    fn the_first_page_reads_the_end_and_an_older_host_needs_a_second_read() {
        // fromEnd answered: it starts where the end does.
        let page = sandbox_output_page(json!({ "runId": "r", "data": "x", "offset": 48000, "nextOffset": 48211, "total": 48211 }).to_string(), "r".into(), 0).unwrap();
        assert_eq!(sandbox_output_end_offset(page, 65536), None);
        // An older host read from 0 and there is more: read the last page.
        let page = sandbox_output_page(
            json!({ "runId": "r", "data": "x", "offset": 0, "nextOffset": 65536, "total": 100000 })
                .to_string(),
            "r".into(),
            0,
        )
        .unwrap();
        assert_eq!(sandbox_output_end_offset(page, 65536), Some(100000 - 65536));
        // All of it in one page.
        let page = sandbox_output_page(
            json!({ "runId": "r", "data": "x", "offset": 0, "nextOffset": 31, "total": 31 })
                .to_string(),
            "r".into(),
            0,
        )
        .unwrap();
        assert_eq!(sandbox_output_end_offset(page, 65536), None);
    }
}
