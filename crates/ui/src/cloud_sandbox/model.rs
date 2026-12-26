//! The words a sandbox is shown with, and the matching every view needs:
//! a transcript call to its run (§10.6), and the Cloud page's grouping of
//! computers, sessions and sandboxes. Pure: no window, no engine.

use std::collections::HashMap;

use halterio_proto::cloud_sandbox::{
    PatchOutcome, RECORD_COMMAND_CHARS, SandboxRunSummary, SandboxView, SessionSandbox,
    SessionSandboxState,
};

/// The Halterio MCP server, as its tools reach the transcript.
pub const SERVER: &str = "halterio";

/// The sandbox tools an agent calls (`crates/mcp/src/cloud_sandbox.rs`).
pub const RUN_TOOL: &str = "sandbox_run";

/// Whether an MCP call is one of the sandbox tools.
pub fn is_sandbox_tool(server: &str, tool: &str) -> bool {
    server == SERVER && tool.starts_with("sandbox_")
}

/// "8 cores, 16 GB", "8 cores", or nothing when the size isn't known yet.
pub fn size_label(cores: Option<u32>, memory_gb: Option<f64>) -> Option<String> {
    match (cores, memory_gb) {
        (Some(cores), Some(memory)) => Some(format!("{} cores, {} GB", cores, trim_number(memory))),
        (Some(cores), None) => Some(cores_label(cores)),
        _ => None,
    }
}

/// "8 cores", "1 core".
pub fn cores_label(cores: u32) -> String {
    if cores == 1 {
        "1 core".into()
    } else {
        format!("{cores} cores")
    }
}

fn trim_number(value: f64) -> String {
    if value.fract().abs() < 0.05 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

/// "Awake 1 h 12 min in total": how long it has run, which is what its
/// provider bills for. `None` before it has.
pub fn awake_total(seconds: f64) -> Option<String> {
    (seconds >= 1.0).then(|| {
        format!(
            "Awake {} in total",
            format_duration((seconds * 1000.0) as u64)
        )
    })
}

/// A run's length: "12 s", "4 min", "1 h 12 min".
pub fn format_duration(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 60 {
        format!("{} s", secs.max(if ms > 0 { 1 } else { 0 }))
    } else if secs < 3600 {
        format!("{} min", secs / 60)
    } else {
        let minutes = (secs % 3600) / 60;
        if minutes == 0 {
            format!("{} h", secs / 3600)
        } else {
            format!("{} h {} min", secs / 3600, minutes)
        }
    }
}

/// `text` cut to `max` characters in the middle, so a command keeps its
/// start and its end: "cargo test --wor…engine".
pub fn middle_truncate(text: &str, max: usize) -> String {
    let single: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = single.chars().collect();
    if chars.len() <= max || max < 5 {
        return single;
    }
    let keep = max - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('\u{2026}');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// A command as the record keeps it: cut at [`RECORD_COMMAND_CHARS`].
pub fn record_command(command: &str) -> String {
    command.chars().take(RECORD_COMMAND_CHARS).collect()
}

// ── Runs ────────────────────────────────────────────────────────────────────

/// How a run ended, or that it hasn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Running,
    /// Exit code 0.
    Passed,
    /// Another exit code.
    Failed(i32),
    TimedOut,
    Stopped,
    /// Ended without a code (the sandbox lost it).
    Ended,
}

impl RunOutcome {
    pub fn of(
        ended_at: Option<i64>,
        exit_code: Option<i32>,
        timed_out: bool,
        stopped: bool,
    ) -> Self {
        if ended_at.is_none() {
            return Self::Running;
        }
        if timed_out {
            return Self::TimedOut;
        }
        if stopped {
            return Self::Stopped;
        }
        match exit_code {
            Some(0) => Self::Passed,
            Some(code) => Self::Failed(code),
            None => Self::Ended,
        }
    }

    pub fn of_summary(run: &SandboxRunSummary) -> Self {
        Self::of(run.ended_at, run.exit_code, run.timed_out, run.stopped)
    }

    /// The short status: "0", "Exit 2", "Timed out", "Stopped", "Ended".
    /// Running has none (a spinner says it).
    pub fn label(self) -> Option<String> {
        match self {
            Self::Running => None,
            Self::Passed => Some("0".into()),
            Self::Failed(code) => Some(format!("Exit {code}")),
            Self::TimedOut => Some("Timed out".into()),
            Self::Stopped => Some("Stopped".into()),
            Self::Ended => Some("Ended".into()),
        }
    }

    /// Words for a screen reader and a tooltip.
    pub fn describe(self) -> String {
        match self {
            Self::Running => "Running".into(),
            Self::Passed => "Finished with exit code 0".into(),
            Self::Failed(code) => format!("Failed with exit code {code}"),
            Self::TimedOut => "Timed out".into(),
            Self::Stopped => "Stopped".into(),
            Self::Ended => "Ended".into(),
        }
    }

    /// Shown in the danger colour.
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failed(_) | Self::TimedOut)
    }
}

/// "2 files changed · applied", "1 file changed · held", or nothing when it
/// changed nothing.
pub fn changes_label(changed_files: u32, patch: Option<PatchOutcome>) -> Option<String> {
    if changed_files == 0 {
        return None;
    }
    let files = if changed_files == 1 {
        "1 file changed".to_string()
    } else {
        format!("{changed_files} files changed")
    };
    Some(match patch {
        Some(PatchOutcome::Applied) => format!("{files} \u{b7} applied"),
        Some(PatchOutcome::Held) => format!("{files} \u{b7} held"),
        Some(PatchOutcome::Skipped) => format!("{files} \u{b7} not brought back"),
        _ => files,
    })
}

/// What a run's card and row say about its changes: [`changes_label`], or
/// "Changes not brought back" for a run of a Read only session that names
/// no files.
pub fn run_changes(
    changed_files: u32,
    patch: Option<PatchOutcome>,
    reason: Option<&str>,
) -> Option<String> {
    changes_label(changed_files, patch).or_else(|| {
        (patch == Some(PatchOutcome::Skipped) && held_reason(reason).is_some())
            .then(|| "Changes not brought back".to_string())
    })
}

/// A run's `heldReason`, trimmed, when it says anything.
pub fn held_reason(reason: Option<&str>) -> Option<&str> {
    reason.map(str::trim).filter(|reason| !reason.is_empty())
}

/// Why a run's changes aren't in the folder, for its detail: the host's
/// words, for a held run or one whose changes weren't brought back.
pub fn kept_back_note(patch: Option<PatchOutcome>, reason: Option<&str>) -> Option<String> {
    match patch {
        Some(PatchOutcome::Held | PatchOutcome::Skipped) => held_reason(reason).map(str::to_owned),
        _ => None,
    }
}

