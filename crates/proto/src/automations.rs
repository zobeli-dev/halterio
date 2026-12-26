//! Automations: agent runs that start without a person typing
//! (docs/design/automations.md). The definitions and run records are owned
//! by the device that runs them and never synced; these are the wire shapes
//! the engine, the app, the CLI and the MCP server share.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{HarnessId, ReasoningLevel, SandboxLevel};

/// The editor's minimum interval between schedule firings. Agents may still
/// set one-off times (`allowSelfReschedule`).
pub const MIN_SCHEDULE_INTERVAL_MINUTES: i64 = 5;
/// Size cap of an automation's `MEMORY.md`.
pub const MAX_MEMORY_BYTES: usize = 16 * 1024;
/// Size cap of the `summary` an agent reports.
pub const MAX_SUMMARY_BYTES: usize = 2 * 1024;
pub const MAX_NAME_CHARS: usize = 80;
pub const MAX_PROMPT_BYTES: usize = 32 * 1024;
/// Size cap of a stop condition (`stopWhen`).
pub const MAX_STOP_WHEN_CHARS: usize = 500;
/// The prefix a `comment_command` PR comment starts with unless set.
pub const DEFAULT_COMMAND_PREFIX: &str = "/halterio";
/// Who may trigger a PR run unless the person removes the filter (§5).
pub const TRUSTED_AUTHOR_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

// ---- definitions ---------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    /// `aut_…`; empty in a create request.
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The space (project) on this device the runs work in.
    pub project_id: String,
    /// Any trigger fires the automation (OR).
    #[serde(default)]
    pub triggers: Vec<Trigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight: Option<Preflight>,
    pub action: Action,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub delivery: Delivery,
    /// Keep `MEMORY.md` notes across runs (§4.9).
    #[serde(default)]
    pub memory: bool,
    /// A run may move this automation's next run time, and nothing else.
    #[serde(default)]
    pub allow_self_reschedule: bool,
    /// A run started by a pull request event may post one review on that
    /// pull request with Halterio's `post_pull_request_review` (review F2-2:
    /// a held run has no GitHub login of its own). The review templates set
    /// it; an agent's proposal never changes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pr_review: bool,
    /// The repo prompt file this automation was imported from
    /// (`.halterio/automations/<slug>.md`, relative to the project). Its body
    /// is the prompt, read again at every run; `action.prompt` is the
    /// fallback when the file is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_file: Option<String>,
    /// MCP servers the runs can use (Slack, Linear, …), started for the
    /// agent by the Halterio MCP server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<AutomationTool>,
    /// A plain-language stop condition (IM10): after each settled run a
    /// model reads the run's report, and when this is met the automation
    /// turns itself off ([`AutomationView::stopped`] says why).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_when: Option<String>,
    /// An agent's watcher (DAN-111): it messages the chat that set it once,
    /// the first time a trigger fires, and then removes itself. Agents start
    /// one with the `watch` tool, without the approval other automations
    /// need, so it is held to [`Watcher`]'s limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher: Option<Watcher>,
    #[serde(default = "epoch")]
    pub created_at: DateTime<Utc>,
    #[serde(default = "epoch")]
    pub updated_at: DateTime<Utc>,
}

/// What makes an automation a watcher (DAN-111). Only the engine sets it
/// (`Automations::watch`): it messages its own chat, has no tools,
/// preflight, memory or stop condition, and goes away after one firing or
/// at `expires_at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Watcher {
    /// Finishes "Waiting on …" in the chat ("CI on PR #314").
    pub on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Removed unfired after this.
    pub expires_at: DateTime<Utc>,
}

/// Watchers one chat may have at once.
pub const MAX_WATCHERS_PER_CHAT: usize = 5;
/// How long a watcher waits unless the agent asks for less (7 days).
pub const WATCHER_DEFAULT_HOURS: i64 = 7 * 24;
/// The longest a watcher may wait (30 days).
pub const WATCHER_MAX_HOURS: i64 = 30 * 24;

fn yes() -> bool {
    true
}

fn epoch() -> DateTime<Utc> {
    DateTime::<Utc>::UNIX_EPOCH
}

/// Written as `{"kind": …}` (`wire.rs` keeps it readable by older builds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "wire::TriggerWire", into = "wire::TriggerWire")]
pub enum Trigger {
    Schedule(ScheduleTrigger),
    Git(GitTrigger),
    Pr(PrTrigger),
    Linear(LinearTrigger),
    Folder(FolderTrigger),
    /// After another automation's run settles (IM34).
    Automation(AutomationTrigger),
    Manual,
    /// Something outside Halterio calls it (H15, `webhook`).
    Webhook(WebhookTrigger),
}