/// "Made executable: run.sh, tools/build", naming at most `max` files.
pub fn executables_note(files: &[String], max: usize) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let shown: Vec<&str> = files.iter().take(max).map(String::as_str).collect();
    let more = files.len().saturating_sub(max);
    let mut text = format!("Made executable: {}", shown.join(", "));
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    Some(text)
}

/// A blocking run that left processes running: they were stopped with it.
pub const LEFTOVERS_NOTE: &str = "Processes it left running were stopped.";

/// A run's length so far (`now_ms` while it runs).
pub fn run_duration(run: &SandboxRunSummary, now_ms: i64) -> u64 {
    run.duration_ms.unwrap_or_else(|| {
        let end = run.ended_at.unwrap_or(now_ms);
        end.saturating_sub(run.started_at).max(0) as u64
    })
}

// ── The line above the composer ────────────────────────────────────────────

/// What leads the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineLead {
    /// Something is under way: the wing spinner.
    Busy,
    /// Awake or asleep: the sandbox glyph.
    Quiet,
    /// It failed: the glyph in the danger colour.
    Failed,
}

/// The sandbox line, in words. `command` shows in monospace between `lead_text`
/// and `trail`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineView {
    pub lead: LineLead,
    pub text: String,
    pub command: Option<String>,
    /// What follows the command: size, time, background runs.
    pub trail: Vec<String>,
    /// The record's message, muted, after the rest.
    pub message: Option<String>,
    /// The run Stop stops, while one is going.
    pub stop_run: Option<String>,
}

/// Most characters of a command the line shows.
pub const LINE_COMMAND_CHARS: usize = 40;

/// Whether `sandbox` is at work: running a command, or a background run is
/// alive.
pub fn is_running(sandbox: &SessionSandbox) -> bool {
    sandbox.is_at_work()
}

/// The session's sandboxes that aren't deleted.
pub fn live_sandboxes(record: &SessionSandbox) -> Vec<&SessionSandbox> {
    record
        .all()
        .filter(|s| s.state != SessionSandboxState::Deleted)
        .collect()
}

/// "Sandbox", or "Sandbox “b”" for one the agent added by name.
pub fn sandbox_label(name: Option<&str>) -> String {
    match name {
        None => "Sandbox".into(),
        Some(name) => format!("Sandbox \u{201c}{name}\u{201d}"),
    }
}

/// The sandbox line for `record` at `now_ms`. A deleted sandbox's line is
/// quiet and has no actions; its record stays a day, with the host's words.
/// With several sandboxes, one line counts them ("3 sandboxes · 2
/// running"); the pane has each one.
pub fn line_view(record: &SessionSandbox, now_ms: i64) -> Option<LineView> {
    let live = live_sandboxes(record);
    if live.len() + record.more_sandboxes as usize > 1 {
        return Some(several_view(record, &live));
    }
    match live.first() {
        // The one left is a named one: its line, as the first's would read.
        Some(only) if !std::ptr::eq(*only, record) => one_line_view(only, now_ms),
        _ => one_line_view(record, now_ms),
    }
}

/// "3 sandboxes · 2 running", for a session with several: those listed
/// (`live`), and those the record only counts.
fn several_view(record: &SessionSandbox, live: &[&SessionSandbox]) -> LineView {
    use SessionSandboxState as S;
    let count = live.len() + record.more_sandboxes as usize;
    let running = live.iter().filter(|s| is_running(s)).count() + record.more_at_work as usize;
    let failed = live.iter().filter(|s| s.state == S::Error).count();
    let under_way = live
        .iter()
        .any(|s| is_transitional(s.state) || is_running(s))
        || record.more_at_work > 0;
    let mut text = format!("{count} sandboxes");
    if running > 0 {
        text.push_str(&format!(" \u{b7} {running} running"));
    } else if live.iter().any(|s| s.state == S::Idle) {
        text.push_str(" \u{b7} ready");
    } else if live.iter().all(|s| s.state == S::Stopped) {
        text.push_str(" \u{b7} stopped");
    }
    LineView {
        lead: if under_way {
            LineLead::Busy
        } else if failed == count {
            LineLead::Failed
        } else {
            LineLead::Quiet
        },
        text,
        command: None,
        trail: (failed > 0 && failed < count)
            .then(|| format!("{failed} couldn\u{2019}t run"))
            .into_iter()
            .collect(),
        message: None,
        stop_run: None,
    }
}

fn one_line_view(record: &SessionSandbox, now_ms: i64) -> Option<LineView> {
    use SessionSandboxState as S;
    let size = record.cores.map(cores_label);
    let message = record
        .message
        .as_ref()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let live_run = record.run.as_ref().filter(|run| run.ended_at.is_none());
    // Background runs besides the one the line names.
    let background = record
        .live_runs
        .saturating_sub(live_run.is_some_and(|run| run.background) as u32);
    let more = (background > 0).then(|| format!("+{background} in background"));
    let view = |lead, text: &str| LineView {
        lead,
        text: text.into(),
        command: None,
        trail: Vec::new(),
        message: message.clone(),
        stop_run: None,
    };
    let mut line = match record.state {
        // The host's words cut short: the pane has them whole.
        S::Deleted => LineView {
            message: message
                .as_deref()
                .map(|m| end_truncate(m, LINE_REASON_CHARS)),
            ..view(LineLead::Quiet, "Sandbox deleted")
        },
        S::Creating => view(LineLead::Busy, "Creating sandbox\u{2026}"),
        S::Starting => view(LineLead::Busy, "Starting sandbox\u{2026}"),
        S::Syncing => view(LineLead::Busy, "Syncing files\u{2026}"),
        S::Stopping => view(LineLead::Busy, "Stopping sandbox\u{2026}"),
        S::Stopped => view(LineLead::Quiet, "Sandbox stopped"),
        S::Error => view(LineLead::Failed, "Sandbox \u{b7} couldn\u{2019}t run"),
        S::Running | S::Idle => match live_run {
            Some(run) => LineView {
                lead: LineLead::Busy,
                text: "Sandbox \u{b7} running".into(),
                command: Some(middle_truncate(&run.command, LINE_COMMAND_CHARS)),
                trail: size
                    .clone()
                    .into_iter()
                    .chain([format_duration(run_duration(run, now_ms))])
                    .collect(),
                // Progress words don't belong next to a run that goes.
                message: None,
                stop_run: Some(run.id.clone()),
            },
            None if record.state == S::Running => LineView {
                lead: LineLead::Busy,
                text: "Sandbox \u{b7} running".into(),
                command: None,
                trail: size.clone().into_iter().collect(),
                message: None,
                stop_run: None,
            },
            None => LineView {
                lead: LineLead::Quiet,
                text: match &size {
                    Some(size) => format!("Sandbox ready \u{b7} {size}"),
                    None => "Sandbox ready".into(),
                },
                command: None,
                trail: Vec::new(),
                message: None,
                stop_run: None,
            },
        },
    };
    line.trail.extend(more);
    Some(line)
}

/// "3 changed files weren’t applied".
pub fn held_line(files: usize) -> String {
    if files == 1 {
        "1 changed file wasn\u{2019}t applied".into()
    } else {
        format!("{files} changed files weren\u{2019}t applied")
    }
}

/// Most characters of a held run's reason the line above the composer
/// shows; the Sandbox pane shows it whole.
pub const LINE_REASON_CHARS: usize = 64;

/// The held changes, as the line above the composer and the pane show them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldView {
    pub files: usize,
    /// Why they weren't applied (the held run's `heldReason`).
    pub reason: Option<String>,
    /// Apply refuses them: only Drop is offered.
    pub safety: bool,
}

/// Held changes of all of the session's sandboxes, for the line above the
/// composer: the files counted together, the reason when one sandbox holds
/// them.
pub fn held_view_all(record: &SessionSandbox) -> Option<HeldView> {
    let held: Vec<HeldView> = record.all().filter_map(held_view).collect();
    match held.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        several => Some(HeldView {
            files: several.iter().map(|h| h.files).sum(),
            reason: None,
            safety: several.iter().all(|h| h.safety),
        }),
    }
}

/// The record's held changes, with the reason its run gives; `None` when
/// there are none.
pub fn held_view(record: &SessionSandbox) -> Option<HeldView> {
    let held = record.held_patch.as_ref().filter(|p| !p.files.is_empty())?;
    let run = record
        .runs
        .iter()
        .chain(record.run.as_ref())
        .find(|run| run.id == held.run_id);
    Some(HeldView {
        files: held.count(),
        reason: run.and_then(|run| held_reason(run.held_reason.as_deref()).map(str::to_owned)),
        safety: run.is_some_and(|run| run.held_for_safety),
    })
}

/// `text` cut at its end to `max` characters, on one line.
pub fn end_truncate(text: &str, max: usize) -> String {
    let single: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max || max < 2 {
        return single;
    }
    let mut out: String = single.chars().take(max - 1).collect();
    out = out.trim_end().to_string();
    out.push('\u{2026}');
    out
}

/// The record's state in a few words, for the pane's header and the Cloud
/// page: "Running", "Ready", "Stopped", …
pub fn state_words(state: SessionSandboxState) -> &'static str {
    use SessionSandboxState as S;
    match state {
        S::Creating => "Creating\u{2026}",
        S::Starting => "Starting\u{2026}",
        S::Syncing => "Syncing files\u{2026}",
        S::Running => "Running",
        S::Idle => "Ready",
        S::Stopping => "Stopping\u{2026}",
        S::Stopped => "Stopped",
        S::Error => "Couldn\u{2019}t run",
        S::Deleted => "Deleted",
    }
}

/// Whether the state is on its way somewhere (a spinner, a quick re-read).
pub fn is_transitional(state: SessionSandboxState) -> bool {
    use SessionSandboxState as S;
    matches!(
        state,
        S::Creating | S::Starting | S::Syncing | S::Stopping | S::Running
    )
}

/// Whether the sandbox is awake (its provider bills for it).
pub fn is_awake(state: SessionSandboxState) -> bool {
    use SessionSandboxState as S;
    matches!(state, S::Running | S::Idle | S::Syncing)
}

// ── The transcript (§10.6) ─────────────────────────────────────────────────

/// One `sandbox_run` call in a message, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCall {
    pub part_id: String,
    pub command: String,
    pub is_error: bool,
}

/// What a command card knows about its call.
#[derive(Debug, Clone, PartialEq)]
pub enum CardRun {
    /// The run it started.
    Run(SandboxRunSummary),
    /// An error with no run: it never started ("Couldn’t run in a sandbox").
    NeverRan,
    /// Nothing to say (the record doesn't keep it any more, or there's no
    /// record): the command alone.
    Unknown,
}

/// Each call of a message (`created_at`, ending before `until` when a later
/// message started) matched to the run it started, from the record's runs
/// (newest first): the run whose command equals the call's (both cut at
/// 500 characters) and that started at or after the message. Several calls
/// of one command in one message take that command's runs in order; when
/// there are fewer runs than calls, calls that failed are the ones that
/// never ran.
pub fn match_calls(
    created_at: i64,
    until: Option<i64>,
    calls: &[RunCall],
    runs: &[SandboxRunSummary],
) -> Vec<(String, CardRun)> {
    let mut by_command: HashMap<String, Vec<usize>> = HashMap::new();
    for (ix, call) in calls.iter().enumerate() {
        by_command
            .entry(record_command(&call.command))
            .or_default()
            .push(ix);
    }
    let mut matched: Vec<Option<CardRun>> = vec![None; calls.len()];
    for (command, call_ixs) in by_command {
        let mut candidates: Vec<&SandboxRunSummary> = runs
            .iter()
            .filter(|run| {
                record_command(&run.command) == command
                    && run.started_at >= created_at
                    && until.is_none_or(|until| run.started_at < until)
            })
            .collect();
        candidates.sort_by_key(|run| run.started_at);
        // Too few runs: the failed calls are the ones that never ran, the
        // earliest first.
        let mut missing = call_ixs.len().saturating_sub(candidates.len());
        let mut runs = candidates.into_iter();
        for ix in call_ixs {
            if missing > 0 && calls[ix].is_error {
                missing -= 1;
                matched[ix] = Some(CardRun::NeverRan);
                continue;
            }
            matched[ix] = Some(match runs.next() {
                Some(run) => CardRun::Run(run.clone()),
                None if calls[ix].is_error => CardRun::NeverRan,
                None => CardRun::Unknown,
            });
        }
    }
    calls
        .iter()
        .zip(matched)
        .map(|(call, card)| (call.part_id.clone(), card.unwrap_or(CardRun::Unknown)))
        .collect()
}

/// The chip label of a sandbox tool (`halterio_proto::view`).
pub fn other_tool_detail(tool: &str, input: Option<&serde_json::Value>) -> String {
    halterio_proto::view::sandbox_tool_detail(tool, input)
}

// ── The Cloud page ──────────────────────────────────────────────────────────

/// What a session is doing, in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionWork {
    /// Working since this many ms.
    Working {
        since_ms: Option<i64>,
    },
    WaitingOnYou,
    Done,
}