impl Trigger {
    pub fn kind(&self) -> TriggerKind {
        match self {
            Trigger::Schedule(_) => TriggerKind::Schedule,
            Trigger::Git(_) => TriggerKind::Git,
            Trigger::Pr(_) => TriggerKind::Pr,
            Trigger::Linear(_) => TriggerKind::Linear,
            Trigger::Folder(_) => TriggerKind::Folder,
            Trigger::Automation(_) => TriggerKind::Automation,
            Trigger::Manual => TriggerKind::Manual,
            Trigger::Webhook(_) => TriggerKind::Webhook,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Schedule,
    Git,
    Pr,
    Linear,
    Folder,
    Automation,
    Manual,
    /// A webhook call's run (H15). Written as `manual` with `webhook: true`
    /// inside a [`RunTrigger`].
    Webhook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchedulePreset {
    /// One run at `at`; the automation disables itself after it fires.
    Once,
    /// Every hour at `minute`.
    Hourly,
    /// Every day at `time`.
    Daily,
    /// Monday to Friday at `time`.
    Weekdays,
    /// On `days` at `time`.
    Weekly,
    /// On `dayOfMonth` at `time`.
    Monthly,
    /// A 5-field `cron` expression.
    Cron,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
        Weekday::Sun,
    ];

    /// Cron's day-of-week number (Sunday = 0).
    pub fn cron_number(self) -> u8 {
        match self {
            Weekday::Sun => 0,
            Weekday::Mon => 1,
            Weekday::Tue => 2,
            Weekday::Wed => 3,
            Weekday::Thu => 4,
            Weekday::Fri => 5,
            Weekday::Sat => 6,
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleTrigger {
    pub preset: SchedulePreset,
    /// `HH:MM`, for daily, weekdays, weekly and monthly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// Minute past the hour, for hourly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minute: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<Weekday>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_of_month: Option<u8>,
    /// The one run of a `once` schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// IANA time zone the schedule is evaluated in (`Europe/Zurich`).
    #[serde(default = "default_tz")]
    pub tz: String,
}

pub fn default_tz() -> String {
    "UTC".into()
}

impl ScheduleTrigger {
    /// The schedule as a 5-field cron expression, `None` for `once`.
    pub fn cron_expression(&self) -> Result<Option<String>, String> {
        let (hour, minute) = match self.preset {
            SchedulePreset::Once => return Ok(None),
            SchedulePreset::Cron => {
                let cron = self
                    .cron
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .ok_or("A custom schedule needs a cron expression")?;
                if cron.split_whitespace().count() != 5 {
                    return Err(
                        "A cron expression has 5 fields: minute hour day month weekday".into(),
                    );
                }
                return Ok(Some(cron.to_string()));
            }
            SchedulePreset::Hourly => {
                let minute = self.minute.unwrap_or(0);
                if minute > 59 {
                    return Err("The minute must be between 0 and 59".into());
                }
                return Ok(Some(format!("{minute} * * * *")));
            }
            _ => parse_time(self.time.as_deref().unwrap_or("09:00"))?,
        };
        Ok(Some(match self.preset {
            SchedulePreset::Daily => format!("{minute} {hour} * * *"),
            SchedulePreset::Weekdays => format!("{minute} {hour} * * 1-5"),
            SchedulePreset::Weekly => {
                if self.days.is_empty() {
                    return Err("Pick at least one day for a weekly schedule".into());
                }
                let mut days: Vec<u8> = self.days.iter().map(|d| d.cron_number()).collect();
                days.sort_unstable();
                days.dedup();
                let days: Vec<String> = days.iter().map(u8::to_string).collect();
                format!("{minute} {hour} * * {}", days.join(","))
            }
            SchedulePreset::Monthly => {
                let day = self.day_of_month.unwrap_or(1);
                if !(1..=31).contains(&day) {
                    return Err("The day of the month must be between 1 and 31".into());
                }
                format!("{minute} {hour} {day} * *")
            }
            _ => unreachable!("handled above"),
        }))
    }
}

/// `HH:MM` → (hour, minute).
pub fn parse_time(time: &str) -> Result<(u8, u8), String> {
    let invalid = || format!("{time:?} is not a time (HH:MM)");
    let (h, m) = time.trim().split_once(':').ok_or_else(invalid)?;
    let hour: u8 = h.parse().map_err(|_| invalid())?;
    let minute: u8 = m.parse().map_err(|_| invalid())?;
    if hour > 23 || minute > 59 {
        return Err(invalid());
    }
    Ok((hour, minute))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitTrigger {
    pub events: Vec<GitEvent>,
    /// Branch globs (`main`, `release/*`, `origin/main`). Empty = every local
    /// branch. A pattern with a remote prefix matches remote-tracking refs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
    /// Tag globs for `tag_created` (`v*`). Empty = every tag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Background `git fetch` interval, so remote pushes show up as
    /// remote-tracking updates. Off by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_interval_minutes: Option<u32>,
}

/// New Linear issues, polled with the device's Linear API key
/// (`ConnectAutomationIntegration`). Empty filters match every team and project.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearTrigger {
    /// Team key (`ENG`) or name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// Project name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Every label must be on the issue.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// A new file in a folder on this device (IM32). Only files that appear
/// after the folder is watched count; changes to a file don't. The run gets
/// the file's path, never its content.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderTrigger {
    /// Absolute, or `~/…`. Any folder, not only the project's.
    pub path: String,
    /// A glob on the file name (`*.pdf`). Empty or missing = every file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// Files in subfolders count too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recursive: bool,
}

/// "When <automation> finishes" (IM34): a settled run of another automation
/// on this device, with one of `outcomes`, starts a run of this one. The
/// upstream stays unchanged, so one result can start several followers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTrigger {
    /// The upstream automation's id.
    pub automation_id: String,
    /// What the upstream run must have found. Never `failed`.
    #[serde(default = "default_chain_outcomes")]
    pub outcomes: Vec<Outcome>,
}

pub fn default_chain_outcomes() -> Vec<Outcome> {
    vec![Outcome::Done]
}

/// How many automations deep a chain may go (a follower of a follower …).
pub const MAX_CHAIN_DEPTH: usize = 5;

/// The integrations a trigger can poll.
pub const LINEAR_INTEGRATION: &str = "linear";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitEvent {
    BranchUpdated,
    TagCreated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrTrigger {
    pub events: Vec<PrEvent>,
    /// Every filter must match. Defaults to trusted authors only (§5).
    #[serde(default = "default_pr_filters")]
    pub filters: Vec<Filter>,
    /// Poll interval; default 3, minimum 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_minutes: Option<u32>,
    /// Events for one PR within this window become one run (default 120).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_seconds: Option<u32>,
    /// For `comment_command` (default `/halterio`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_prefix: Option<String>,
}

pub fn default_pr_filters() -> Vec<Filter> {
    vec![Filter {
        field: FilterField::AuthorAssociation,
        op: FilterOp::OneOf,
        value: FilterValue::List(
            TRUSTED_AUTHOR_ASSOCIATIONS
                .iter()
                .map(|s| s.to_string())
                .collect(),
        ),
    }]
}

impl PrTrigger {
    /// Whether a stranger's PR can start a run (the editor warns).
    pub fn allows_untrusted_authors(&self) -> bool {
        !self.filters.iter().any(|f| {
            f.field == FilterField::AuthorAssociation
                && matches!(f.op, FilterOp::OneOf | FilterOp::Equals)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrEvent {
    /// Opened, or moved from draft to ready.
    Opened,
    Pushed,
    Merged,
    LabelAdded,
    ReviewRequested,
    ReviewSubmitted,
    ReviewComment,
    CiFailed,
    CiPassed,
    CommentCommand,
}

impl PrEvent {
    pub const ALL: [PrEvent; 10] = [
        PrEvent::Opened,
        PrEvent::Pushed,
        PrEvent::Merged,
        PrEvent::LabelAdded,
        PrEvent::ReviewRequested,
        PrEvent::ReviewSubmitted,
        PrEvent::ReviewComment,
        PrEvent::CiFailed,
        PrEvent::CiPassed,
        PrEvent::CommentCommand,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PrEvent::Opened => "opened",
            PrEvent::Pushed => "pushed",
            PrEvent::Merged => "merged",
            PrEvent::LabelAdded => "labeled",
            PrEvent::ReviewRequested => "review requested",
            PrEvent::ReviewSubmitted => "reviewed",
            PrEvent::ReviewComment => "review comment",
            PrEvent::CiFailed => "CI failed",
            PrEvent::CiPassed => "CI passed",
            PrEvent::CommentCommand => "command comment",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    pub field: FilterField,
    pub op: FilterOp,
    pub value: FilterValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FilterField {
    Author,
    Title,
    Body,
    Base,
    Head,
    Labels,
    Draft,
    Merged,
    AuthorAssociation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Equals,
    Contains,
    StartsWith,
    OneOf,
    NotOneOf,
    /// A full match, RE2 syntax.
    Matches,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FilterValue {
    Bool(bool),
    Text(String),
    List(Vec<String>),
}

impl FilterValue {
    pub fn items(&self) -> Vec<String> {
        match self {
            FilterValue::Bool(b) => vec![b.to_string()],
            FilterValue::Text(s) => vec![s.clone()],
            FilterValue::List(items) => items.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Preflight {
    /// Skip when the watched branch is where the last successful run saw it.
    NoNewCommits {
        /// Defaults to the event's ref, else `HEAD`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    /// Skip when no open PR matches (useful for scheduled sweeps).
    NoOpenPrsMatching {
        #[serde(default)]
        filters: Vec<Filter>,
    },
    /// A host-local command in the project root (§4.5).
    #[serde(rename_all = "camelCase")]
    Script {
        command: String,
        #[serde(default = "default_preflight_timeout")]
        timeout_secs: u32,
        #[serde(default = "default_max_items")]
        max_items: u32,
    },
}

fn default_preflight_timeout() -> u32 {
    60
}

fn default_max_items() -> u32 {
    10
}

/// The cap on `maxItems`.
pub const MAX_PREFLIGHT_ITEMS: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    #[default]
    NewChat,
    MessageChat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutMode {
    #[default]
    Worktree,
    Local,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    #[serde(default)]
    pub kind: ActionKind,
    /// The target of `message_chat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    pub harness: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
    /// A template (§4.4).
    #[serde(default)]
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    #[serde(default)]
    pub checkout: CheckoutMode,
    /// The unattended profile; `None` = the checkout's default (§4.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_approve: Option<bool>,
    /// The person's "Run with Full access" (DAN-120): when the agent can't
    /// hold the level on the computer that runs this, run anyway instead of
    /// waiting ([`level_plan`]). Only the person sets it, never a proposal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_full_access: bool,
}

impl Action {
    /// `worktree`: workspace-write with auto-approve. `local`: read-only.
    pub fn effective_sandbox(&self) -> SandboxLevel {
        self.sandbox.unwrap_or(match self.checkout {
            CheckoutMode::Worktree => SandboxLevel::WorkspaceWrite,
            CheckoutMode::Local => SandboxLevel::ReadOnly,
        })
    }

    pub fn effective_auto_approve(&self) -> bool {
        self.auto_approve
            .unwrap_or(self.checkout == CheckoutMode::Worktree)
    }

    pub fn full_access(&self) -> bool {
        self.effective_sandbox() == SandboxLevel::DangerFullAccess
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatchUp {
    /// One catch-up run for the most recent missed time within 7 days.
    #[default]
    Latest,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuietHours {
    /// `HH:MM`, in the first schedule's time zone (UTC without one).
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    #[serde(default = "one")]
    pub max_concurrent: u32,
    #[serde(default = "five")]
    pub queue_depth: u32,
    #[serde(default = "twenty")]
    pub max_runs_per_hour: u32,
    #[serde(default = "sixty")]
    pub timeout_minutes: u32,
    #[serde(default)]
    pub catch_up: CatchUp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_hours: Option<QuietHours>,
}

fn one() -> u32 {
    1
}
fn five() -> u32 {
    5
}
fn twenty() -> u32 {
    20
}
fn sixty() -> u32 {
    60
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            max_concurrent: 1,
            queue_depth: 5,
            max_runs_per_hour: 20,
            timeout_minutes: 60,
            catch_up: CatchUp::Latest,
            quiet_hours: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    /// `done`, `blocked`, `failed` and `unknown` outcomes.
    #[default]
    Findings,
    Always,
    Failure,
    Success,
    Never,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    #[serde(default)]
    pub notify: NotifyMode,
    #[serde(default = "yes")]
    pub auto_archive_no_action: bool,
}

impl Default for Delivery {
    fn default() -> Self {
        Self {
            notify: NotifyMode::Findings,
            auto_archive_no_action: true,
        }
    }
}

// ---- runs ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Queued,
    Skipped,
    Running,
    AwaitingInput,
    Settled,
    Failed,
    Cancelled,
    TimedOut,
}

impl RunStatus {
    pub fn is_live(self) -> bool {
        matches!(self, RunStatus::Running | RunStatus::AwaitingInput)
    }

    pub fn is_finished(self) -> bool {
        !matches!(
            self,
            RunStatus::Queued | RunStatus::Running | RunStatus::AwaitingInput
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Skipped => "skipped",
            RunStatus::Running => "running",
            RunStatus::AwaitingInput => "awaitingInput",
            RunStatus::Settled => "settled",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::TimedOut => "timedOut",
        }
    }

    pub fn parse(value: &str) -> Option<RunStatus> {
        [
            RunStatus::Queued,
            RunStatus::Skipped,
            RunStatus::Running,
            RunStatus::AwaitingInput,
            RunStatus::Settled,
            RunStatus::Failed,
            RunStatus::Cancelled,
            RunStatus::TimedOut,
        ]
        .into_iter()
        .find(|s| s.as_str() == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Queued => "Queued",
            RunStatus::Skipped => "Skipped",
            RunStatus::Running => "Running",
            RunStatus::AwaitingInput => "Waiting for input",
            RunStatus::Settled => "Finished",
            RunStatus::Failed => "Failed",
            RunStatus::Cancelled => "Cancelled",
            RunStatus::TimedOut => "Timed out",
        }
    }
}

/// What a run found (O5's statuses plus `no_action` and `unknown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Blocked,
    Failed,
    /// Checked, nothing to do.
    NoAction,
    /// The chat settled without reporting.
    Unknown,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Done => "Done",
            Outcome::Blocked => "Needs you",
            Outcome::Failed => "Failed",
            Outcome::NoAction => "Nothing to do",
            Outcome::Unknown => "No report",
        }
    }

    /// Lands in the inbox unread.
    pub fn is_finding(self) -> bool {
        !matches!(self, Outcome::NoAction)
    }
}

/// Why a run did not start ("why didn't it run?"). Written as
/// `{"code": …, "detail": …}` (`wire.rs` keeps it readable by older builds).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "wire::SkipReasonWire", into = "wire::SkipReasonWire")]
pub enum SkipReason {
    Missed,
    EngineOffline,
    QueueFull,
    RateLimited,
    PreviousRunning,
    QuietHours,
    Preflight(String),
    PreflightError(String),
    MissingProject,
    Disabled,
    /// The bug it messages is paused (the Hive, H11). Written as a
    /// preflight skip with `"paused": true`, which v0.8.0 reads.
    Paused,
}

impl SkipReason {
    pub fn describe(&self) -> String {
        match self {
            SkipReason::Missed => "missed (the device was asleep)".into(),
            SkipReason::EngineOffline => "missed (Halterio wasn't running)".into(),
            SkipReason::QueueFull => "the queue was full".into(),
            SkipReason::RateLimited => "hit the hourly run limit".into(),
            SkipReason::PreviousRunning => "the previous run was still going".into(),
            SkipReason::QuietHours => "quiet hours".into(),
            SkipReason::Preflight(reason) => format!("preflight: {reason}"),
            SkipReason::PreflightError(error) => format!("preflight failed: {error}"),
            SkipReason::MissingProject => "the project is missing on this device".into(),
            SkipReason::Disabled => "the automation was turned off".into(),
            SkipReason::Paused => "the bug it messages is paused".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "wire::RunTriggerWire", into = "wire::RunTriggerWire")]
pub struct RunTrigger {
    pub kind: TriggerKind,
    /// De-duplication key: `schedule:<time>`, `pr:<n>:<event>:<id>`, `git:<ref>:<sha>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_for: Option<DateTime<Utc>>,
    pub fired_at: DateTime<Utc>,
    #[serde(default)]
    pub catch_up: bool,
    /// In plain words: "weekdays at 09:07", "PR #12: CI failed".
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

impl DiffStat {
    pub fn is_empty(&self) -> bool {
        self.files == 0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub trigger: RunTrigger,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<SkipReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stat: Option<DiffStat>,
    /// What the run changed about its automation (a self-reschedule).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Seen in the inbox.
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub archived: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
}

impl AutomationRun {
    /// An unread inbox entry: a finished or waiting run with something to say.
    pub fn in_inbox(&self) -> bool {
        !self.read
            && !self.archived
            && match self.status {
                RunStatus::AwaitingInput | RunStatus::Failed | RunStatus::TimedOut => true,
                RunStatus::Settled => self.outcome.is_none_or(Outcome::is_finding),
                _ => false,
            }
    }

    /// One line for lists and notifications.
    pub fn headline(&self) -> String {
        match self.status {
            RunStatus::Skipped => format!(
                "Skipped: {}",
                self.skip_reason
                    .as_ref()
                    .map(SkipReason::describe)
                    .unwrap_or_default()
            ),
            RunStatus::Settled => match self.outcome {
                Some(outcome) => outcome.label().to_string(),
                None => "Finished".into(),
            },
            status => status.label().to_string(),
        }
    }
}

// ---- views ---------------------------------------------------------------

/// One day of the 30-day activity strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayActivity {
    pub runs: u32,
    pub findings: u32,
    pub failures: u32,
    pub skipped: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationView {
    pub automation: Automation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<AutomationRun>,
    /// Oldest first, today last.
    #[serde(default)]
    pub activity: Vec<DayActivity>,
    /// Paused after repeated failures, or a broken target (the Error state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub running: u32,
    #[serde(default)]
    pub queued: u32,
    #[serde(default)]
    pub project_name: Option<String>,
    /// Turned off because its stop condition was met (IM10). Cleared when
    /// the automation is turned on again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<AutomationStop>,
    /// A webhook automation's latest calls, newest first, at most
    /// [`MAX_VIEW_CALLS`] (H15). Never a body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhook_calls: Vec<WebhookCall>,
    /// Its agent can't hold its level on this computer (DAN-120): it waits
    /// for the person's choice, or runs with Full access. While it waits,
    /// `error` says so for apps that don't know this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unheld: Option<UnheldLevel>,
}

/// Why an automation stopped itself: the model's reason and the run it
/// judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationStop {
    pub reason: String,
    pub at: DateTime<Utc>,
    pub run_id: String,
}

impl Automation {
    /// The stop condition, when it can apply: set, and with a schedule or
    /// an event trigger to stop (an on-demand automation has nothing to).
    pub fn stop_condition(&self) -> Option<&str> {
        self.stop_when
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .filter(|_| self.triggers.iter().any(|t| !matches!(t, Trigger::Manual)))
    }
}

/// A change an agent proposed; it takes effect once the person approves it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingChange {
    pub id: String,
    /// `None` for a new automation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    pub proposed: Automation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_by_chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    /// What approving it leads to when its agent can't hold its level here.
    /// Worked out for each snapshot, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unheld: Option<UnheldLevel>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsSnapshot {
    pub automations: Vec<AutomationView>,
    #[serde(default)]
    pub pending: Vec<PendingChange>,
    /// Newest first.
    #[serde(default)]
    pub inbox: Vec<AutomationRun>,
    /// Chat id → automation id, for the sidebar glyph.
    #[serde(default)]
    pub chats: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub max_concurrent_runs: u32,
    /// Integration → the account it's connected as (`linear` → "Ada Lovelace").
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub integrations: std::collections::BTreeMap<String, String>,
    /// Integrations this build can connect with a browser sign-in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sign_in: Vec<String>,
    /// This engine takes webhook triggers (H15); an older one would save
    /// one as Run now, so the editor offers it only when this is set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub webhooks: bool,
    /// Which agents hold a level here. `None` from an engine that doesn't
    /// know [`Action::allow_full_access`], so the editor doesn't offer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<LevelSupport>,
}

impl AutomationsSnapshot {
    pub fn automation(&self, id: &str) -> Option<&AutomationView> {
        self.automations.iter().find(|a| a.automation.id == id)
    }
}

/// `.halterio/automations/<slug>.md` in a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptFile {
    /// Relative to the project root.
    pub path: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub prompt: String,
}

/// What "Test preflight" returns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightReport {
    pub run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub items: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ---- plain words ---------------------------------------------------------

/// A trigger in plain words: "weekdays at 09:07", "CI failed on PRs".
pub fn describe_trigger(trigger: &Trigger) -> String {
    describe(trigger, None)
}

/// [`describe_trigger`], naming the automation a chain trigger follows with
/// `name_of` (an id → its name on this device; `None` = it was deleted).
pub fn describe_trigger_in(trigger: &Trigger, name_of: &dyn Fn(&str) -> Option<String>) -> String {
    describe(trigger, Some(name_of))
}

type NameOf<'a> = Option<&'a dyn Fn(&str) -> Option<String>>;

fn describe(trigger: &Trigger, name_of: NameOf<'_>) -> String {
    match trigger {
        Trigger::Automation(t) => {
            let upstream = if t.automation_id.trim().is_empty() {
                "another automation".to_string()
            } else {
                match name_of {
                    None => format!("automation {}", t.automation_id),
                    Some(name_of) => match name_of(&t.automation_id) {
                        Some(name) => format!("“{name}”"),
                        None => "a deleted automation".into(),
                    },
                }
            };
            if t.outcomes == [Outcome::Done] {
                format!("After {upstream} is done")
            } else {
                let results: Vec<String> = t
                    .outcomes
                    .iter()
                    .map(|o| o.label().to_lowercase())
                    .collect();
                format!("After {upstream} finishes: {}", results.join(" or "))
            }
        }
        Trigger::Manual => "Run now".into(),
        Trigger::Webhook(_) => WEBHOOK_DESCRIPTION.into(),
        Trigger::Schedule(s) => describe_schedule(s),
        Trigger::Git(g) => {
            let mut parts = Vec::new();
            if g.events.contains(&GitEvent::BranchUpdated) {
                parts.push(if g.branches.is_empty() {
                    "a branch is updated".to_string()
                } else {
                    format!("{} is updated", g.branches.join(", "))
                });
            }
            if g.events.contains(&GitEvent::TagCreated) {
                parts.push(if g.tags.is_empty() {
                    "a tag is created".to_string()
                } else {
                    format!("a {} tag is created", g.tags.join(", "))
                });
            }
            format!("When {}", parts.join(" or "))
        }
        Trigger::Linear(l) => {
            let mut text = "Linear issue created".to_string();
            if let Some(team) = &l.team {
                text.push_str(&format!(" in {team}"));
            }
            if let Some(project) = &l.project {
                text.push_str(&format!(" in {project}"));
            }
            if !l.labels.is_empty() {
                text.push_str(&format!(" labeled {}", l.labels.join(", ")));
            }
            text
        }
        Trigger::Folder(f) => {
            let mut text = format!("When a file lands in {}", f.path);
            if f.recursive {
                text.push_str(" or a subfolder");
            }
            if let Some(pattern) = f.pattern.as_deref().filter(|p| !p.trim().is_empty()) {
                text.push_str(&format!(" named {}", pattern.trim()));
            }
            text
        }
        Trigger::Pr(p) => {
            let events: Vec<&str> = p.events.iter().map(|e| e.label()).collect();
            let mine = p.filters.iter().any(|f| {
                f.field == FilterField::Author
                    && f.op == FilterOp::Equals
                    && f.value == FilterValue::Text("@me".into())
            });
            format!(
                "{} on {}PRs",
                capitalize(&events.join(", ")),
                if mine { "my " } else { "" }
            )
        }
    }
}

fn describe_schedule(s: &ScheduleTrigger) -> String {
    let time = s.time.as_deref().unwrap_or("09:00");
    let tz = if s.tz == "UTC" || s.tz.is_empty() {
        String::new()
    } else {
        format!(" ({})", s.tz)
    };
    let text = match s.preset {
        SchedulePreset::Once => match s.at {
            Some(at) => format!("Once at {}", at.format("%Y-%m-%d %H:%M UTC")),
            None => "Once".into(),
        },
        SchedulePreset::Hourly => format!("Hourly at :{:02}", s.minute.unwrap_or(0)),
        SchedulePreset::Daily => format!("Daily at {time}"),
        SchedulePreset::Weekdays => format!("Weekdays at {time}"),
        SchedulePreset::Weekly => {
            let days: Vec<&str> = s.days.iter().map(|d| d.short_name()).collect();
            format!("{} at {time}", days.join(", "))
        }
        SchedulePreset::Monthly => {
            format!("Monthly on day {} at {time}", s.day_of_month.unwrap_or(1))
        }
        SchedulePreset::Cron => format!("Cron {}", s.cron.as_deref().unwrap_or("")),
    };
    if s.preset == SchedulePreset::Once {
        text
    } else {
        format!("{text}{tz}")
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The permission profile in a few words, for the list and the diff.
pub fn describe_profile(action: &Action) -> String {
    let sandbox = match action.effective_sandbox() {
        SandboxLevel::ReadOnly => "read-only",
        SandboxLevel::WorkspaceWrite => "workspace-write",
        SandboxLevel::DangerFullAccess => "full access",
    };
    let checkout = match action.checkout {
        CheckoutMode::Worktree => "worktree",
        CheckoutMode::Local => "local checkout",
    };
    let approve = if action.effective_auto_approve() {
        ", auto-approve"
    } else {
        ""
    };
    let unheld = if action.allow_full_access && !action.full_access() {
        ", full access where the agent can’t be held to it"
    } else {
        ""
    };
    format!("{checkout}, {sandbox}{approve}{unheld}")
}

/// One changed field of a pending change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeLine {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// What the person approves: triggers, action, permissions, preflight and
/// prompt, before and after.
pub fn diff(current: Option<&Automation>, proposed: &Automation) -> Vec<ChangeLine> {
    diff_with(current, proposed, None)
}

/// [`diff`], naming the automations chain triggers follow ([`describe_trigger_in`]).
pub fn diff_in(
    current: Option<&Automation>,
    proposed: &Automation,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<ChangeLine> {
    diff_with(current, proposed, Some(name_of))
}

fn diff_with(
    current: Option<&Automation>,
    proposed: &Automation,
    name_of: NameOf<'_>,
) -> Vec<ChangeLine> {
    let fields = |a: &Automation| -> Vec<(&'static str, String)> {
        let triggers: Vec<String> = a.triggers.iter().map(|t| describe(t, name_of)).collect();
        let filters: Vec<String> = a
            .triggers
            .iter()
            .filter_map(|t| match t {
                Trigger::Pr(p) => Some(
                    p.filters
                        .iter()
                        .map(|f| format!("{:?} {:?} {}", f.field, f.op, f.value.items().join("|")))
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
                _ => None,
            })
            .collect();
        let preflight = match &a.preflight {
            None => "none".to_string(),
            Some(Preflight::NoNewCommits { branch }) => format!(
                "no new commits{}",
                branch
                    .as_deref()
                    .map(|b| format!(" on {b}"))
                    .unwrap_or_default()
            ),
            Some(Preflight::NoOpenPrsMatching { .. }) => "no open PRs matching".into(),
            Some(Preflight::Script { command, .. }) => format!("script: {command}"),
        };
        let target = match a.action.kind {
            ActionKind::NewChat => format!(
                "new chat on {}{}",
                a.action.harness.as_str(),
                a.action
                    .model
                    .as_deref()
                    .map(|m| format!(" ({m})"))
                    .unwrap_or_default()
            ),
            ActionKind::MessageChat => {
                format!("message chat {}", a.action.chat.as_deref().unwrap_or("?"))
            }
        };
        vec![
            ("name", a.name.clone()),
            ("enabled", a.enabled.to_string()),
            ("project", a.project_id.clone()),
            ("triggers", triggers.join("; ")),
            ("filters", filters.join("; ")),
            ("action", target),
            ("permissions", describe_profile(&a.action)),
            ("preflight", preflight),
            ("prompt", a.action.prompt.clone()),
            ("skill", a.action.skill.clone().unwrap_or_default()),
            (
                "tools",
                a.tools
                    .iter()
                    .map(|t| {
                        let mut line = format!("{} ({} {})", t.name, t.command, t.args.join(" "));
                        // Values from the agent's request_secret cards.
                        let given: Vec<&str> = t
                            .env
                            .iter()
                            .filter(|(_, v)| crate::secret_requests::is_secret_ref(v))
                            .map(|(k, _)| k.as_str())
                            .collect();
                        if !given.is_empty() {
                            line.push_str(&format!(
                                " · {} from a secret you entered",
                                given.join(", ")
                            ));
                        }
                        line
                    })
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
            ("memory", a.memory.to_string()),
            ("selfReschedule", a.allow_self_reschedule.to_string()),
            ("stopWhen", a.stop_when.clone().unwrap_or_default()),
        ]
    };
    let after = fields(proposed);
    let before = current.map(fields);
    after
        .into_iter()
        .enumerate()
        .filter_map(|(ix, (field, value))| {
            let old = before.as_ref().map(|b| b[ix].1.clone());
            (old.as_deref() != Some(value.as_str())).then(|| ChangeLine {
                field: field.to_string(),
                before: old.filter(|o| !o.is_empty()),
                after: Some(value).filter(|v| !v.is_empty()),
            })
        })
        .collect()
}

// ---- templates and tools ----------------------------------------------

mod level;
mod templates;
mod tools;
mod webhook;
mod wire;

pub use level::*;
pub use templates::*;
pub use tools::*;
pub use webhook::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(preset: SchedulePreset) -> ScheduleTrigger {
        ScheduleTrigger {
            preset,
            time: Some("09:07".into()),
            minute: Some(15),
            days: vec![Weekday::Fri, Weekday::Mon],
            day_of_month: Some(3),
            at: None,
            cron: Some("*/10 * * * *".into()),
            tz: "Europe/Zurich".into(),
        }
    }

    /// H11: a timer that messages a paused bug skips, and says why.
    #[test]
    fn a_paused_bug_s_skip_reads_and_says_why() {
        let json = serde_json::to_value(SkipReason::Paused).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "code": "preflight",
                "detail": "the bug it messages is paused",
                "paused": true,
            })
        );
        assert_eq!(
            serde_json::from_value::<SkipReason>(json).unwrap(),
            SkipReason::Paused
        );
        assert_eq!(SkipReason::Paused.describe(), "the bug it messages is paused");
    }

    #[test]
    fn presets_become_cron() {
        let cases = [
            (SchedulePreset::Hourly, "15 * * * *"),
            (SchedulePreset::Daily, "7 9 * * *"),
            (SchedulePreset::Weekdays, "7 9 * * 1-5"),
            (SchedulePreset::Weekly, "7 9 * * 1,5"),
            (SchedulePreset::Monthly, "7 9 3 * *"),
            (SchedulePreset::Cron, "*/10 * * * *"),
        ];
        for (preset, cron) in cases {
            assert_eq!(
                schedule(preset).cron_expression().unwrap().as_deref(),
                Some(cron)
            );
        }
        assert_eq!(schedule(SchedulePreset::Once).cron_expression(), Ok(None));
    }

    #[test]
    fn the_design_example_parses() {
        let json = serde_json::json!({
          "name": "CI failure fixer",
          "enabled": true,
          "projectId": "space-1",
          "triggers": [
            { "kind": "schedule", "preset": "weekdays", "time": "09:07", "tz": "Europe/Zurich" },
            { "kind": "pr", "events": ["ci_failed"], "filters": [
                { "field": "author", "op": "equals", "value": "@me" } ] },
            { "kind": "manual" }
          ],
          "preflight": { "kind": "no_new_commits" },
          "action": {
            "kind": "new_chat",
            "harness": "codex", "reasoning": "high",
            "prompt": "{{pr.title}}",
            "checkout": "worktree",
            "sandbox": "workspace-write", "autoApprove": true
          },
          "policy": {
            "maxConcurrent": 1, "queueDepth": 5, "maxRunsPerHour": 20,
            "timeoutMinutes": 60, "catchUp": "latest"
          },
          "delivery": { "notify": "findings", "autoArchiveNoAction": true },
          "memory": true,
          "allowSelfReschedule": false
        });
        let automation: Automation = serde_json::from_value(json).unwrap();
        assert_eq!(automation.triggers.len(), 3);
        assert_eq!(automation.triggers[2], Trigger::Manual);
        let back = serde_json::to_value(&automation).unwrap();
        assert_eq!(back["triggers"][1]["kind"], "pr");
        assert_eq!(back["preflight"]["kind"], "no_new_commits");
    }

    #[test]
    fn pr_triggers_default_to_trusted_authors() {
        let trigger: PrTrigger = serde_json::from_value(serde_json::json!({
            "events": ["opened"]
        }))
        .unwrap();
        assert!(!trigger.allows_untrusted_authors());
        let open: PrTrigger = serde_json::from_value(serde_json::json!({
            "events": ["opened"], "filters": []
        }))
        .unwrap();
        assert!(open.allows_untrusted_authors());
    }

    #[test]
    fn profiles_follow_the_checkout() {
        let mut action = template("fix-ci", "p", HarnessId::Codex, "UTC")
            .unwrap()
            .action;
        action.sandbox = None;
        action.auto_approve = None;
        assert_eq!(action.effective_sandbox(), SandboxLevel::WorkspaceWrite);
        assert!(action.effective_auto_approve());
        action.checkout = CheckoutMode::Local;
        assert_eq!(action.effective_sandbox(), SandboxLevel::ReadOnly);
        assert!(!action.effective_auto_approve());
    }

    #[test]
    fn skip_reasons_round_trip() {
        for reason in [
            SkipReason::Missed,
            SkipReason::Preflight("no new commits".into()),
        ] {
            let json = serde_json::to_value(&reason).unwrap();
            assert_eq!(serde_json::from_value::<SkipReason>(json).unwrap(), reason);
        }
        assert_eq!(
            serde_json::to_value(SkipReason::QueueFull).unwrap(),
            serde_json::json!({ "code": "queue_full" })
        );
    }

    /// A paused bug's skip (H11) reaches a v0.8.0 desktop as a preflight
    /// skip: one unknown code there fails the whole run list.
    #[test]
    fn an_older_build_reads_a_paused_skip() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "code", content = "detail", rename_all = "snake_case")]
        enum OldSkipReason {
            Missed,
            EngineOffline,
            QueueFull,
            RateLimited,
            PreviousRunning,
            QuietHours,
            Preflight(String),
            PreflightError(String),
            MissingProject,
            Disabled,
        }
        let json = serde_json::to_value(SkipReason::Paused).unwrap();
        assert_eq!(
            serde_json::from_value::<OldSkipReason>(json.clone()).unwrap(),
            OldSkipReason::Preflight("the bug it messages is paused".into())
        );
        assert_eq!(
            serde_json::from_value::<SkipReason>(json).unwrap(),
            SkipReason::Paused
        );
        // What the first H11 build stored on disk.
        assert_eq!(
            serde_json::from_value::<SkipReason>(serde_json::json!({ "code": "paused" }))
                .unwrap(),
            SkipReason::Paused
        );
        // A real preflight skip stays one.
        let preflight = SkipReason::Preflight("no new commits".into());
        assert_eq!(
            serde_json::to_value(&preflight).unwrap(),
            serde_json::json!({ "code": "preflight", "detail": "no new commits" })
        );
        assert_eq!(
            serde_json::from_value::<OldSkipReason>(serde_json::to_value(&preflight).unwrap())
                .unwrap(),
            OldSkipReason::Preflight("no new commits".into())
        );
    }

    #[test]
    fn diff_lists_only_changes() {
        let a = template("nightly-audit", "p", HarnessId::Codex, "UTC").unwrap();
        let mut b = a.clone();
        b.action.sandbox = Some(SandboxLevel::DangerFullAccess);
        let lines = diff(Some(&a), &b);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].field, "permissions");
        assert!(lines[0].after.as_deref().unwrap().contains("full access"));
        assert!(diff(None, &a).len() > 5);
    }

    #[test]
    fn a_stop_condition_shows_in_the_diff() {
        let a = template("nightly-audit", "p", HarnessId::Codex, "UTC").unwrap();
        let mut b = a.clone();
        b.stop_when = Some("The flaky test passed 5 nights in a row".into());
        let lines = diff(Some(&a), &b);
        assert_eq!(
            lines,
            vec![ChangeLine {
                field: "stopWhen".into(),
                before: None,
                after: Some("The flaky test passed 5 nights in a row".into()),
            }]
        );
        assert!(diff(Some(&b), &b).is_empty());
        // Old definitions without the field still parse, and none is written back.
        let json = serde_json::to_value(&a).unwrap();
        assert!(json.get("stopWhen").is_none());
        let back: Automation = serde_json::from_value(json).unwrap();
        assert_eq!(back.stop_when, None);
    }

    #[test]
    fn a_stop_condition_needs_something_to_stop() {
        let mut a = template("nightly-audit", "p", HarnessId::Codex, "UTC").unwrap();
        a.stop_when = Some("  done  ".into());
        assert_eq!(a.stop_condition(), Some("done"));
        a.triggers = vec![Trigger::Manual];
        assert_eq!(a.stop_condition(), None, "on demand only: nothing to stop");
        a.triggers = template("nightly-audit", "p", HarnessId::Codex, "UTC")
            .unwrap()
            .triggers;
        a.stop_when = Some("   ".into());
        assert_eq!(a.stop_condition(), None);
    }

    #[test]
    fn every_template_builds() {
        for t in TEMPLATES {
            let a = template(t.id, "p", HarnessId::ClaudeCode, "UTC").unwrap();
            assert!(!a.triggers.is_empty(), "{}", t.id);
            for trigger in &a.triggers {
                if let Trigger::Schedule(s) = trigger {
                    s.cron_expression().unwrap();
                }
                assert!(!describe_trigger(trigger).is_empty());
            }
        }
    }

    #[test]
    fn triggers_in_plain_words() {
        assert_eq!(
            describe_trigger(&Trigger::Schedule(schedule(SchedulePreset::Weekdays))),
            "Weekdays at 09:07 (Europe/Zurich)"
        );
        let pr = template("fix-ci", "p", HarnessId::Codex, "UTC").unwrap();
        assert_eq!(describe_trigger(&pr.triggers[0]), "CI failed on my PRs");
    }

    #[test]
    fn chain_triggers_default_to_done_and_name_their_upstream() {
        let trigger: Trigger = serde_json::from_value(serde_json::json!({
            "kind": "automation", "automationId": "aut_up"
        }))
        .unwrap();
        assert_eq!(trigger.kind(), TriggerKind::Automation);
        assert_eq!(
            trigger,
            Trigger::Automation(AutomationTrigger {
                automation_id: "aut_up".into(),
                outcomes: vec![Outcome::Done],
            })
        );
        assert_eq!(
            describe_trigger(&trigger),
            "After automation aut_up is done"
        );
        let names = |id: &str| (id == "aut_up").then(|| "Nightly audit".to_string());
        assert_eq!(
            describe_trigger_in(&trigger, &names),
            "After “Nightly audit” is done"
        );
        let any = Trigger::Automation(AutomationTrigger {
            automation_id: "aut_up".into(),
            outcomes: vec![Outcome::Done, Outcome::Blocked],
        });
        assert_eq!(
            describe_trigger_in(&any, &names),
            "After “Nightly audit” finishes: done or needs you"
        );
        // The approval diff names the upstream.
        let a = template("nightly-audit", "p", HarnessId::Codex, "UTC").unwrap();
        let mut b = a.clone();
        b.triggers.push(trigger);
        let lines = diff_in(Some(&a), &b, &names);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0]
                .after
                .as_deref()
                .unwrap()
                .contains("After “Nightly audit” is done")
        );
        assert_eq!(diff(Some(&a), &b).len(), 1);
        // Deleted: shown as broken, not dropped.
        assert_eq!(
            describe_trigger_in(b.triggers.last().unwrap(), &|_| None),
            "After a deleted automation is done"
        );
    }

    #[test]
    fn folder_triggers_parse_and_show_their_path_in_the_diff() {
        let trigger: Trigger = serde_json::from_value(serde_json::json!({
            "kind": "folder", "path": "~/Downloads", "pattern": "*.pdf"
        }))
        .unwrap();
        assert_eq!(trigger.kind(), TriggerKind::Folder);
        let Trigger::Folder(f) = &trigger else {
            panic!("a folder trigger")
        };
        assert!(!f.recursive, "subfolders are opt-in");
        assert_eq!(
            serde_json::to_value(&trigger).unwrap(),
            serde_json::json!({ "kind": "folder", "path": "~/Downloads", "pattern": "*.pdf" })
        );
        assert_eq!(
            describe_trigger(&trigger),
            "When a file lands in ~/Downloads named *.pdf"
        );
        // An agent's proposal shows the folder in the approval diff.
        let a = template("nightly-audit", "p", HarnessId::Codex, "UTC").unwrap();
        let mut b = a.clone();
        b.triggers.push(trigger);
        let lines = diff(Some(&a), &b);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].field, "triggers");
        assert!(lines[0].after.as_deref().unwrap().contains("~/Downloads"));
    }

    #[test]
    fn inbox_membership() {
        let mut run = AutomationRun {
            id: "r".into(),
            automation_id: "a".into(),
            trigger: RunTrigger {
                kind: TriggerKind::Manual,
                event_id: None,
                scheduled_for: None,
                fired_at: Utc::now(),
                catch_up: false,
                label: "Run now".into(),
            },
            status: RunStatus::Settled,
            skip_reason: None,
            outcome: Some(Outcome::NoAction),
            summary: None,
            error: None,
            chat_id: None,
            branch: None,
            diff_stat: None,
            notes: Vec::new(),
            read: false,
            archived: false,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        };
        assert!(!run.in_inbox());
        run.outcome = None;
        assert!(run.in_inbox(), "a run without a report never vanishes");
        run.outcome = Some(Outcome::Done);
        assert!(run.in_inbox());
        run.read = true;
        assert!(!run.in_inbox());
    }
}