impl SessionWork {
    pub fn label(self, now_ms: i64) -> String {
        match self {
            Self::Working {
                since_ms: Some(since),
            } => format!(
                "Working {}",
                format_duration(now_ms.saturating_sub(since).max(0) as u64)
            ),
            Self::Working { since_ms: None } => "Working".into(),
            Self::WaitingOnYou => "Waiting on you".into(),
            Self::Done => "Done".into(),
        }
    }

    fn is_active(self) -> bool {
        !matches!(self, Self::Done)
    }
}

/// A session as the page groups it.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSession {
    pub chat_id: String,
    pub device_id: String,
    pub title: String,
    /// "Claude Code · claude-opus-5-5".
    pub agent: Option<String>,
    pub work: SessionWork,
    /// Its last activity, Unix ms: newest first.
    pub active_at: i64,
    pub record: Option<SessionSandbox>,
}

/// A computer section's head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageComputer {
    /// A Cloud computer: its `CloudComputers` id, and its engine's device id
    /// once it has one.
    Cloud {
        id: String,
        device_id: Option<String>,
    },
    /// This computer, or another of the person's own.
    Own { device_id: String, this: bool },
}

/// One sandbox row: the sandbox's record (without `others`) and the edge's
/// view, whichever are known.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSandbox {
    pub record: Option<SessionSandbox>,
    pub edge: Option<SandboxView>,
}

impl PageSandbox {
    /// Its name, for one the session added beside its first.
    pub fn name(&self) -> Option<&str> {
        self.record
            .as_ref()
            .and_then(|r| r.name.as_deref())
            .or_else(|| self.edge.as_ref()?.name.as_deref())
    }

    /// The edge's id, which the account-wide calls take.
    pub fn edge_id(&self) -> Option<&str> {
        self.edge
            .as_ref()
            .map(|view| view.id.as_str())
            .or_else(|| self.record.as_ref()?.sandbox_id.as_deref())
    }

    /// The state as people read it. The edge knows best whether the machine
    /// is awake (it answers while the host sleeps); the record, what runs.
    pub fn state(&self) -> SessionSandboxState {
        let from_edge = self
            .edge
            .as_ref()
            .map(|view| SessionSandboxState::from_edge(&view.state));
        match (from_edge, self.record.as_ref().map(|r| r.state)) {
            (Some(SessionSandboxState::Idle), Some(record))
                if matches!(
                    record,
                    SessionSandboxState::Running | SessionSandboxState::Syncing
                ) =>
            {
                record
            }
            (Some(edge), _) => edge,
            (None, Some(record)) => record,
            (None, None) => SessionSandboxState::Error,
        }
    }

    /// The command going now, if any.
    pub fn running(&self) -> Option<String> {
        if let Some(run) = self
            .record
            .as_ref()
            .and_then(|r| r.run.as_ref())
            .filter(|run| run.ended_at.is_none())
        {
            return Some(run.command.clone());
        }
        self.edge
            .as_ref()
            .and_then(|view| view.run.as_ref())
            .filter(|run| run.ended_at.is_none())
            .map(|run| run.command.clone())
    }

    pub fn size(&self) -> Option<String> {
        if let Some(view) = &self.edge
            && view.size.vcpu > 0
        {
            return Some(view.size.label());
        }
        let record = self.record.as_ref()?;
        size_label(record.cores, record.memory_gb)
    }

    pub fn seconds(&self) -> f64 {
        let edge = self.edge.as_ref().map_or(0.0, |view| view.seconds);
        let record = self.record.as_ref().map_or(0.0, |r| r.seconds);
        edge.max(record)
    }

    pub fn error(&self) -> Option<String> {
        if self.state() != SessionSandboxState::Error {
            return None;
        }
        self.edge
            .as_ref()
            .and_then(|view| view.error.clone())
            .or_else(|| self.record.as_ref()?.message.clone())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageRow {
    pub session: PageSession,
    /// The session's first sandbox.
    pub sandbox: Option<PageSandbox>,
    /// The ones it added by name, oldest first.
    pub more: Vec<PageSandbox>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageSection {
    pub computer: PageComputer,
    pub name: String,
    pub rows: Vec<PageRow>,
}

/// The whole page: a section per Cloud computer (always), one per own
/// computer whose sessions have sandboxes, then sandboxes this app can't
/// match to a session it sees.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageModel {
    pub sections: Vec<PageSection>,
    pub others: Vec<SandboxView>,
}

/// What the page is built from.
pub struct PageInput<'a> {
    /// Cloud computers: `(CloudComputers id, device id, name)`, in order.
    pub cloud_computers: Vec<(String, Option<String>, String)>,
    /// The person's own computers with sessions: `(device id, name, this)`.
    pub own_computers: Vec<(String, String, bool)>,
    pub sessions: Vec<PageSession>,
    pub edge: &'a [SandboxView],
}

/// Group computers → sessions → sandbox, newest activity first; sandboxes
/// whose session isn't among `sessions` go last, so nothing that is
/// billed for is hidden.
pub fn group_page(input: PageInput<'_>) -> PageModel {
    let mut used_edge = vec![false; input.edge.len()];
    // A session's sandboxes: each of its record's (deleted ones left out)
    // with the edge's view of it, then views of the session's the record
    // doesn't know yet. The first one apart, the named ones in order.
    let sandboxes_of =
        |session: &PageSession, used: &mut Vec<bool>| -> (Option<PageSandbox>, Vec<PageSandbox>) {
            let mut found: Vec<PageSandbox> = Vec::new();
            let records = session
                .record
                .iter()
                .flat_map(|r| r.all())
                .filter(|r| r.state != SessionSandboxState::Deleted);
            for record in records {
                let ix = input.edge.iter().enumerate().position(|(ix, view)| {
                    !used[ix]
                        && (record.sandbox_id.as_deref() == Some(view.id.as_str())
                            || (view.session_id == session.chat_id
                                && view.host_device_id == session.device_id
                                && view.name == record.name))
                });
                if let Some(ix) = ix {
                    used[ix] = true;
                }
                found.push(PageSandbox {
                    record: Some(SessionSandbox {
                        others: Vec::new(),
                        ..record.clone()
                    }),
                    edge: ix.map(|ix| input.edge[ix].clone()),
                });
            }
            for (ix, view) in input.edge.iter().enumerate() {
                if !used[ix]
                    && view.session_id == session.chat_id
                    && view.host_device_id == session.device_id
                    && view.state != "deleting"
                {
                    used[ix] = true;
                    found.push(PageSandbox {
                        record: None,
                        edge: Some(view.clone()),
                    });
                }
            }
            let first = found
                .iter()
                .position(|s| s.name().is_none())
                .map(|ix| found.remove(ix));
            (first, found)
        };
    let rows_of = |device: &str, cloud: bool, used: &mut Vec<bool>| -> Vec<PageRow> {
        let mut rows: Vec<PageRow> = input
            .sessions
            .iter()
            .filter(|session| session.device_id == device)
            .filter_map(|session| {
                let (sandbox, more) = sandboxes_of(session, used);
                let keep =
                    sandbox.is_some() || !more.is_empty() || (cloud && session.work.is_active());
                keep.then(|| PageRow {
                    session: session.clone(),
                    sandbox,
                    more,
                })
            })
            .collect();
        rows.sort_by(|a, b| {
            b.session
                .active_at
                .cmp(&a.session.active_at)
                .then_with(|| a.session.chat_id.cmp(&b.session.chat_id))
        });
        rows
    };
    let mut sections = Vec::new();
    for (id, device_id, name) in &input.cloud_computers {
        let rows = device_id
            .as_deref()
            .map(|device| rows_of(device, true, &mut used_edge))
            .unwrap_or_default();
        sections.push(PageSection {
            computer: PageComputer::Cloud {
                id: id.clone(),
                device_id: device_id.clone(),
            },
            name: name.clone(),
            rows,
        });
    }
    // This computer first, then the others by name.
    let mut own = input.own_computers.clone();
    own.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    for (device_id, name, this) in own {
        let rows = rows_of(&device_id, false, &mut used_edge);
        if rows.is_empty() {
            continue;
        }
        sections.push(PageSection {
            computer: PageComputer::Own { device_id, this },
            name,
            rows,
        });
    }
    let mut others: Vec<SandboxView> = input
        .edge
        .iter()
        .zip(&used_edge)
        .filter(|(view, used)| !**used && view.state != "deleting")
        .map(|(view, _)| view.clone())
        .collect();
    others.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    PageModel { sections, others }
}

/// "Fix CI on MacBook", from what the edge knows of a sandbox's session;
/// "Fix CI · tests on MacBook" for one the session added by name.
pub fn other_title(view: &SandboxView) -> String {
    let session = view
        .session_title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("A session");
    let title = match view.name.as_deref() {
        Some(name) => format!("{session} \u{b7} {name}"),
        None => session.to_string(),
    };
    match view.host_name.as_deref().filter(|h| !h.trim().is_empty()) {
        Some(host) => format!("{title} on {host}"),
        None => title,
    }
}

/// Whether anything on the page is on its way somewhere: the page re-reads
/// quickly then.
pub fn page_settling(edge: &[SandboxView]) -> bool {
    edge.iter().any(|view| {
        matches!(
            view.state.as_str(),
            "provisioning" | "starting" | "stopping" | "deleting"
        ) || view.run.as_ref().is_some_and(|run| run.ended_at.is_none())
    })
}

/// "3 of 4 sandboxes running", at an edge with a limit of its own; where it
/// has none (an older background service leaves the setting out), how many
/// machines run.
pub fn running_summary(running: u32, limit: u32) -> String {
    if halterio_proto::cloud_use::older_limit(limit).is_none() {
        return crate::cloud_use::running_text(running);
    }
    let noun = if limit == 1 { "sandbox" } else { "sandboxes" };
    format!("{running} of {limit} {noun} running")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, command: &str, started: i64) -> SandboxRunSummary {
        SandboxRunSummary {
            id: id.into(),
            command: command.into(),
            started_at: started,
            ..Default::default()
        }
    }

    fn call(part: &str, command: &str, is_error: bool) -> RunCall {
        RunCall {
            part_id: part.into(),
            command: command.into(),
            is_error,
        }
    }

    fn ids(matched: &[(String, CardRun)]) -> Vec<(String, String)> {
        matched
            .iter()
            .map(|(part, card)| {
                (
                    part.clone(),
                    match card {
                        CardRun::Run(run) => run.id.clone(),
                        CardRun::NeverRan => "never".into(),
                        CardRun::Unknown => "?".into(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn a_call_takes_the_run_of_its_command_after_its_message() {
        // Newest first, as the record keeps them.
        let runs = vec![
            run("r-3", "cargo test", 300),
            run("r-2", "npm run dev", 200),
            run("r-1", "cargo test", 50),
        ];
        let matched = match_calls(100, None, &[call("p1", "cargo test", false)], &runs);
        assert_eq!(ids(&matched), vec![("p1".into(), "r-3".into())]);
        // A run from before the message is never it.
        let matched = match_calls(400, None, &[call("p1", "cargo test", false)], &runs);
        assert_eq!(ids(&matched), vec![("p1".into(), "?".into())]);
    }

    #[test]
    fn two_identical_commands_in_one_message_match_in_order() {
        let runs = vec![
            run("r-b", "cargo test", 220),
            run("r-x", "make", 210),
            run("r-a", "cargo test", 150),
        ];
        let calls = [
            call("p1", "cargo test", false),
            call("p2", "make", false),
            call("p3", "cargo test", false),
        ];
        let matched = match_calls(100, None, &calls, &runs);
        assert_eq!(
            ids(&matched),
            vec![
                ("p1".into(), "r-a".into()),
                ("p2".into(), "r-x".into()),
                ("p3".into(), "r-b".into()),
            ]
        );
    }

    #[test]
    fn a_later_message_keeps_its_own_runs() {
        let runs = vec![run("r-2", "cargo test", 500), run("r-1", "cargo test", 150)];
        let first = match_calls(100, Some(400), &[call("p1", "cargo test", false)], &runs);
        assert_eq!(ids(&first), vec![("p1".into(), "r-1".into())]);
        let second = match_calls(400, None, &[call("p2", "cargo test", false)], &runs);
        assert_eq!(ids(&second), vec![("p2".into(), "r-2".into())]);
    }

    #[test]
    fn a_failed_call_with_no_run_never_ran() {
        let runs = vec![run("r-1", "cargo test", 150)];
        let calls = [
            call("p1", "cargo test", true),
            call("p2", "cargo test", false),
        ];
        let matched = match_calls(100, None, &calls, &runs);
        assert_eq!(
            ids(&matched),
            vec![("p1".into(), "never".into()), ("p2".into(), "r-1".into())]
        );
        let none = match_calls(100, None, &[call("p1", "make gpu", true)], &[]);
        assert_eq!(ids(&none), vec![("p1".into(), "never".into())]);
        // A failed call whose run is there ran (a timeout reports an error).
        let ran = match_calls(100, None, &[call("p1", "cargo test", true)], &runs);
        assert_eq!(ids(&ran), vec![("p1".into(), "r-1".into())]);
    }

    #[test]
    fn long_commands_compare_as_the_record_cuts_them() {
        let long = "x".repeat(700);
        let runs = vec![run("r-1", &long[..500], 150)];
        let matched = match_calls(100, None, &[call("p1", &long, false)], &runs);
        assert_eq!(ids(&matched), vec![("p1".into(), "r-1".into())]);
    }

    #[test]
    fn states_read_as_the_contract_says() {
        let record = |state| SessionSandbox {
            session_id: "c".into(),
            state,
            cores: Some(8),
            memory_gb: Some(16.0),
            ..Default::default()
        };
        let text = |state| line_view(&record(state), 0).map(|line| line.text);
        assert_eq!(
            text(SessionSandboxState::Creating).unwrap(),
            "Creating sandbox…"
        );
        assert_eq!(
            text(SessionSandboxState::Starting).unwrap(),
            "Starting sandbox…"
        );
        assert_eq!(
            text(SessionSandboxState::Syncing).unwrap(),
            "Syncing files…"
        );
        assert_eq!(
            text(SessionSandboxState::Idle).unwrap(),
            "Sandbox ready · 8 cores"
        );
        assert_eq!(
            text(SessionSandboxState::Stopped).unwrap(),
            "Sandbox stopped"
        );
        assert_eq!(
            text(SessionSandboxState::Error).unwrap(),
            "Sandbox · couldn’t run"
        );
        assert_eq!(
            text(SessionSandboxState::Deleted).unwrap(),
            "Sandbox deleted"
        );
        assert_eq!(state_words(SessionSandboxState::Idle), "Ready");
        assert_eq!(state_words(SessionSandboxState::Error), "Couldn’t run");
    }

    #[test]
    fn a_deleted_sandbox_reads_quietly_with_the_hosts_words() {
        let record = SessionSandbox {
            session_id: "c".into(),
            state: SessionSandboxState::Deleted,
            message: Some("The sandbox was deleted. The next run makes a new one.".into()),
            ..Default::default()
        };
        let line = line_view(&record, 0).unwrap();
        assert_eq!(line.lead, LineLead::Quiet);
        assert_eq!(line.text, "Sandbox deleted");
        assert_eq!(
            line.message.as_deref(),
            Some("The sandbox was deleted. The next run makes a new one.")
        );
        let mut long = record.clone();
        long.message = Some("The sandbox was deleted (on another device, at your cloud provider, or after it had been stopped for long). The next run makes a new one.".into());
        let message = line_view(&long, 0).unwrap().message.unwrap();
        assert!(message.ends_with('…') && message.chars().count() <= LINE_REASON_CHARS);
        assert_eq!(line.stop_run, None);
        assert!(!is_awake(record.state) && !is_transitional(record.state));
    }

    #[test]
    fn held_changes_carry_their_runs_reason_and_safety() {
        use halterio_proto::cloud_sandbox::{ChangedFile, FileChange, HeldPatch};
        let file = |path: &str| ChangedFile {
            path: path.into(),
            change: FileChange::Modified,
            binary: false,
        };
        let mut record = SessionSandbox {
            session_id: "c".into(),
            held_patch: Some(HeldPatch {
                run_id: "r-2".into(),
                files: vec![file("a"), file("b")],
                at: 1,
                ..Default::default()
            }),
            runs: vec![
                run("r-3", "make", 30),
                SandboxRunSummary {
                    held_reason: Some("  Held for safety: a is a symbolic link.  ".into()),
                    held_for_safety: true,
                    patch: Some(PatchOutcome::Held),
                    ..run("r-2", "make build", 20)
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            held_view(&record),
            Some(HeldView {
                files: 2,
                reason: Some("Held for safety: a is a symbolic link.".into()),
                safety: true,
            })
        );
        // An older host names no reason and no safety: Apply stays.
        record.runs[1].held_reason = None;
        record.runs[1].held_for_safety = false;
        let view = held_view(&record).unwrap();
        assert_eq!((view.reason, view.safety), (None, false));
        // No files: nothing held.
        record.held_patch.as_mut().unwrap().files.clear();
        assert_eq!(held_view(&record), None);
        assert_eq!(
            end_truncate(
                "The folder changed while it ran, so its changes are kept.",
                20
            ),
            "The folder changed…"
        );
        assert_eq!(end_truncate("short", 20), "short");
    }

    #[test]
    fn a_read_only_run_says_its_changes_werent_brought_back() {
        let reason = "This session is Read only, so the run’s changes stayed in the sandbox.";
        assert_eq!(
            run_changes(0, Some(PatchOutcome::Skipped), Some(reason)).as_deref(),
            Some("Changes not brought back")
        );
        // A background run says nothing it doesn't know.
        assert_eq!(run_changes(0, Some(PatchOutcome::Skipped), None), None);
        assert_eq!(
            run_changes(2, Some(PatchOutcome::Skipped), Some(reason)).as_deref(),
            Some("2 files changed · not brought back")
        );
        assert_eq!(
            kept_back_note(Some(PatchOutcome::Skipped), Some(reason)).as_deref(),
            Some(reason)
        );
        assert_eq!(
            kept_back_note(Some(PatchOutcome::Applied), Some(reason)),
            None
        );
        assert_eq!(
            executables_note(&["a.sh".into(), "b.sh".into(), "c".into()], 2).as_deref(),
            Some("Made executable: a.sh, b.sh and 1 more")
        );
        assert_eq!(executables_note(&[], 2), None);
    }

    #[test]
    fn a_running_line_names_the_command_its_size_and_time() {
        let record = SessionSandbox {
            session_id: "c".into(),
            state: SessionSandboxState::Running,
            cores: Some(8),
            run: Some(run("r-1", "cargo test --workspace", 0)),
            live_runs: 2,
            message: Some("Sending files".into()),
            ..Default::default()
        };
        let line = line_view(&record, 4 * 60_000 + 5_000).unwrap();
        assert_eq!(line.text, "Sandbox · running");
        assert_eq!(line.command.as_deref(), Some("cargo test --workspace"));
        assert_eq!(line.trail, vec!["8 cores", "4 min", "+2 in background"]);
        assert_eq!(line.stop_run.as_deref(), Some("r-1"));
        assert_eq!(line.message, None);
        // A background run the line names isn't counted again.
        let mut background = record.clone();
        background.run.as_mut().unwrap().background = true;
        let line = line_view(&background, 1_000).unwrap();
        assert_eq!(
            line.trail.last().map(String::as_str),
            Some("+1 in background")
        );
    }

    fn named(name: &str, state: SessionSandboxState) -> SessionSandbox {
        SessionSandbox {
            session_id: "c".into(),
            name: Some(name.into()),
            sandbox_id: Some(format!("sb-{name}")),
            state,
            ..Default::default()
        }
    }

    #[test]
    fn several_sandboxes_read_as_one_line_that_counts_them() {
        let mut record = SessionSandbox {
            session_id: "c".into(),
            sandbox_id: Some("sb-1".into()),
            state: SessionSandboxState::Running,
            cores: Some(8),
            run: Some(run("r-1", "cargo test", 0)),
            ..Default::default()
        };
        // One sandbox: the line as it always read.
        assert_eq!(line_view(&record, 1_000).unwrap().text, "Sandbox · running");
        record.others = vec![
            named("tests-2", SessionSandboxState::Running),
            named("arm", SessionSandboxState::Stopped),
            named("old", SessionSandboxState::Deleted),
        ];
        let line = line_view(&record, 1_000).unwrap();
        // A deleted one isn't counted.
        assert_eq!(line.text, "3 sandboxes · 2 running");
        assert_eq!(line.lead, LineLead::Busy);
        assert_eq!((line.command, line.stop_run), (None, None));

        record.state = SessionSandboxState::Idle;
        record.run = None;
        record.others[0].state = SessionSandboxState::Error;
        let line = line_view(&record, 1_000).unwrap();
        assert_eq!(line.text, "3 sandboxes · ready");
        assert_eq!(line.trail, vec!["1 couldn’t run"]);
        assert_eq!(line.lead, LineLead::Quiet);

        record.state = SessionSandboxState::Stopped;
        record.others[0].state = SessionSandboxState::Stopped;
        assert_eq!(
            line_view(&record, 1_000).unwrap().text,
            "3 sandboxes · stopped"
        );

        // Those the record only counts are counted.
        record.more_sandboxes = 40;
        assert_eq!(
            line_view(&record, 1_000).unwrap().text,
            "43 sandboxes · stopped"
        );
        record.more_at_work = 6;
        let line = line_view(&record, 1_000).unwrap();
        assert_eq!(line.text, "43 sandboxes · 6 running");
        assert_eq!(line.lead, LineLead::Busy);
        (record.more_sandboxes, record.more_at_work) = (0, 0);

        // Only a named one left: its own line.
        record.state = SessionSandboxState::Deleted;
        record.others = vec![SessionSandbox {
            cores: Some(4),
            ..named("arm", SessionSandboxState::Idle)
        }];
        assert_eq!(
            line_view(&record, 1_000).unwrap().text,
            "Sandbox ready · 4 cores"
        );
    }

    #[test]
    fn held_changes_of_several_sandboxes_count_together() {
        use halterio_proto::cloud_sandbox::{ChangedFile, FileChange, HeldPatch};
        let held = |run_id: &str, files: usize| HeldPatch {
            run_id: run_id.into(),
            files: (0..files)
                .map(|i| ChangedFile {
                    path: format!("f{i}"),
                    change: FileChange::Modified,
                    binary: false,
                })
                .collect(),
            at: 1,
            ..Default::default()
        };
        let mut record = SessionSandbox {
            held_patch: Some(held("r-1", 2)),
            runs: vec![SandboxRunSummary {
                held_reason: Some("The folder changed while it ran.".into()),
                ..run("r-1", "make", 0)
            }],
            ..Default::default()
        };
        let one = held_view_all(&record).unwrap();
        assert_eq!(one.files, 2);
        assert!(one.reason.is_some());
        record.others = vec![SessionSandbox {
            held_patch: Some(held("r-2", 1)),
            ..named("b", SessionSandboxState::Idle)
        }];
        let both = held_view_all(&record).unwrap();
        assert_eq!((both.files, both.reason), (3, None));
    }

    #[test]
    fn a_named_sandbox_says_its_name_on_the_page() {
        assert_eq!(sandbox_label(None), "Sandbox");
        assert_eq!(sandbox_label(Some("arm")), "Sandbox “arm”");
        let view = SandboxView {
            session_title: Some("Fix CI".into()),
            name: Some("arm".into()),
            host_name: Some("Studio".into()),
            ..Default::default()
        };
        assert_eq!(other_title(&view), "Fix CI · arm on Studio");
        let record = SessionSandbox {
            session_id: "c1".into(),
            sandbox_id: Some("sb-1".into()),
            host_device_id: "cc".into(),
            state: SessionSandboxState::Idle,
            others: vec![named("shard-2", SessionSandboxState::Running)],
            ..Default::default()
        };
        let mut shard = view.clone();
        shard.id = "sb-shard-2".into();
        shard.session_id = "c1".into();
        shard.host_device_id = "cc".into();
        shard.name = Some("shard-2".into());
        shard.state = "ready".into();
        // The edge knows a third the record doesn't yet: it shows too.
        let mut third = shard.clone();
        third.id = "sb-x".into();
        third.name = Some("x".into());
        let edge = vec![view_of("sb-1", "c1", "cc"), shard, third];
        let model = group_page(PageInput {
            cloud_computers: vec![("cc-id".into(), Some("cc".into()), "Cloud computer".into())],
            own_computers: Vec::new(),
            sessions: vec![PageSession {
                record: Some(record),
                ..session("c1", "cc", SessionWork::Done, 1)
            }],
            edge: &edge,
        });
        let row = &model.sections[0].rows[0];
        assert_eq!(row.sandbox.as_ref().unwrap().edge_id(), Some("sb-1"));
        assert_eq!(row.sandbox.as_ref().unwrap().name(), None);
        let names: Vec<_> = row.more.iter().map(|s| s.name()).collect();
        assert_eq!(names, [Some("shard-2"), Some("x")]);
        assert_eq!(row.more[0].edge_id(), Some("sb-shard-2"));
        assert_eq!(row.more[0].state(), SessionSandboxState::Running);
        assert!(model.others.is_empty());
    }

    fn view_of(id: &str, session: &str, host: &str) -> SandboxView {
        SandboxView {
            id: id.into(),
            session_id: session.into(),
            host_device_id: host.into(),
            state: "ready".into(),
            ..Default::default()
        }
    }

    #[test]
    fn durations_and_sizes_read_plainly() {
        assert_eq!(
            awake_total(5400.0).as_deref(),
            Some("Awake 1 h 30 min in total")
        );
        assert_eq!(awake_total(0.0), None);
        assert_eq!(format_duration(500), "1 s");
        assert_eq!(format_duration(38_000), "38 s");
        assert_eq!(format_duration(4 * 60_000 + 30_000), "4 min");
        assert_eq!(format_duration(72 * 60_000), "1 h 12 min");
        assert_eq!(format_duration(2 * 3_600_000), "2 h");
        assert_eq!(
            size_label(Some(8), Some(16.0)).as_deref(),
            Some("8 cores, 16 GB")
        );
        assert_eq!(size_label(Some(1), None).as_deref(), Some("1 core"));
        assert_eq!(size_label(None, Some(8.0)), None);
        assert_eq!(
            middle_truncate("cargo test --workspace", 40),
            "cargo test --workspace"
        );
        assert_eq!(middle_truncate("abcdefghij", 7), "abc…hij");
        assert_eq!(middle_truncate("a\n  b", 10), "a b");
    }

    #[test]
    fn outcomes_and_changes_read_plainly() {
        let ended = |exit: Option<i32>, timed_out: bool, stopped: bool| {
            RunOutcome::of(Some(1), exit, timed_out, stopped)
        };
        assert_eq!(
            RunOutcome::of(None, None, false, false),
            RunOutcome::Running
        );
        assert_eq!(ended(Some(0), false, false).label().as_deref(), Some("0"));
        assert_eq!(
            ended(Some(101), false, false).label().as_deref(),
            Some("Exit 101")
        );
        assert_eq!(ended(None, true, false), RunOutcome::TimedOut);
        assert_eq!(ended(None, false, true).label().as_deref(), Some("Stopped"));
        assert!(ended(Some(2), false, false).is_failure());
        assert!(!ended(None, false, true).is_failure());
        assert_eq!(changes_label(0, Some(PatchOutcome::None)), None);
        assert_eq!(
            changes_label(2, Some(PatchOutcome::Applied)).as_deref(),
            Some("2 files changed · applied")
        );
        assert_eq!(
            changes_label(1, Some(PatchOutcome::Held)).as_deref(),
            Some("1 file changed · held")
        );
        assert_eq!(held_line(3), "3 changed files weren’t applied");
        assert_eq!(held_line(1), "1 changed file wasn’t applied");
    }

    #[test]
    fn other_sandbox_tools_get_readable_labels() {
        let input = serde_json::json!({"port": 3000});
        assert_eq!(
            other_tool_detail("sandbox_expose", Some(&input)),
            "expose port 3000"
        );
        assert_eq!(other_tool_detail("sandbox_status", None), "status");
        let release = serde_json::json!({"delete": true});
        assert_eq!(
            other_tool_detail("sandbox_release", Some(&release)),
            "delete"
        );
        assert_eq!(other_tool_detail("sandbox_release", None), "stop");
        let stop = serde_json::json!({"run": "r-1a2b"});
        assert_eq!(
            other_tool_detail("sandbox_stop_run", Some(&stop)),
            "stop run r-1a2b"
        );
        assert_eq!(
            other_tool_detail("sandbox_output", Some(&stop)),
            "output of r-1a2b"
        );
        assert!(is_sandbox_tool("halterio", "sandbox_run"));
        assert!(!is_sandbox_tool("other", "sandbox_run"));
    }

    fn session(chat: &str, device: &str, work: SessionWork, at: i64) -> PageSession {
        PageSession {
            chat_id: chat.into(),
            device_id: device.into(),
            title: chat.into(),
            agent: None,
            work,
            active_at: at,
            record: None,
        }
    }

    fn view(id: &str, session: &str, host: &str) -> SandboxView {
        SandboxView {
            id: id.into(),
            session_id: session.into(),
            host_device_id: host.into(),
            state: "ready".into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_page_groups_computers_sessions_and_sandboxes_orphans_last() {
        let working = SessionWork::Working { since_ms: None };
        let mut with_record = session("c-sandbox", "dev-cc-1", SessionWork::Done, 10);
        with_record.record = Some(SessionSandbox {
            session_id: "c-sandbox".into(),
            sandbox_id: Some("sb-1".into()),
            host_device_id: "dev-cc-1".into(),
            ..Default::default()
        });
        let mut local = session("c-local", "mac", SessionWork::Done, 5);
        local.record = Some(SessionSandbox {
            session_id: "c-local".into(),
            host_device_id: "mac".into(),
            ..Default::default()
        });
        let edge = vec![
            view("sb-1", "c-sandbox", "dev-cc-1"),
            view("sb-9", "gone", "dev-elsewhere"),
        ];
        let model = group_page(PageInput {
            cloud_computers: vec![
                (
                    "cc-1".into(),
                    Some("dev-cc-1".into()),
                    "Cloud computer".into(),
                ),
                (
                    "cc-2".into(),
                    Some("dev-cc-2".into()),
                    "Cloud computer 2".into(),
                ),
            ],
            own_computers: vec![
                ("studio".into(), "Studio".into(), false),
                ("mac".into(), "This Mac".into(), true),
            ],
            sessions: vec![
                session("c-old", "dev-cc-1", working, 1),
                with_record,
                session("c-done", "dev-cc-1", SessionWork::Done, 50),
                session("c-wait", "dev-cc-1", SessionWork::WaitingOnYou, 20),
                local,
                session("c-studio", "studio", working, 99),
            ],
            edge: &edge,
        });
        let names: Vec<&str> = model.sections.iter().map(|s| s.name.as_str()).collect();
        // Both Cloud computers (the second with nothing running), then this
        // computer for its sandbox; Studio has none, so no section.
        assert_eq!(
            names,
            vec!["Cloud computer", "Cloud computer 2", "This Mac"]
        );
        let first: Vec<&str> = model.sections[0]
            .rows
            .iter()
            .map(|row| row.session.chat_id.as_str())
            .collect();
        // Newest first; the done one without a sandbox isn't listed.
        assert_eq!(first, vec!["c-wait", "c-sandbox", "c-old"]);
        let sandbox = model.sections[0].rows[1].sandbox.as_ref().unwrap();
        assert_eq!(sandbox.edge_id(), Some("sb-1"));
        assert!(model.sections[1].rows.is_empty());
        assert_eq!(model.sections[2].rows[0].session.chat_id, "c-local");
        assert_eq!(
            model
                .others
                .iter()
                .map(|v| v.id.as_str())
                .collect::<Vec<_>>(),
            vec!["sb-9"]
        );
    }

    #[test]
    fn the_edge_says_whether_it_is_awake_and_the_record_what_runs() {
        let mut record = SessionSandbox {
            state: SessionSandboxState::Running,
            ..Default::default()
        };
        record.run = Some(run("r-1", "cargo build", 1));
        let mut edge = view("sb-1", "c", "h");
        let both = PageSandbox {
            record: Some(record.clone()),
            edge: Some(edge.clone()),
        };
        assert_eq!(both.state(), SessionSandboxState::Running);
        assert_eq!(both.running().as_deref(), Some("cargo build"));
        edge.state = "stopped".into();
        let asleep = PageSandbox {
            record: Some(record),
            edge: Some(edge),
        };
        assert_eq!(asleep.state(), SessionSandboxState::Stopped);
        assert_eq!(running_summary(3, 4), "3 of 4 sandboxes running");
        assert_eq!(running_summary(0, 1), "0 of 1 sandbox running");
        assert_eq!(running_summary(3, 1000), "3 machines running");
    }
}
