//! One page per automation, new or saved: an inline title, the Active
//! switch and project, then Settings (triggers, instructions with agent,
//! model and permissions, tools, and the rarely needed options folded away)
//! and Run History. Fields the page doesn't show are kept as they were.

use std::collections::BTreeSet;

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, div, prelude::*, px};
use halterio_proto::automations::{
    Automation, AutomationTool, AutomationTrigger, CheckoutMode, Delivery, Filter, FilterField,
    FilterOp, FilterValue, FolderTrigger, GitEvent, GitTrigger, LinearTrigger, NotifyMode, Outcome,
    Policy, PrEvent, PrTrigger, Preflight, SchedulePreset, ScheduleTrigger, TOOL_PRESETS, Trigger,
    Weekday, default_pr_filters, split_command, tool_from_preset, tool_preset,
};
use halterio_proto::{HarnessId, SandboxLevel};

use super::{AutomationsPage, glyphs};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons;
use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// H15: the webhook trigger's row.
pub(super) mod webhook;

pub fn harness_label(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "Claude Code",
        HarnessId::Codex => "Codex",
        HarnessId::Cursor => "Cursor",
        HarnessId::Devin => "Devin",
        HarnessId::Grok => "Grok",
        HarnessId::Hermes => "Hermes",
        HarnessId::Pi => "Pi",
        HarnessId::Opencode => "opencode",
        HarnessId::Antigravity => "Antigravity",
        HarnessId::Copilot => "Copilot",
        HarnessId::OhMyPi => "oh-my-pi",
        HarnessId::Mock => "Mock",
    }
}

const HARNESSES: [HarnessId; 11] = [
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
];

/// Where and how much: one choice instead of three settings.
const PROFILES: [(CheckoutMode, SandboxLevel, &str, &str); 5] = [
    (
        CheckoutMode::Worktree,
        SandboxLevel::ReadOnly,
        "Read only",
        "Looks and reports, in its own worktree",
    ),
    (
        CheckoutMode::Worktree,
        SandboxLevel::WorkspaceWrite,
        "Can edit",
        "Commits in its own worktree, never pushes",
    ),
    (
        CheckoutMode::Local,
        SandboxLevel::ReadOnly,
        "Read only, in the project",
        "Reads the project’s own checkout",
    ),
    (
        CheckoutMode::Local,
        SandboxLevel::WorkspaceWrite,
        "Can edit the project",
        "Writes where your unfinished work is",
    ),
    (
        CheckoutMode::Worktree,
        SandboxLevel::DangerFullAccess,
        "Full access",
        "Anything on this computer",
    ),
];

/// The profiles an unattended run in its own worktree takes short of Full
/// access, as (level, label, detail): what the Halterio bot's tasks offer
/// (Settings → Integrations), which never run with Full access.
pub(crate) fn worktree_presets() -> Vec<(SandboxLevel, &'static str, &'static str)> {
    PROFILES
        .iter()
        .filter(|(mode, level, ..)| {
            *mode == CheckoutMode::Worktree && *level != SandboxLevel::DangerFullAccess
        })
        .map(|(_, level, label, detail)| (*level, *label, *detail))
        .collect()
}

const PRESETS: [(SchedulePreset, &str); 7] = [
    (SchedulePreset::Hourly, "Every hour"),
    (SchedulePreset::Daily, "Every day"),
    (SchedulePreset::Weekdays, "Weekdays"),
    (SchedulePreset::Weekly, "Every week"),
    (SchedulePreset::Monthly, "Every month"),
    (SchedulePreset::Once, "Once"),
    (SchedulePreset::Cron, "Custom (cron)"),
];

const PR_EVENTS: [PrEvent; 8] = [
    PrEvent::Opened,
    PrEvent::Pushed,
    PrEvent::CiFailed,
    PrEvent::CiPassed,
    PrEvent::ReviewSubmitted,
    PrEvent::ReviewComment,
    PrEvent::Merged,
    PrEvent::CommentCommand,
];

/// Whose pull requests start a run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PrScope {
    Mine,
    Team,
    Anyone,
}

/// "After <automation> …": which of its results start this one (IM34).
const CHAIN_RESULTS: [(&[Outcome], &str); 4] = [
    (&[Outcome::Done], "is done"),
    (&[Outcome::Blocked], "needs you"),
    (&[Outcome::NoAction], "finds nothing to do"),
    (
        &[
            Outcome::Done,
            Outcome::Blocked,
            Outcome::NoAction,
            Outcome::Unknown,
        ],
        "finishes",
    ),
];

const PR_SCOPES: [(PrScope, &str); 3] = [
    (PrScope::Mine, "my pull requests"),
    (PrScope::Team, "the team’s pull requests"),
    (PrScope::Anyone, "anyone’s pull requests"),
];

const NOTIFY: [(NotifyMode, &str); 5] = [
    (NotifyMode::Findings, "When it finds something"),
    (NotifyMode::Always, "After every run"),
    (NotifyMode::Failure, "Only when it fails"),
    (NotifyMode::Success, "Only when it succeeds"),
    (NotifyMode::Never, "Never"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreflightForm {
    None,
    NoNewCommits,
    Script,
}

const PREFLIGHTS: [(PreflightForm, &str); 3] = [
    (PreflightForm::None, "Always run"),
    (
        PreflightForm::NoNewCommits,
        "Skip when nothing was committed",
    ),
    (PreflightForm::Script, "Ask a script first"),
];

/// Times the time picker offers: every half hour.
fn half_hours() -> Vec<String> {
    (0..48)
        .map(|i| format!("{:02}:{:02}", i / 2, (i % 2) * 30))
        .collect()
}

/// Projects on the device the page shows: (space id, name). `target`: a
/// Cloud computer's device id (its clones), else this device's.
pub(super) fn device_projects(state: &AppState, target: Option<&str>) -> Vec<(String, String)> {
    let device = target.or(state.local_device_id.as_deref());
    state
        .spaces
        .iter()
        .filter(|s| device.is_none_or(|d| s.device_id == d))
        .map(|s| (s.id.clone(), s.display_name().to_string()))
        .collect()
}

pub(crate) fn local_tz() -> String {
    std::env::var("TZ")
        .ok()
        .filter(|tz| tz.contains('/'))
        .or_else(|| {
            // macOS and most Linux: /etc/localtime → …/zoneinfo/Area/City.
            std::fs::read_link("/etc/localtime").ok().and_then(|p| {
                let p = p.to_string_lossy().to_string();
                p.split_once("zoneinfo/").map(|(_, tz)| tz.to_string())
            })
        })
        .unwrap_or_else(|| "UTC".into())
}

#[derive(Default)]
pub(super) struct RowSelects {
    preset: widgets::SelectState,
    time: widgets::SelectState,
    day: widgets::SelectState,
    event: widgets::SelectState,
    scope: widgets::SelectState,
    git: widgets::SelectState,
    team: widgets::SelectState,
    project: widgets::SelectState,
    upstream: widgets::SelectState,
    results: widgets::SelectState,
}

#[derive(Default)]
pub(super) struct Selects {
    project: widgets::SelectState,
    harness: widgets::SelectState,
    model: widgets::SelectState,
    profile: widgets::SelectState,
    notify: widgets::SelectState,
    preflight: widgets::SelectState,
    rows: Vec<RowSelects>,
    pub(super) add_trigger: popover::Popup<()>,
    pub(super) add_tool: popover::Popup<()>,
    pub(super) more: popover::Popup<()>,
    /// IM49: the launch slot picker.
    pub(super) launch: widgets::SelectState,
}

impl Selects {
    fn row(&mut self, ix: usize) -> &mut RowSelects {
        while self.rows.len() <= ix {
            self.rows.push(RowSelects::default());
        }
        &mut self.rows[ix]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DetailTab {
    Settings,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Schedule,
    Pr,
    Git,
    Linear,
    Folder,
    Automation,
    /// H15: kept as it was made; the engine picks its hook id.
    Webhook,
}

struct TriggerRow {
    /// What the row was made from: fields it doesn't show survive.
    original: Trigger,
    kind: RowKind,
    preset: SchedulePreset,
    time: String,
    minute: u8,
    days: BTreeSet<Weekday>,
    day_of_month: u8,
    tz: String,
    at: Entity<ComposerInput>,
    cron: Entity<ComposerInput>,
    events: Vec<PrEvent>,
    scope: PrScope,
    git_event: GitEvent,
    pattern: Entity<ComposerInput>,
    /// Linear: team key or name, and project; `None` is any.
    team: Option<String>,
    project: Option<String>,
    /// Folder: the folder to watch (`pattern` is the file-name glob).
    folder: Entity<ComposerInput>,
    /// Chain: the automation to follow and which of its results count.
    upstream: String,
    results: Vec<Outcome>,
}

struct ToolRow {
    tool: AutomationTool,
    open: bool,
    secrets: Vec<(String, Entity<ComposerInput>)>,
    name: Entity<ComposerInput>,
    command: Entity<ComposerInput>,
}

pub(super) struct Draft {
    /// The saved definition (or the template it starts from).
    pub(super) base: Automation,
    pub(super) saved: bool,
    form: Automation,
    title: Entity<ComposerInput>,
    prompt: Entity<ComposerInput>,
    script: Entity<ComposerInput>,
    /// The stop condition (IM10), under More options.
    stop_when: Entity<ComposerInput>,
    triggers: Vec<TriggerRow>,
    tools: Vec<ToolRow>,
    preflight: PreflightForm,
    pub(super) tab: DetailTab,
    more_open: bool,
    memory_open: bool,
    confirm_full_access: bool,
    pub(super) confirm_delete: bool,
    pub(super) saving: bool,
    pub(super) error: Option<String>,
    subs: Vec<Subscription>,
}

fn input(
    placeholder: &str,
    single: bool,
    text: String,
    subs: &mut Vec<Subscription>,
    cx: &mut Context<AutomationsPage>,
) -> Entity<ComposerInput> {
    let entity = cx.new(|cx| {
        let input = ComposerInput::new(placeholder.to_string(), cx);
        if single {
            input.with_single_line()
        } else {
            input
        }
    });
    entity.update(cx, |i, cx| i.set_text(text, cx));
    subs.push(cx.subscribe(
        &entity,
        |_: &mut AutomationsPage, _, _: &ComposerInputEvent, cx| cx.notify(),
    ));
    entity
}

fn trigger_row(
    trigger: &Trigger,
    subs: &mut Vec<Subscription>,
    cx: &mut Context<AutomationsPage>,
) -> Option<TriggerRow> {
    if matches!(trigger, Trigger::Manual) {
        return None;
    }
    let mut row = TriggerRow {
        original: trigger.clone(),
        kind: RowKind::Schedule,
        preset: SchedulePreset::Daily,
        time: "09:00".into(),
        minute: 0,
        days: BTreeSet::from([Weekday::Mon]),
        day_of_month: 1,
        tz: local_tz(),
        at: input("YYYY-MM-DD HH:MM", true, String::new(), subs, cx),
        cron: input("*/30 * * * *", true, String::new(), subs, cx),
        events: vec![PrEvent::Opened],
        scope: PrScope::Mine,
        git_event: GitEvent::BranchUpdated,
        pattern: input(
            if matches!(trigger, Trigger::Folder(_)) {
                "any name"
            } else {
                "main"
            },
            true,
            String::new(),
            subs,
            cx,
        ),
        team: None,
        project: None,
        folder: input("~/Downloads", true, String::new(), subs, cx),
        upstream: String::new(),
        results: vec![Outcome::Done],
    };
    match trigger {
        Trigger::Manual => return None,
        Trigger::Schedule(s) => {
            row.preset = s.preset;
            row.time = s.time.clone().unwrap_or_else(|| "09:00".into());
            row.minute = s.minute.unwrap_or(0);
            if !s.days.is_empty() {
                row.days = s.days.iter().copied().collect();
            }
            row.day_of_month = s.day_of_month.unwrap_or(1);
            row.tz = s.tz.clone();
            if let Some(at) = s.at {
                let text = at
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string();
                row.at.update(cx, |i, cx| i.set_text(text, cx));
            }
            let cron = s.cron.clone().unwrap_or_default();
            row.cron.update(cx, |i, cx| i.set_text(cron, cx));
        }
        Trigger::Pr(p) => {
            row.kind = RowKind::Pr;
            row.events = if p.events.is_empty() {
                vec![PrEvent::Opened]
            } else {
                p.events.clone()
            };
            let mine = p.filters.iter().any(|f| {
                f.field == FilterField::Author && f.value == FilterValue::Text("@me".into())
            });
            row.scope = if mine {
                PrScope::Mine
            } else if !p.allows_untrusted_authors() {
                PrScope::Team
            } else {
                PrScope::Anyone
            };
        }
        Trigger::Linear(l) => {
            row.kind = RowKind::Linear;
            row.team = l.team.clone();
            row.project = l.project.clone();
        }
        Trigger::Automation(t) => {
            row.kind = RowKind::Automation;
            row.upstream = t.automation_id.clone();
            row.results = t.outcomes.clone();
        }
        Trigger::Webhook(_) => row.kind = RowKind::Webhook,
        Trigger::Folder(f) => {
            row.kind = RowKind::Folder;
            let path = f.path.clone();
            row.folder.update(cx, |i, cx| i.set_text(path, cx));
            let pattern = f.pattern.clone().unwrap_or_default();
            row.pattern.update(cx, |i, cx| i.set_text(pattern, cx));
        }
        Trigger::Git(g) => {
            row.kind = RowKind::Git;
            row.git_event = if g.events.contains(&GitEvent::TagCreated) {
                GitEvent::TagCreated
            } else {
                GitEvent::BranchUpdated
            };
            let patterns = if row.git_event == GitEvent::TagCreated {
                &g.tags
            } else {
                &g.branches
            };
            let text = patterns.join(", ");
            row.pattern.update(cx, |i, cx| i.set_text(text, cx));
        }
    }
    Some(row)
}

impl TriggerRow {
    fn to_trigger(&self, cx: &gpui::App) -> Result<Trigger, String> {
        let text = |e: &Entity<ComposerInput>| e.read(cx).text().trim().to_string();
        Ok(match self.kind {
            RowKind::Schedule => {
                let mut s = match &self.original {
                    Trigger::Schedule(s) => s.clone(),
                    _ => ScheduleTrigger {
                        preset: self.preset,
                        time: None,
                        minute: None,
                        days: Vec::new(),
                        day_of_month: None,
                        at: None,
                        cron: None,
                        tz: self.tz.clone(),
                    },
                };
                s.preset = self.preset;
                s.tz = self.tz.clone();
                s.time = None;
                s.minute = None;
                s.days = Vec::new();
                s.day_of_month = None;
                s.at = None;
                s.cron = None;
                match self.preset {
                    SchedulePreset::Hourly => s.minute = Some(self.minute),
                    SchedulePreset::Weekly => {
                        s.time = Some(self.time.clone());
                        s.days = self.days.iter().copied().collect();
                    }
                    SchedulePreset::Monthly => {
                        s.time = Some(self.time.clone());
                        s.day_of_month = Some(self.day_of_month);
                    }
                    SchedulePreset::Cron => s.cron = Some(text(&self.cron)),
                    SchedulePreset::Once => {
                        let raw = text(&self.at);
                        let naive = chrono::NaiveDateTime::parse_from_str(&raw, "%Y-%m-%d %H:%M")
                            .map_err(|_| {
                            "Write the one-time run as YYYY-MM-DD HH:MM".to_string()
                        })?;
                        let zone: chrono_tz::Tz = self
                            .tz
                            .parse()
                            .map_err(|_| format!("{:?} is not a time zone", self.tz))?;
                        use chrono::TimeZone as _;
                        let at = zone
                            .from_local_datetime(&naive)
                            .earliest()
                            .ok_or("That time doesn’t exist in this time zone")?;
                        s.at = Some(at.with_timezone(&chrono::Utc));
                    }
                    _ => s.time = Some(self.time.clone()),
                }
                Trigger::Schedule(s)
            }
            RowKind::Pr => {
                let old = match &self.original {
                    Trigger::Pr(p) => Some(p.clone()),
                    _ => None,
                };
                // Keep filters the row doesn't show; set who.
                let mut filters: Vec<Filter> = old
                    .as_ref()
                    .map(|p| p.filters.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|f| {
                        f.field != FilterField::AuthorAssociation
                            && !(f.field == FilterField::Author
                                && f.value == FilterValue::Text("@me".into()))
                    })
                    .collect();
                if self.scope != PrScope::Anyone {
                    filters.extend(default_pr_filters());
                }
                if self.scope == PrScope::Mine {
                    filters.push(Filter {
                        field: FilterField::Author,
                        op: FilterOp::Equals,
                        value: FilterValue::Text("@me".into()),
                    });
                }
                Trigger::Pr(PrTrigger {
                    events: self.events.clone(),
                    filters,
                    interval_minutes: old.as_ref().and_then(|p| p.interval_minutes),
                    coalesce_seconds: old.as_ref().and_then(|p| p.coalesce_seconds),
                    command_prefix: old.and_then(|p| p.command_prefix),
                })
            }
            RowKind::Linear => {
                let labels = match &self.original {
                    Trigger::Linear(l) => l.labels.clone(),
                    _ => Vec::new(),
                };
                Trigger::Linear(LinearTrigger {
                    team: self.team.clone(),
                    project: self.project.clone(),
                    labels,
                })
            }
            RowKind::Automation => Trigger::Automation(AutomationTrigger {
                automation_id: self.upstream.clone(),
                outcomes: self.results.clone(),
            }),
            RowKind::Webhook => self.original.clone(),
            RowKind::Folder => {
                let pattern = text(&self.pattern);
                Trigger::Folder(FolderTrigger {
                    path: text(&self.folder),
                    pattern: (!pattern.is_empty()).then_some(pattern),
                    // Not on the row: kept as it was.
                    recursive: matches!(&self.original, Trigger::Folder(f) if f.recursive),
                })
            }
            RowKind::Git => {
                let patterns: Vec<String> = text(&self.pattern)
                    .split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                let fetch = match &self.original {
                    Trigger::Git(g) => g.fetch_interval_minutes,
                    _ => None,
                };
                Trigger::Git(if self.git_event == GitEvent::TagCreated {
                    GitTrigger {
                        events: vec![GitEvent::TagCreated],
                        branches: Vec::new(),
                        tags: patterns,
                        fetch_interval_minutes: fetch,
                    }
                } else {
                    GitTrigger {
                        events: vec![GitEvent::BranchUpdated],
                        branches: patterns,
                        tags: Vec::new(),
                        fetch_interval_minutes: fetch,
                    }
                })
            }
        })
    }
}

fn tool_row(
    tool: &AutomationTool,
    open: bool,
    subs: &mut Vec<Subscription>,
    cx: &mut Context<AutomationsPage>,
) -> ToolRow {
    let preset = tool_preset(&tool.kind);
    let secrets = tool
        .env
        .keys()
        .map(|key| {
            let label = preset
                .and_then(|p| p.secrets.iter().find(|s| s.key == key))
                .map(|s| s.label)
                .unwrap_or(key.as_str());
            let placeholder = if tool.ready {
                format!("{label} (saved; type to replace)")
            } else {
                label.to_string()
            };
            (
                key.clone(),
                input(&placeholder, true, String::new(), subs, cx),
            )
        })
        .collect();
    let command = std::iter::once(tool.command.clone())
        .chain(tool.args.iter().map(|a| {
            if a.contains(char::is_whitespace) || a.is_empty() {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        }))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    ToolRow {
        tool: tool.clone(),
        open,
        secrets,
        name: input("name, lowercase", true, tool.name.clone(), subs, cx),
        command: input("npx -y my-mcp-server", true, command, subs, cx),
    }
}

impl Draft {
    pub(super) fn new(base: Automation, saved: bool, cx: &mut Context<AutomationsPage>) -> Self {
        let mut subs = Vec::new();
        let title = cx.new(|cx| {
            ComposerInput::new("Untitled", cx)
                .with_single_line()
                .with_text_metrics(22.0, 30.0)
        });
        title.update(cx, |i, cx| i.set_text(base.name.clone(), cx));
        subs.push(cx.subscribe(
            &title,
            |_: &mut AutomationsPage, _, _: &ComposerInputEvent, cx| cx.notify(),
        ));
        let prompt = input(
            "What should the agent do? {{project.name}}, {{branch}} and {{pr.title}} fill in details.",
            false,
            base.action.prompt.clone(),
            &mut subs,
            cx,
        );
        let script_text = match &base.preflight {
            Some(Preflight::Script { command, .. }) => command.clone(),
            _ => String::new(),
        };
        let script = input("./scripts/should-run.sh", true, script_text, &mut subs, cx);
        let stop_when = input(
            "Every flaky test on main is fixed",
            false,
            base.stop_when.clone().unwrap_or_default(),
            &mut subs,
            cx,
        );
        let triggers = base
            .triggers
            .iter()
            .filter_map(|t| trigger_row(t, &mut subs, cx))
            .collect();
        let tools = base
            .tools
            .iter()
            .map(|t| tool_row(t, false, &mut subs, cx))
            .collect();
        let preflight = match &base.preflight {
            None | Some(Preflight::NoOpenPrsMatching { .. }) => PreflightForm::None,
            Some(Preflight::NoNewCommits { .. }) => PreflightForm::NoNewCommits,
            Some(Preflight::Script { .. }) => PreflightForm::Script,
        };
        Self {
            form: base.clone(),
            base,
            saved,
            title,
            prompt,
            script,
            stop_when,
            triggers,
            tools,
            preflight,
            tab: DetailTab::Settings,
            more_open: false,
            memory_open: false,
            confirm_full_access: false,
            confirm_delete: false,
            saving: false,
            error: None,
            subs,
        }
    }

    /// A blank automation for `project`.
    pub(super) fn blank(project: String, harness: HarnessId) -> Automation {
        Automation {
            id: String::new(),
            name: String::new(),
            enabled: true,
            project_id: project,
            triggers: vec![Trigger::Schedule(ScheduleTrigger {
                preset: SchedulePreset::Weekdays,
                time: Some("09:00".into()),
                minute: None,
                days: Vec::new(),
                day_of_month: None,
                at: None,
                cron: None,
                tz: local_tz(),
            })],
            preflight: None,
            action: halterio_proto::automations::Action {
                kind: halterio_proto::automations::ActionKind::NewChat,
                chat: None,
                harness,
                model: None,
                reasoning: None,
                prompt: String::new(),
                skill: None,
                checkout: CheckoutMode::Worktree,
                sandbox: Some(SandboxLevel::ReadOnly),
                auto_approve: Some(true),
                allow_full_access: false,
            },
            policy: Policy::default(),
            delivery: Delivery::default(),
            memory: true,
            allow_self_reschedule: false,
            pr_review: false,
            prompt_file: None,
            tools: Vec::new(),
            stop_when: None,
            watcher: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    pub(super) fn id(&self) -> Option<&str> {
        self.saved.then_some(self.base.id.as_str())
    }

    /// The definition the page shows.
    pub(super) fn to_automation(&self, cx: &gpui::App) -> Result<Automation, String> {
        let text = |e: &Entity<ComposerInput>| e.read(cx).text().trim().to_string();
        let mut a = self.form.clone();
        a.name = text(&self.title);
        a.action.prompt = text(&self.prompt);
        let mut triggers = Vec::new();
        for row in &self.triggers {
            triggers.push(row.to_trigger(cx)?);
        }
        // A stop condition only applies with something to stop.
        a.stop_when = Some(text(&self.stop_when))
            .filter(|c| !c.is_empty() && !triggers.is_empty());
        // Test and Run now always work; a manual trigger also gives an
        // on-demand automation something to be.
        triggers.push(Trigger::Manual);
        a.triggers = triggers;
        a.preflight = match self.preflight {
            PreflightForm::None => match &self.base.preflight {
                Some(p @ Preflight::NoOpenPrsMatching { .. }) => Some(p.clone()),
                _ => None,
            },
            PreflightForm::NoNewCommits => Some(Preflight::NoNewCommits { branch: None }),
            PreflightForm::Script => Some(Preflight::Script {
                command: text(&self.script),
                timeout_secs: 60,
                max_items: 10,
            }),
        };
        a.tools = self
            .tools
            .iter()
            .map(|row| {
                let mut tool = row.tool.clone();
                if tool.kind == "custom" {
                    tool.name = text(&row.name).to_lowercase();
                    let mut parts = split_command(&text(&row.command)).into_iter();
                    tool.command = parts.next().unwrap_or_default();
                    tool.args = parts.collect();
                }
                for (key, entity) in &row.secrets {
                    tool.env.insert(key.clone(), text(entity));
                }
                tool.ready = false;
                tool
            })
            .collect();
        Ok(a)
    }

    pub(super) fn dirty(&self, cx: &gpui::App) -> bool {
        if !self.saved {
            return true;
        }
        let mut base = self.base.clone();
        for tool in &mut base.tools {
            tool.ready = false;
        }
        if !base.triggers.contains(&Trigger::Manual) {
            base.triggers.push(Trigger::Manual);
        }
        self.to_automation(cx).map_or(true, |a| a != base)
    }

    pub(super) fn confirm_full_access(&self) -> bool {
        self.confirm_full_access
    }

    /// "Run with Full access" where the agent can't hold the level
    /// (DAN-120). Pressing it is the confirmation.
    pub(super) fn set_allow_full_access(&mut self, allow: bool) {
        self.form.action.allow_full_access = allow;
    }

    /// Fixtures: the first Linear trigger's team.
    pub(super) fn set_linear_team(&mut self, team: Option<String>) {
        if let Some(row) = self.triggers.iter_mut().find(|r| r.kind == RowKind::Linear) {
            row.team = team;
        }
    }

    /// Fixtures: More options open.
    pub(super) fn set_more_open(&mut self, open: bool) {
        self.more_open = open;
    }

    /// Puts a stop condition the engine dropped back in the field (IM10).
    pub(super) fn restore_stop_when(&mut self, text: String, cx: &mut Context<AutomationsPage>) {
        self.more_open = true;
        self.stop_when.update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Fixtures: the upstream of the `ix`th chain trigger.
    pub(super) fn set_upstream(&mut self, ix: usize, id: &str) {
        if let Some(row) = self
            .triggers
            .iter_mut()
            .filter(|r| r.kind == RowKind::Automation)
            .nth(ix)
        {
            row.upstream = id.to_string();
        }
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        self.form.enabled = enabled;
        self.base.enabled = enabled;
    }

    /// It messages a session (`message_chat`, H8): the agent, its checkout
    /// and permissions are the session's own, so the page doesn't ask.
    pub(super) fn messages(&self) -> bool {
        self.form.action.kind == halterio_proto::automations::ActionKind::MessageChat
    }

    /// Whether the form shows "Before it runs": a timer that messages a
    /// session (H8) has no check, unless it was saved with one (the Hive's
    /// look-around, H14), which can then be seen and removed here.
    pub(super) fn shows_check(&self) -> bool {
        !self.messages() || self.base.preflight.is_some()
    }

    /// The session a `message_chat` automation messages.
    pub(super) fn message_chat(&self) -> Option<&str> {
        self.form.action.chat.as_deref()
    }

    pub(super) fn prompt_input(&self) -> &Entity<ComposerInput> {
        &self.prompt
    }

    fn profile_ix(&self) -> usize {
        let sandbox = self.form.action.effective_sandbox();
        PROFILES
            .iter()
            .position(|(checkout, s, _, _)| {
                *s == sandbox
                    && (sandbox == SandboxLevel::DangerFullAccess
                        || *checkout == self.form.action.checkout)
            })
            .unwrap_or(0)
    }
}

// ---- rendering ---------------------------------------------------------------

impl AutomationsPage {
    /// Change the draft and repaint.
    pub(super) fn edit(&mut self, f: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        if let Some(d) = self.draft.as_mut() {
            f(d);
        }
        cx.notify();
    }

    pub(super) fn add_trigger(&mut self, kind: &str, cx: &mut Context<Self>) {
        let trigger = match kind {
            "schedule" => Trigger::Schedule(ScheduleTrigger {
                preset: SchedulePreset::Weekdays,
                time: Some("09:00".into()),
                minute: None,
                days: Vec::new(),
                day_of_month: None,
                at: None,
                cron: None,
                tz: local_tz(),
            }),
            "linear" => Trigger::Linear(LinearTrigger::default()),
            // H15: one per automation. A message to a bug starts with the
            // outside prompt and a lower hourly limit (each call is a turn).
            "webhook" => {
                let Some(d) = self.draft.as_mut() else {
                    return;
                };
                if d.triggers.iter().any(|r| r.kind == RowKind::Webhook) {
                    d.error = Some("An automation has at most one webhook".into());
                    self.close_menu(|p| &mut p.selects.add_trigger, cx);
                    return;
                }
                if d.messages() {
                    if d.prompt.read(cx).text().trim().is_empty() {
                        let prompt = halterio_proto::hive_outside::OUTSIDE_PROMPT.to_string();
                        d.prompt.update(cx, |i, cx| i.set_text(prompt, cx));
                    }
                    if d.form.policy.max_runs_per_hour == Policy::default().max_runs_per_hour {
                        d.form.policy.max_runs_per_hour =
                            halterio_proto::hive_outside::OUTSIDE_RUNS_PER_HOUR;
                    }
                }
                Trigger::Webhook(Default::default())
            }
            "automation" => {
                let own = self.draft.as_ref().and_then(|d| d.id()).map(str::to_string);
                let first = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| {
                        s.automations
                            .iter()
                            .find(|v| Some(&v.automation.id) != own.as_ref())
                    })
                    .map(|v| v.automation.id.clone())
                    .unwrap_or_default();
                Trigger::Automation(AutomationTrigger {
                    automation_id: first,
                    outcomes: vec![Outcome::Done],
                })
            }
            "folder" => Trigger::Folder(FolderTrigger {
                path: "~/Downloads".into(),
                pattern: None,
                recursive: false,
            }),
            "branch" | "tag" => Trigger::Git(GitTrigger {
                events: vec![if kind == "tag" {
                    GitEvent::TagCreated
                } else {
                    GitEvent::BranchUpdated
                }],
                branches: if kind == "branch" {
                    vec!["main".into()]
                } else {
                    Vec::new()
                },
                tags: if kind == "tag" {
                    vec!["v*".into()]
                } else {
                    Vec::new()
                },
                fetch_interval_minutes: None,
            }),
            event => {
                let event = match event {
                    "pushed" => PrEvent::Pushed,
                    "ci_failed" => PrEvent::CiFailed,
                    "review" => PrEvent::ReviewComment,
                    _ => PrEvent::Opened,
                };
                let mut filters = default_pr_filters();
                filters.push(Filter {
                    field: FilterField::Author,
                    op: FilterOp::Equals,
                    value: FilterValue::Text("@me".into()),
                });
                Trigger::Pr(PrTrigger {
                    events: vec![event],
                    filters,
                    interval_minutes: None,
                    coalesce_seconds: None,
                    command_prefix: None,
                })
            }
        };
        let mut subs = Vec::new();
        if let Some(row) = trigger_row(&trigger, &mut subs, cx)
            && let Some(d) = self.draft.as_mut()
        {
            let outside = |row: &TriggerRow| row.kind != RowKind::Schedule;
            let had_outside = d.triggers.iter().any(outside);
            d.forget_choice_for(outside(&row), had_outside);
            d.triggers.push(row);
            d.subs.extend(subs);
        }
        self.close_menu(|p| &mut p.selects.add_trigger, cx);
    }

    fn add_tool(&mut self, kind: &str, cx: &mut Context<Self>) {
        let tool = tool_from_preset(kind).unwrap_or_else(|| AutomationTool {
            kind: "custom".into(),
            name: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: Default::default(),
            ready: false,
        });
        let mut subs = Vec::new();
        let row = tool_row(&tool, true, &mut subs, cx);
        if let Some(d) = self.draft.as_mut() {
            if kind != "custom" && d.tools.iter().any(|t| t.tool.kind == kind) {
                d.error = Some(format!("{} is already added", tool.label()));
            } else {
                d.tools.push(row);
                d.subs.extend(subs);
            }
        }
        self.close_menu(|p| &mut p.selects.add_tool, cx);
    }

    fn toggle_menu(
        &mut self,
        reach: impl Fn(&mut Self) -> &mut popover::Popup<()> + Copy + 'static,
        cx: &mut Context<Self>,
    ) {
        let popup = reach(self);
        if popup.take_press_was_open() || popup.is_open() {
            self.close_menu(reach, cx);
        } else {
            reach(self).open(());
            cx.notify();
        }
    }

    pub(super) fn close_menu(
        &mut self,
        reach: impl Fn(&mut Self) -> &mut popover::Popup<()> + 'static,
        cx: &mut Context<Self>,
    ) {
        if reach(self).begin_close() {
            popover::reap_popup(cx, reach);
        }
        cx.notify();
    }

    pub(super) fn render_editor(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let Some(d) = self.draft.as_ref() else {
            return super::column();
        };
        let tab = d.tab;
        let saved = d.saved;
        let dirty = d.dirty(cx);
        let saving = d.saving;
        let enabled = d.form.enabled;
        let confirm = d.confirm_delete;
        let messages = d.messages();
        let name = d.title.read(cx).text().trim().to_string();
        let title = d.title.clone();
        let view = d.id().and_then(|id| self.view_of(id)).cloned();
        // One that waits for the choice of Full access says that instead.
        let waiting = view.as_ref().and_then(super::unheld::waits).is_some();
        let errored = view
            .as_ref()
            .filter(|v| v.unheld.as_ref().is_none_or(|u| !u.needs_choice()))
            .and_then(|v| v.error.clone());
        let stopped = view.as_ref().and_then(|v| v.stopped.clone());
        let projects = device_projects(self.state.read(cx), self.target.as_deref());
        let project_ix = projects
            .iter()
            .position(|(id, _)| *id == d.form.project_id)
            .unwrap_or(0);
        let project_ids: Vec<String> = projects.iter().map(|(id, _)| id.clone()).collect();

        // Breadcrumb and actions.
        let mut more = widgets::action_button(theme, widgets::ActionTone::Quiet)
            .id("automation-more")
            .relative()
            .px(px(8.0))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|page, _, _, _| page.selects.more.note_trigger_press()),
            )
            .on_click(cx.listener(|page, _, _, cx| page.toggle_menu(|p| &mut p.selects.more, cx)))
            .child(
                icons::icon(icons::MORE_HORIZONTAL)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            );
        if self.selects.more.get().is_some() {
            let popup = theme.for_popup();
            let menu = widgets::select_menu(&popup)
                .w(px(230.0))
                .on_mouse_down_out(
                    cx.listener(|page, _, _, cx| page.close_menu(|p| &mut p.selects.more, cx)),
                )
                .child(
                    popover::menu_row(&popup, false, "automation-more-duplicate")
                        .id("automation-more-duplicate")
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.close_menu(|p| &mut p.selects.more, cx);
                            page.duplicate_draft(cx);
                        }))
                        .child(
                            icons::icon(icons::COPY)
                                .size(px(14.0))
                                .text_color(popup.text_muted),
                        )
                        .child("Duplicate"),
                )
                .when(saved, |menu| {
                    menu.child(
                        popover::menu_row(&popup, false, "automation-more-delete")
                            .id("automation-more-delete")
                            .text_color(popup.danger)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                if confirm {
                                    page.close_menu(|p| &mut p.selects.more, cx);
                                    page.delete_draft(cx);
                                } else {
                                    page.edit(|d| d.confirm_delete = true, cx);
                                }
                            }))
                            .child(
                                icons::icon(icons::TRASH_BIN_MINIMALISTIC)
                                    .size(px(14.0))
                                    .text_color(popup.danger),
                            )
                            .child(if confirm {
                                "Delete it and its history"
                            } else {
                                "Delete"
                            }),
                    )
                });
            more = more.child(widgets::dropdown(
                "automation-more-menu",
                menu,
                self.selects.more.closing_since(),
                widgets::SELECT_HEIGHT,
            ));
        }
        // IM49: the automation's keyboard shortcut (a launch slot).
        let launch = self.render_launch_select(theme, cx);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .child(
                        div()
                            .id("automations-back")
                            .cursor_pointer()
                            .text_color(theme.text_muted)
                            .hover(|s| s.text_color(theme.text))
                            .on_click(cx.listener(|page, _, _, cx| page.back(cx)))
                            .child("Automations"),
                    )
                    .child(
                        icons::icon(icons::ALT_ARROW_RIGHT)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                    .child(div().text_color(theme.text).child(if name.is_empty() {
                        "Untitled".to_string()
                    } else {
                        name
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        widgets::text_action(
                            theme,
                            if dirty {
                                widgets::ActionTone::Solid
                            } else {
                                widgets::ActionTone::Quiet
                            },
                            if saving {
                                "Saving…"
                            } else if saved && !dirty {
                                "Saved"
                            } else {
                                "Save"
                            },
                        )
                        .id("automation-save")
                        .when(dirty && !saving, |b| {
                            b.on_click(cx.listener(|page, _, _, cx| page.save_draft(false, cx)))
                        }),
                    )
                    .child(
                        widgets::action_button(theme, widgets::ActionTone::Filled)
                            .id("automation-test")
                            .tooltip(widgets::text_tooltip("Run it now and watch the run"))
                            .on_click(cx.listener(|page, _, _, cx| page.test_draft(cx)))
                            .child(
                                icons::icon(icons::ACTION_PLAY)
                                    .size(px(13.0))
                                    .text_color(theme.text),
                            )
                            .child("Test"),
                    )
                    .children(launch)
                    .child(more),
            );

        // Active and project.
        let project_select =
            widgets::select("automation-project", "Project", theme, |p: &mut Self| {
                &mut p.selects.project
            })
            .options(
                projects.iter().map(|(_, n)| {
                    widgets::SelectOption::new(n.clone()).leading({
                        let tint = theme.text_muted;
                        move || {
                            icons::icon(icons::FOLDER)
                                .size(px(14.0))
                                .text_color(tint)
                                .into_any_element()
                        }
                    })
                }),
                project_ix,
            )
            .menu_width(240.0)
            .open_rightward()
            .on_select(move |page, ix, _, cx| {
                if let Some(id) = project_ids.get(ix).cloned() {
                    page.edit(|d| d.form.project_id = id, cx);
                }
            })
            .render(&self.selects.project, cx);
        let toggle_on = enabled && errored.is_none() && stopped.is_none();
        let meta_row = div()
            .mt(px(10.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .text_size(crate::typography::ui_rems(13.0))
            .text_color(theme.text_muted)
            .child(
                div()
                    .id("automation-active")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| page.toggle_active(!toggle_on, cx)))
                    .child(widgets::toggle_switch(
                        theme,
                        toggle_on,
                        "automation-active",
                    ))
                    .child(if errored.is_some() {
                        "Paused"
                    } else if stopped.is_some() {
                        "Stopped"
                    } else if waiting {
                        "Waiting for your choice"
                    } else if enabled {
                        "Active"
                    } else {
                        "Inactive"
                    }),
            )
            .when(!messages, |el| el.child(separator(theme)).child(project_select))
            .when_some(view.as_ref().and_then(|v| v.next_run_at), |el, next| {
                el.child(separator(theme))
                    .child(format!("Next run {}", super::when(next)))
            });

        let tabs = div()
            .mt(px(22.0))
            .flex()
            .flex_row()
            .gap(px(4.0))
            .child(self.detail_tab(theme, DetailTab::Settings, "Settings", cx))
            .child(self.detail_tab(theme, DetailTab::History, "Run history", cx));

        let mut column = super::column()
            .child(header)
            .child(div().mt(px(30.0)).px(px(4.0)).child(title))
            .child(meta_row);
        if let Some(error) = errored {
            column = column.child(widgets::error_strip(
                theme,
                format!("{error} Turn it on again once it’s fixed."),
            ));
        }
        if let Some(stop) = &stopped {
            column = column.child(self.render_stopped_strip(theme, stop, cx));
        }
        column = column.children(self.render_waiting_strip(theme, cx));
        column = column.child(tabs);
        column = match tab {
            DetailTab::Settings => self.render_settings(theme, column, cx),
            DetailTab::History => {
                let runs = match self.draft.as_ref().and_then(|d| d.id()) {
                    Some(id) if self.runs_for.as_deref() == Some(id) => self.runs.clone(),
                    _ => Vec::new(),
                };
                let history: AnyElement = if runs.is_empty() {
                    super::empty_card(
                        theme,
                        "No runs yet",
                        "Press Test to run it once and watch what it does.",
                    )
                } else {
                    let mut card = widgets::section_card(theme).mt(px(16.0));
                    for (ix, run) in runs.iter().enumerate() {
                        card =
                            card.child(self.render_run_row(theme, run, None, ix == 0, false, cx));
                    }
                    card.into_any_element()
                };
                column
                    .child(history)
                    .children(self.render_webhook_calls(theme, cx))
            }
        };
        if let Some(error) = self.draft.as_ref().and_then(|d| d.error.clone()) {
            column = column.child(widgets::error_strip(theme, error));
        }
        column
    }

    fn detail_tab(
        &mut self,
        theme: &Theme,
        tab: DetailTab,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.draft.as_ref().is_some_and(|d| d.tab == tab);
        let key = if tab == DetailTab::Settings {
            "settings"
        } else {
            "history"
        };
        widgets::section_tab(
            theme,
            selected,
            if selected { 1.0 } else { 0.0 },
            SharedString::from(format!("automation-tab-{key}")),
            SharedString::from(format!("automation-tab-hover-{key}")),
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, _, cx| {
            page.edit(|d| d.tab = tab, cx);
            if tab == DetailTab::History
                && let Some(id) = page.draft.as_ref().and_then(|d| d.id()).map(str::to_string)
            {
                page.load_runs(&id, cx);
            }
        }))
        .child(label)
        .into_any_element()
    }

    fn render_settings(
        &mut self,
        theme: &Theme,
        mut column: gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        column = column.child(section(theme, "Triggers", self.render_triggers(theme, cx)));
        if self.draft.as_ref().is_some_and(Draft::messages) {
            // H8: the message and whom it goes to; tools and permissions are
            // the session's own (`message`).
            column = column.child(section(theme, "Message", self.render_message(theme, cx)));
            column = column.children(self.render_unheld(theme, cx));
            return column.child(self.render_more(theme, cx));
        }
        column = column.child(section(
            theme,
            "Agent instructions",
            self.render_instructions(theme, cx),
        ));
        column = column.child(self.render_profile_warnings(theme, cx));
        column = column.children(self.render_unheld(theme, cx));
        column = column.child(section(theme, "Tools", self.render_tools(theme, cx)));
        column.child(self.render_more(theme, cx))
    }

    fn render_triggers(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let count = self.draft.as_ref().map(|d| d.triggers.len()).unwrap_or(0);
        let next = self
            .draft
            .as_ref()
            .and_then(|d| d.id())
            .and_then(|id| self.view_of(id))
            .and_then(|v| v.next_run_at);
        let mut card = widgets::section_card(theme).mt(px(0.0));
        if count == 0 {
            card = card.child(
                block_row(theme, true)
                    .child(glyphs::glyph(icons::ACTION_PLAY, theme.text_muted, 16.0))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Runs only when you press Test or Run now"),
                    ),
            );
        }
        for ix in 0..count {
            card = card.child(self.render_trigger_row(
                theme,
                ix,
                if ix == 0 { next } else { None },
                cx,
            ));
        }
        let mut add = add_row(theme, "automation-add-trigger", "Add trigger")
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|page, _, _, _| page.selects.add_trigger.note_trigger_press()),
            )
            .on_click(
                cx.listener(|page, _, _, cx| page.toggle_menu(|p| &mut p.selects.add_trigger, cx)),
            );
        if self.selects.add_trigger.get().is_some() {
            let mut items: Vec<(&'static str, &str, &'static str)> = vec![
                ("schedule", "Scheduled", icons::CLOCK_CIRCLE),
                ("opened", "Pull request opened", icons::GITHUB_MARK),
                ("pushed", "Pull request updated", icons::GITHUB_MARK),
                (
                    "ci_failed",
                    "CI failed on a pull request",
                    icons::GITHUB_MARK,
                ),
                (
                    "review",
                    "Review comment on a pull request",
                    icons::GITHUB_MARK,
                ),
                ("branch", "Branch updated", icons::GIT_BRANCH),
                ("tag", "Tag created", icons::TAG),
                ("linear", "Linear issue created", icons::LINEAR_MARK),
                ("folder", "File added to a folder", icons::FOLDER_WITH_FILES),
                ("automation", "After another automation", icons::RETURN),
            ];
            // H15: only where the engine takes them.
            if self.webhooks_offered() {
                items.push(("webhook", "Webhook called", icons::GLOBE));
            }
            let popup = theme.for_popup();
            let mut menu =
                widgets::select_menu(&popup)
                    .w(px(290.0))
                    .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                        page.close_menu(|p| &mut p.selects.add_trigger, cx)
                    }));
            for (key, label, path) in items {
                menu = menu.child(
                    popover::menu_row(&popup, false, format!("add-trigger-{key}"))
                        .id(SharedString::from(format!("add-trigger-{key}")))
                        .on_click(cx.listener(move |page, _, _, cx| page.add_trigger(key, cx)))
                        .child(glyphs::glyph(path, popup.text_muted, 15.0))
                        .child(label.to_string()),
                );
            }
            add = add.child(widgets::dropdown_start(
                "automation-add-trigger-menu",
                menu,
                self.selects.add_trigger.closing_since(),
                20.0,
            ));
        }
        card.child(block_row(theme, false).child(add))
            .into_any_element()
    }

    fn render_trigger_row(
        &mut self,
        theme: &Theme,
        ix: usize,
        next: Option<chrono::DateTime<chrono::Utc>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.selects.row(ix);
        let Some(row) = self.draft.as_ref().and_then(|d| d.triggers.get(ix)) else {
            return div().into_any_element();
        };
        let kind = row.kind;
        if kind == RowKind::Webhook {
            return self.render_webhook_row(theme, ix, cx);
        }
        let preset = row.preset;
        let time = row.time.clone();
        let minute = row.minute;
        let days = row.days.clone();
        let day_of_month = row.day_of_month;
        let tz = row.tz.clone();
        let events = row.events.clone();
        let scope = row.scope;
        let git_event = row.git_event;
        let (at, cron, pattern) = (row.at.clone(), row.cron.clone(), row.pattern.clone());
        let (team, project) = (row.team.clone(), row.project.clone());
        let folder = row.folder.clone();
        let (upstream, results) = (row.upstream.clone(), row.results.clone());
        let mut extra: Option<AnyElement> = None;
        let mut line = block_row(theme, ix == 0).flex_wrap();
        fn set(
            page: &mut AutomationsPage,
            ix: usize,
            f: impl FnOnce(&mut TriggerRow),
            cx: &mut Context<AutomationsPage>,
        ) {
            page.edit(
                |d| {
                    if let Some(row) = d.triggers.get_mut(ix) {
                        f(row);
                    }
                },
                cx,
            )
        }
        match kind {
            RowKind::Schedule => {
                line = line.child(glyphs::glyph(icons::CLOCK_CIRCLE, theme.text_muted, 16.0));
                let preset_ix = PRESETS.iter().position(|(p, _)| *p == preset).unwrap_or(1);
                line = line.child(
                    widgets::select(
                        format!("trigger-{ix}-preset"),
                        "Repeat",
                        theme,
                        move |p: &mut Self| &mut p.selects.row(ix).preset,
                    )
                    .options(
                        PRESETS.iter().map(|(_, l)| widgets::SelectOption::new(*l)),
                        preset_ix,
                    )
                    .menu_width(180.0)
                    .open_rightward()
                    .on_select(move |page, choice, _, cx| {
                        set(page, ix, |r| r.preset = PRESETS[choice].0, cx)
                    })
                    .render(&self.selects.rows[ix].preset, cx),
                );
                match preset {
                    SchedulePreset::Hourly => {
                        let selected = usize::from(minute / 5).min(11);
                        line = line.child(quiet_text(theme, "at minute")).child(
                            widgets::select(
                                format!("trigger-{ix}-minute"),
                                "Minute",
                                theme,
                                move |p: &mut Self| &mut p.selects.row(ix).time,
                            )
                            .options(
                                (0..12)
                                    .map(|i| widgets::SelectOption::new(format!(":{:02}", i * 5))),
                                selected,
                            )
                            .menu_width(100.0)
                            .open_rightward()
                            .on_select(move |page, choice, _, cx| {
                                set(page, ix, |r| r.minute = (choice * 5) as u8, cx)
                            })
                            .render(&self.selects.rows[ix].time, cx),
                        );
                    }
                    SchedulePreset::Cron => {
                        line = line.child(
                            popover::dialog_field(cron.into_any_element())
                                .w(px(180.0))
                                .font_family(theme.font_mono.clone()),
                        );
                    }
                    SchedulePreset::Once => {
                        line = line
                            .child(quiet_text(theme, "on"))
                            .child(popover::dialog_field(at.into_any_element()).w(px(180.0)));
                    }
                    _ => {
                        if preset == SchedulePreset::Monthly {
                            line = line.child(quiet_text(theme, "on day")).child(
                                widgets::select(
                                    format!("trigger-{ix}-dom"),
                                    "Day",
                                    theme,
                                    move |p: &mut Self| &mut p.selects.row(ix).day,
                                )
                                .options(
                                    (1..=28).map(|d| widgets::SelectOption::new(d.to_string())),
                                    usize::from(day_of_month.clamp(1, 28) - 1),
                                )
                                .menu_width(90.0)
                                .open_rightward()
                                .on_select(move |page, choice, _, cx| {
                                    set(page, ix, |r| r.day_of_month = choice as u8 + 1, cx)
                                })
                                .render(&self.selects.rows[ix].day, cx),
                            );
                        }
                        let mut times = half_hours();
                        if !times.contains(&time) {
                            times.insert(0, time.clone());
                        }
                        let selected = times.iter().position(|t| *t == time).unwrap_or(18);
                        let options = times.clone();
                        line = line.child(quiet_text(theme, "at")).child(
                            widgets::select(
                                format!("trigger-{ix}-time"),
                                "Time",
                                theme,
                                move |p: &mut Self| &mut p.selects.row(ix).time,
                            )
                            .options(
                                times.iter().map(|t| widgets::SelectOption::new(t.clone())),
                                selected,
                            )
                            .menu_width(110.0)
                            .open_rightward()
                            .on_select(move |page, choice, _, cx| {
                                let value = options[choice].clone();
                                set(page, ix, |r| r.time = value, cx)
                            })
                            .render(&self.selects.rows[ix].time, cx),
                        );
                    }
                }
                if preset == SchedulePreset::Weekly {
                    let mut chips = div().flex().flex_row().gap(px(3.0));
                    for day in Weekday::ALL {
                        let on = days.contains(&day);
                        chips = chips.child(
                            day_chip(theme, &day.short_name()[..1], on)
                                .id(SharedString::from(format!(
                                    "trigger-{ix}-day-{}",
                                    day.short_name()
                                )))
                                .tooltip(widgets::text_tooltip(day.short_name()))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    set(
                                        page,
                                        ix,
                                        |r| {
                                            if !r.days.remove(&day) {
                                                r.days.insert(day);
                                            }
                                            if r.days.is_empty() {
                                                r.days.insert(day);
                                            }
                                        },
                                        cx,
                                    )
                                })),
                        );
                    }
                    line = line.child(chips);
                }
                line = line.child(quiet_text(theme, &tz));
                if let Some(next) = next {
                    line = line.child(quiet_text(theme, &format!("· next {}", super::when(next))));
                }
            }
            RowKind::Pr => {
                line = line.child(glyphs::glyph(icons::GITHUB_MARK, theme.text_muted, 16.0));
                let first = events.first().copied().unwrap_or(PrEvent::Opened);
                let event_ix = PR_EVENTS.iter().position(|e| *e == first).unwrap_or(0);
                let mut options: Vec<widgets::SelectOption> = PR_EVENTS
                    .iter()
                    .map(|e| widgets::SelectOption::new(glyphs::pr_event_label(*e)))
                    .collect();
                let combined = events.len() > 1;
                if combined {
                    let label: Vec<&str> =
                        events.iter().map(|e| glyphs::pr_event_label(*e)).collect();
                    options.insert(0, widgets::SelectOption::new(label.join(" or ")));
                }
                line = line.child(
                    widgets::select(
                        format!("trigger-{ix}-event"),
                        "Event",
                        theme,
                        move |p: &mut Self| &mut p.selects.row(ix).event,
                    )
                    .options(options, if combined { 0 } else { event_ix })
                    .menu_width(250.0)
                    .open_rightward()
                    .on_select(move |page, choice, _, cx| {
                        let choice = if combined {
                            choice.checked_sub(1)
                        } else {
                            Some(choice)
                        };
                        if let Some(choice) = choice {
                            set(page, ix, |r| r.events = vec![PR_EVENTS[choice]], cx)
                        }
                    })
                    .render(&self.selects.rows[ix].event, cx),
                );
                let scope_ix = PR_SCOPES.iter().position(|(s, _)| *s == scope).unwrap_or(0);
                line = line.child(quiet_text(theme, "on")).child(
                    widgets::select(
                        format!("trigger-{ix}-scope"),
                        "Whose",
                        theme,
                        move |p: &mut Self| &mut p.selects.row(ix).scope,
                    )
                    .options(
                        PR_SCOPES
                            .iter()
                            .map(|(_, l)| widgets::SelectOption::new(*l)),
                        scope_ix,
                    )
                    .menu_width(230.0)
                    .open_rightward()
                    .on_select(move |page, choice, _, cx| {
                        set(page, ix, |r| r.scope = PR_SCOPES[choice].0, cx)
                    })
                    .render(&self.selects.rows[ix].scope, cx),
                );
                if scope == PrScope::Anyone {
                    line = line.child(
                        div()
                            .text_color(theme.warning)
                            .text_size(crate::typography::ui_rems(12.0))
                            .child("Strangers can start runs"),
                    );
                }
            }
            RowKind::Linear => {
                let (path, tint) = glyphs::tool("linear", theme);
                line = line.child(glyphs::glyph(path, tint.unwrap_or(theme.text_muted), 16.0));
                let (row_line, form) =
                    self.render_linear_controls(theme, ix, line, team, project, cx);
                line = row_line;
                extra = form;
            }
            RowKind::Automation => {
                line = line.child(glyphs::glyph(icons::RETURN, theme.text_muted, 16.0));
                let own = self.draft.as_ref().and_then(|d| d.id()).map(str::to_string);
                // This device's other automations, by name.
                let choices: Vec<(String, String)> = self
                    .snapshot
                    .as_ref()
                    .map(|s| {
                        s.automations
                            .iter()
                            .filter(|v| Some(&v.automation.id) != own.as_ref())
                            .map(|v| (v.automation.id.clone(), v.automation.name.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                let found = choices.iter().position(|(id, _)| *id == upstream);
                let broken = found.is_none();
                let mut options: Vec<widgets::SelectOption> = choices
                    .iter()
                    .map(|(_, name)| widgets::SelectOption::new(name.clone()))
                    .collect();
                if broken {
                    options.insert(
                        0,
                        widgets::SelectOption::new(if upstream.is_empty() {
                            "Pick an automation"
                        } else {
                            "Deleted automation"
                        }),
                    );
                }
                let ids: Vec<String> = choices.into_iter().map(|(id, _)| id).collect();
                line = line.child(quiet_text(theme, "After")).child(
                    widgets::select(
                        format!("trigger-{ix}-upstream"),
                        "Automation",
                        theme,
                        move |p: &mut Self| &mut p.selects.row(ix).upstream,
                    )
                    .options(options, found.unwrap_or(0))
                    .menu_width(240.0)
                    .open_rightward()
                    .on_select(move |page, choice, _, cx| {
                        let choice = if broken {
                            choice.checked_sub(1)
                        } else {
                            Some(choice)
                        };
                        if let Some(id) = choice.and_then(|c| ids.get(c)).cloned() {
                            set(page, ix, |r| r.upstream = id, cx)
                        }
                    })
                    .render(&self.selects.rows[ix].upstream, cx),
                );
                let preset = CHAIN_RESULTS
                    .iter()
                    .position(|(o, _)| *o == results.as_slice());
                let mut options: Vec<widgets::SelectOption> = CHAIN_RESULTS
                    .iter()
                    .map(|(_, l)| widgets::SelectOption::new(*l))
                    .collect();
                let custom = preset.is_none();
                if custom {
                    let words: Vec<String> =
                        results.iter().map(|o| o.label().to_lowercase()).collect();
                    options.insert(
                        0,
                        widgets::SelectOption::new(format!("finishes: {}", words.join(" or "))),
                    );
                }
                line = line.child(
                    widgets::select(
                        format!("trigger-{ix}-results"),
                        "Result",
                        theme,
                        move |p: &mut Self| &mut p.selects.row(ix).results,
                    )
                    .options(options, preset.unwrap_or(0))
                    .menu_width(200.0)
                    .open_rightward()
                    .on_select(move |page, choice, _, cx| {
                        let choice = if custom {
                            choice.checked_sub(1)
                        } else {
                            Some(choice)
                        };
                        if let Some((outcomes, _)) = choice.and_then(|c| CHAIN_RESULTS.get(c)) {
                            set(page, ix, |r| r.results = outcomes.to_vec(), cx)
                        }
                    })
                    .render(&self.selects.rows[ix].results, cx),
                );
                if broken && !upstream.is_empty() {
                    line = line.child(
                        div()
                            .text_color(theme.danger)
                            .text_size(crate::typography::ui_rems(12.0))
                            .child("The automation it followed was deleted"),
                    );
                }
            }
            RowKind::Webhook => {}
            RowKind::Folder => {
                line = line
                    .child(glyphs::glyph(
                        icons::FOLDER_WITH_FILES,
                        theme.text_muted,
                        16.0,
                    ))
                    .child(quiet_text(theme, "File added to"))
                    .child(
                        popover::dialog_field(folder.into_any_element())
                            .w(px(220.0))
                            .font_family(theme.font_mono.clone()),
                    )
                    .child(quiet_text(theme, "named"))
                    .child(popover::dialog_field(pattern.into_any_element()).w(px(120.0)));
            }
            RowKind::Git => {
                let tag = git_event == GitEvent::TagCreated;
                line = line.child(glyphs::glyph(
                    if tag { icons::TAG } else { icons::GIT_BRANCH },
                    theme.text_muted,
                    16.0,
                ));
                line = line.child(
                    widgets::select(
                        format!("trigger-{ix}-git"),
                        "Git event",
                        theme,
                        move |p: &mut Self| &mut p.selects.row(ix).git,
                    )
                    .options(
                        [
                            widgets::SelectOption::new("Branch updated"),
                            widgets::SelectOption::new("Tag created"),
                        ],
                        usize::from(tag),
                    )
                    .menu_width(180.0)
                    .open_rightward()
                    .on_select(move |page, choice, _, cx| {
                        set(
                            page,
                            ix,
                            |r| {
                                r.git_event = if choice == 1 {
                                    GitEvent::TagCreated
                                } else {
                                    GitEvent::BranchUpdated
                                }
                            },
                            cx,
                        )
                    })
                    .render(&self.selects.rows[ix].git, cx),
                );
                line = line
                    .child(quiet_text(theme, if tag { "matching" } else { "named" }))
                    .child(popover::dialog_field(pattern.into_any_element()).w(px(180.0)));
            }
        }
        let line = line.child(div().flex_1()).child(remove_button(
            theme,
            format!("trigger-{ix}-remove"),
            cx.listener(move |page, _, _, cx| {
                page.edit(
                    |d| {
                        if ix < d.triggers.len() {
                            d.triggers.remove(ix);
                        }
                    },
                    cx,
                );
                if ix < page.selects.rows.len() {
                    page.selects.rows.remove(ix);
                }
            }),
        ));
        match extra {
            Some(extra) => div()
                .flex()
                .flex_col()
                .child(line)
                .child(extra)
                .into_any_element(),
            None => line.into_any_element(),
        }
    }

    /// "Issue created in [team] in [project]", or the Connect Linear form.
    fn render_linear_controls(
        &mut self,
        theme: &Theme,
        ix: usize,
        mut line: gpui::Div,
        team: Option<String>,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, Option<AnyElement>) {
        line = line.child(quiet_text(theme, "Issue created in"));
        let connected = self.linear_user().is_some();
        if connected {
            self.ensure_linear(cx);
        }
        let catalog = self.linear.clone().unwrap_or_default();
        // Teams: "Any team", then the catalog; a saved value not in it stays.
        let mut teams: Vec<(Option<String>, String)> = vec![(None, "any team".into())];
        teams.extend(
            catalog
                .teams
                .iter()
                .map(|(key, name)| (Some(key.clone()), name.clone())),
        );
        if let Some(t) = &team
            && !teams.iter().any(|(k, n)| {
                k.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(t)) || n.eq_ignore_ascii_case(t)
            })
        {
            teams.push((Some(t.clone()), t.clone()));
        }
        let team_ix = teams
            .iter()
            .position(|(k, n)| match (&team, k) {
                (None, None) => true,
                (Some(t), Some(k)) => k.eq_ignore_ascii_case(t) || n.eq_ignore_ascii_case(t),
                _ => false,
            })
            .unwrap_or(0);
        let team_values: Vec<Option<String>> = teams.iter().map(|(k, _)| k.clone()).collect();
        line = line.child(
            widgets::select(
                format!("trigger-{ix}-team"),
                "Team",
                theme,
                move |p: &mut Self| &mut p.selects.row(ix).team,
            )
            .options(
                teams
                    .iter()
                    .map(|(_, n)| widgets::SelectOption::new(n.clone())),
                team_ix,
            )
            .menu_width(220.0)
            .open_rightward()
            .on_select(move |page, choice, _, cx| {
                let value = team_values.get(choice).cloned().flatten();
                page.edit(
                    |d| {
                        if let Some(r) = d.triggers.get_mut(ix) {
                            r.team = value;
                        }
                    },
                    cx,
                )
            })
            .render(&self.selects.rows[ix].team, cx),
        );
        let mut projects: Vec<Option<String>> = vec![None];
        projects.extend(catalog.projects.iter().cloned().map(Some));
        if let Some(p) = &project
            && !projects.iter().flatten().any(|n| n.eq_ignore_ascii_case(p))
        {
            projects.push(Some(p.clone()));
        }
        let project_ix = projects
            .iter()
            .position(|p| match (&project, p) {
                (None, None) => true,
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            })
            .unwrap_or(0);
        let project_values = projects.clone();
        line = line.child(quiet_text(theme, "in")).child(
            widgets::select(
                format!("trigger-{ix}-linear-project"),
                "Project",
                theme,
                move |p: &mut Self| &mut p.selects.row(ix).project,
            )
            .options(
                projects.iter().map(|p| {
                    widgets::SelectOption::new(p.clone().unwrap_or_else(|| "any project".into()))
                }),
                project_ix,
            )
            .menu_width(240.0)
            .open_rightward()
            .on_select(move |page, choice, _, cx| {
                let value = project_values.get(choice).cloned().flatten();
                page.edit(
                    |d| {
                        if let Some(r) = d.triggers.get_mut(ix) {
                            r.project = value;
                        }
                    },
                    cx,
                )
            })
            .render(&self.selects.rows[ix].project, cx),
        );
        if let Some(user) = self.linear_user().map(str::to_string) {
            line = line
                .child(quiet_text(theme, &format!("· as {user}")))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "trigger-{ix}-linear-disconnect"
                        )))
                        .cursor_pointer()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_faint)
                        .hover(|s| s.text_color(theme.danger))
                        .on_click(cx.listener(|page, _, _, cx| page.disconnect_linear(cx)))
                        .child("Disconnect"),
                );
            return (line, None);
        }
        line = line.child(
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.warning)
                .child("Needs Linear"),
        );
        let can_sign_in = self.linear_sign_in_available();
        let waiting = self.linear_waiting;
        let use_key = self.linear_use_key || !can_sign_in;
        let connecting = self.linear_connecting;
        let mut form = div()
            .ml(px(42.0))
            .mr(px(16.0))
            .mb(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0));
        if can_sign_in {
            let (path, tint) = glyphs::tool("linear", theme);
            let button = if waiting {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text_muted)
                            .child("Waiting for you to approve in Linear, in your browser…"),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                            .id(SharedString::from(format!("trigger-{ix}-linear-cancel")))
                            .on_click(cx.listener(|page, _, _, cx| page.cancel_linear_sign_in(cx))),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        widgets::action_button(theme, widgets::ActionTone::Solid)
                            .id(SharedString::from(format!("trigger-{ix}-linear-sign-in")))
                            .on_click(cx.listener(|page, _, _, cx| page.sign_in_linear(cx)))
                            .child(glyphs::glyph(path, tint.unwrap_or(theme.on_solid), 14.0))
                            .child("Connect with Linear"),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("trigger-{ix}-linear-use-key")))
                            .cursor_pointer()
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text_muted)
                            .hover(|s| s.text_color(theme.text))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.linear_use_key = !page.linear_use_key;
                                cx.notify();
                            }))
                            .child(if use_key {
                                "Hide the API key option"
                            } else {
                                "Use an API key instead"
                            }),
                    )
                    .into_any_element()
            };
            form = form
                .child(meta(
                    theme,
                    "Sign in with Linear in your browser. Halterio then checks Linear every two minutes for new issues.",
                ))
                .child(button);
        }
        if use_key {
            form = form
                .child(meta(
                    theme,
                    "Create a personal API key in Linear under Settings → Security & access, and paste it here. It stays on this device.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().child(popover::dialog_field(
                            self.linear_key.clone().into_any_element(),
                        )))
                        .child(
                            widgets::text_action(
                                theme,
                                if can_sign_in {
                                    widgets::ActionTone::Filled
                                } else {
                                    widgets::ActionTone::Solid
                                },
                                if connecting { "Connecting…" } else { "Connect" },
                            )
                            .id(SharedString::from(format!("trigger-{ix}-linear-connect")))
                            .when(!connecting, |b| {
                                b.on_click(cx.listener(|page, _, _, cx| page.connect_linear(cx)))
                            }),
                        ),
                );
        }
        (line, Some(form.into_any_element()))
    }

    fn render_instructions(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.draft.as_ref() else {
            return div().into_any_element();
        };
        let prompt = d.prompt.clone();
        let harness = d.form.action.harness;
        let model = d.form.action.model.clone();
        let profile_ix = d.profile_ix();
        let models = self.models.get(&harness).cloned().unwrap_or_default();
        self.ensure_models(harness, cx);

        let harness_ix = HARNESSES.iter().position(|h| *h == harness).unwrap_or(0);
        let holds = HARNESSES.map(|h| self.holds_level(h));
        let harness_select =
            widgets::select("automation-harness", "Agent", theme, |p: &mut Self| {
                &mut p.selects.harness
            })
            .options(
                HARNESSES.iter().zip(holds).map(|(h, holds)| {
                    let h = *h;
                    let (path, tint) = crate::pickers::harness_brand_icon(h);
                    let tint = tint.unwrap_or(theme.text);
                    let option = widgets::SelectOption::new(harness_label(h)).leading(move || {
                        icons::icon(path)
                            .size(px(14.0))
                            .text_color(tint)
                            .into_any_element()
                    });
                    if holds {
                        option
                    } else {
                        option.detail("full access only")
                    }
                }),
                harness_ix,
            )
            .menu_width(250.0)
            .open_rightward()
            .on_select(|page, ix, _, cx| {
                page.edit(
                    |d| {
                        d.form.action.harness = HARNESSES[ix];
                        d.form.action.model = None;
                    },
                    cx,
                )
            })
            .render(&self.selects.harness, cx);
        let mut model_options = vec![widgets::SelectOption::new("Default model")];
        model_options.extend(
            models
                .iter()
                .map(|m| widgets::SelectOption::new(m.label.clone())),
        );
        let mut model_ix = model
            .as_ref()
            .and_then(|id| models.iter().position(|m| m.id == *id))
            .map(|i| i + 1)
            .unwrap_or(0);
        if let Some(id) = model.as_ref().filter(|_| model_ix == 0) {
            model_options.push(widgets::SelectOption::new(id.clone()));
            model_ix = model_options.len() - 1;
        }
        let model_ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
        let model_select = widgets::select("automation-model", "Model", theme, |p: &mut Self| {
            &mut p.selects.model
        })
        .options(model_options, model_ix)
        .menu_width(260.0)
        .open_rightward()
        .on_select(move |page, ix, _, cx| {
            let chosen = ix.checked_sub(1).and_then(|i| model_ids.get(i).cloned());
            if ix == 0 || chosen.is_some() {
                page.edit(|d| d.form.action.model = chosen, cx)
            }
        })
        .render(&self.selects.model, cx);
        let profile_select = widgets::select(
            "automation-profile",
            "Permissions",
            theme,
            |p: &mut Self| &mut p.selects.profile,
        )
        .options(
            PROFILES.iter().map(|(checkout, sandbox, label, detail)| {
                let path = match (checkout, sandbox) {
                    (_, SandboxLevel::DangerFullAccess) => icons::DANGER_TRIANGLE,
                    (CheckoutMode::Worktree, _) => icons::WORKTREE,
                    _ => icons::FOLDER,
                };
                let tint = theme.text_muted;
                widgets::SelectOption::new(*label)
                    .leading(move || {
                        icons::icon(path)
                            .size(px(14.0))
                            .text_color(tint)
                            .into_any_element()
                    })
                    .detail(*detail)
            }),
            profile_ix,
        )
        .menu_width(360.0)
        .on_select(|page, ix, _, cx| {
            let (checkout, sandbox, _, _) = PROFILES[ix];
            page.edit(
                |d| {
                    d.form.action.checkout = checkout;
                    d.form.action.sandbox = Some(sandbox);
                    d.form.action.auto_approve = Some(true);
                    d.confirm_full_access = false;
                },
                cx,
            )
        })
        .render(&self.selects.profile, cx);
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                div()
                    .px(px(16.0))
                    .pt(px(14.0))
                    .pb(px(6.0))
                    .min_h(px(150.0))
                    .child(prompt),
            )
            .child(
                div()
                    .px(px(10.0))
                    .pb(px(10.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .child(harness_select)
                    .child(model_select)
                    .child(div().flex_1())
                    .child(profile_select),
            )
            .into_any_element()
    }

    fn render_profile_warnings(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.draft.as_ref() else {
            return div().into_any_element();
        };
        let action = &d.form.action;
        let sandbox = action.effective_sandbox();
        let mut out = div().flex().flex_col();
        if let Some(warning) = self.older_engine_warning(action) {
            out = out.child(widgets::warning_strip(theme, warning));
        }
        if sandbox == SandboxLevel::DangerFullAccess {
            let confirmed = d.confirm_full_access;
            out = out.child(
                widgets::warning_strip(
                    theme,
                    "Unattended, the agent can change anything on this computer.",
                )
                .child(div().flex_1())
                .child(
                    div()
                        .id("automation-confirm-full")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.edit(|d| d.confirm_full_access = !d.confirm_full_access, cx)
                        }))
                        .child(widgets::toggle_switch(
                            theme,
                            confirmed,
                            "automation-confirm-full",
                        ))
                        .child("I understand"),
                ),
            );
        }
        out.into_any_element()
    }

    fn render_tools(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.draft.as_ref() else {
            return div().into_any_element();
        };
        let memory = d.form.memory;
        let saved = d.saved;
        let memory_open = d.memory_open && saved && memory;
        let count = d.tools.len();
        let mut card = widgets::section_card(theme).mt(px(0.0));
        card = card.child(
            block_row(theme, true)
                .child(glyphs::tile(
                    theme,
                    icons::AUTOMATION_BOOKMARK,
                    glyphs::tool("memory", theme).1,
                    28.0,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(widgets::row_title(theme, "Memories"))
                        .child(meta(
                            theme,
                            "Notes it keeps between runs, so it doesn’t repeat itself",
                        )),
                )
                .when(memory && saved, |row| {
                    row.child(
                        widgets::text_action(
                            theme,
                            widgets::ActionTone::Filled,
                            if memory_open { "Close" } else { "Manage" },
                        )
                        .id("automation-memory-manage")
                        .on_click(cx.listener(|page, _, _, cx| {
                            let id = page.draft.as_ref().and_then(|d| d.id()).map(str::to_string);
                            page.edit(|d| d.memory_open = !d.memory_open, cx);
                            if let Some(id) = id
                                && page.memory_for.as_deref() != Some(id.as_str())
                            {
                                page.load_memory(&id, cx);
                            }
                        })),
                    )
                })
                .child(
                    div()
                        .id("automation-memory-toggle")
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.edit(|d| d.form.memory = !d.form.memory, cx)
                        }))
                        .child(widgets::toggle_switch(theme, memory, "automation-memory")),
                ),
        );
        if memory_open {
            let id = self
                .draft
                .as_ref()
                .and_then(|d| d.id())
                .unwrap_or_default()
                .to_string();
            let save_id = id.clone();
            card = card.child(
                div()
                    .ml(px(54.0))
                    .mr(px(16.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(popover::dialog_field(
                        div()
                            .h(px(110.0))
                            .overflow_hidden()
                            .child(self.memory.clone())
                            .into_any_element(),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Clear")
                                    .id("automation-memory-clear")
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.save_memory(&id, true, cx)
                                    })),
                            )
                            .child(
                                widgets::text_action(
                                    theme,
                                    widgets::ActionTone::Filled,
                                    "Save notes",
                                )
                                .id("automation-memory-save")
                                .on_click(cx.listener(
                                    move |page, _, _, cx| page.save_memory(&save_id, false, cx),
                                )),
                            ),
                    ),
            );
        }
        for ix in 0..count {
            card = card.child(self.render_tool_row(theme, ix, cx));
        }
        let mut add = add_row(theme, "automation-add-tool", "Add tool or MCP")
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|page, _, _, _| page.selects.add_tool.note_trigger_press()),
            )
            .on_click(
                cx.listener(|page, _, _, cx| page.toggle_menu(|p| &mut p.selects.add_tool, cx)),
            );
        if self.selects.add_tool.get().is_some() {
            let popup = theme.for_popup();
            let mut menu = widgets::select_menu(&popup).w(px(330.0)).on_mouse_down_out(
                cx.listener(|page, _, _, cx| page.close_menu(|p| &mut p.selects.add_tool, cx)),
            );
            let entries = TOOL_PRESETS
                .iter()
                .map(|p| (p.id, p.name, p.description))
                .chain(std::iter::once((
                    "custom",
                    "Custom MCP server",
                    "Any stdio server, by its command",
                )));
            for (id, name, description) in entries {
                let (path, tint) = glyphs::tool(id, theme);
                menu = menu.child(
                    popover::menu_row(&popup, false, format!("add-tool-{id}"))
                        .id(SharedString::from(format!("add-tool-{id}")))
                        .on_click(cx.listener(move |page, _, _, cx| page.add_tool(id, cx)))
                        .child(glyphs::tile(&popup, path, tint, 28.0))
                        .child(
                            div().flex().flex_col().child(name).child(
                                div()
                                    .text_size(crate::typography::ui_rems(11.5))
                                    .text_color(popup.text_muted)
                                    .child(description),
                            ),
                        ),
                );
            }
            add = add.child(widgets::dropdown_start(
                "automation-add-tool-menu",
                menu,
                self.selects.add_tool.closing_since(),
                20.0,
            ));
        }
        card.child(block_row(theme, false).child(add))
            .into_any_element()
    }

    fn render_tool_row(&mut self, theme: &Theme, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.draft.as_ref().and_then(|d| d.tools.get(ix)) else {
            return div().into_any_element();
        };
        let tool = row.tool.clone();
        let open = row.open;
        let custom = tool.kind == "custom";
        let preset = tool_preset(&tool.kind);
        let secrets: Vec<(String, Entity<ComposerInput>)> = row.secrets.clone();
        let (name_input, command_input) = (row.name.clone(), row.command.clone());
        let typed = secrets
            .iter()
            .all(|(_, e)| !e.read(cx).text().trim().is_empty());
        let ready = if custom {
            !command_input.read(cx).text().trim().is_empty()
                && !name_input.read(cx).text().trim().is_empty()
        } else {
            tool.ready || typed
        };
        let (path, tint) = glyphs::tool(&tool.kind, theme);
        let label = if custom {
            let typed = name_input.read(cx).text().trim().to_string();
            if typed.is_empty() {
                "Custom MCP server".to_string()
            } else {
                typed
            }
        } else {
            tool.label()
        };
        let status: AnyElement = if ready {
            div()
                .flex_none()
                .px(px(7.0))
                .py(px(1.0))
                .rounded_full()
                .bg(theme.success.opacity(0.12))
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(theme.success)
                .child("Ready")
                .into_any_element()
        } else {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.warning)
                .child(if custom {
                    "Needs a name and command"
                } else {
                    "Needs a token"
                })
                .into_any_element()
        };
        let mut block = div().flex().flex_col().child(
            block_row(theme, false)
                .child(glyphs::tile(theme, path, tint, 28.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(widgets::row_title(theme, label))
                        .child(status),
                )
                .child(
                    widgets::text_action(
                        theme,
                        if ready {
                            widgets::ActionTone::Quiet
                        } else {
                            widgets::ActionTone::Filled
                        },
                        if open {
                            "Done"
                        } else if ready {
                            "Edit"
                        } else {
                            "Set up"
                        },
                    )
                    .id(SharedString::from(format!("tool-{ix}-setup")))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit(
                            |d| {
                                if let Some(t) = d.tools.get_mut(ix) {
                                    t.open = !t.open;
                                }
                            },
                            cx,
                        )
                    })),
                )
                .child(remove_button(
                    theme,
                    format!("tool-{ix}-remove"),
                    cx.listener(move |page, _, _, cx| {
                        page.edit(
                            |d| {
                                if ix < d.tools.len() {
                                    d.tools.remove(ix);
                                }
                            },
                            cx,
                        )
                    }),
                )),
        );
        if open {
            let mut form = div()
                .ml(px(54.0))
                .mr(px(16.0))
                .mb(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0));
            if let Some(preset) = preset {
                form = form.child(meta(theme, preset.help));
            }
            if custom {
                form = form
                    .child(field(
                        theme,
                        "Name",
                        popover::dialog_field(name_input.into_any_element()).into_any_element(),
                    ))
                    .child(field(
                        theme,
                        "Command",
                        popover::dialog_field(command_input.into_any_element())
                            .font_family(theme.font_mono.clone())
                            .into_any_element(),
                    ))
                    .child(meta(
                        theme,
                        "Its tools reach the agent as name__tool. Remote servers work through npx -y mcp-remote <url>.",
                    ));
            }
            let has_secrets = !secrets.is_empty();
            for (key, entity) in secrets {
                let label = preset
                    .and_then(|p| p.secrets.iter().find(|s| s.key == key))
                    .map(|s| s.label.to_string())
                    .unwrap_or(key.clone());
                form = form.child(field(
                    theme,
                    &label,
                    popover::dialog_field(entity.into_any_element()).into_any_element(),
                ));
            }
            if has_secrets {
                form = form.child(meta(
                    theme,
                    "Kept on this device, readable by you alone, and never shown again. Save to apply.",
                ));
            }
            block = block.child(form);
        }
        block.into_any_element()
    }

    fn render_more(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.draft.as_ref() else {
            return div().into_any_element();
        };
        let open = d.more_open;
        let notify = d.form.delivery.notify;
        let preflight = d.preflight;
        let archive = d.form.delivery.auto_archive_no_action;
        let reschedule = d.form.allow_self_reschedule;
        let script = d.script.clone();
        let stop_when = (!d.triggers.is_empty()).then(|| d.stop_when.clone());
        let saved = d.saved;
        // A message goes into a session that stays: nothing to settle, and
        // no check before it (H8) unless it was saved with one (H14).
        let messages = d.messages();
        let checks = d.shows_check();
        let toggle = div()
            .id("automation-more-options")
            .mt(px(28.0))
            .px(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .text_size(crate::typography::ui_rems(13.0))
            .text_color(theme.text_muted)
            .hover(|s| s.text_color(theme.text))
            .on_click(cx.listener(|page, _, _, cx| page.edit(|d| d.more_open = !d.more_open, cx)))
            .child(
                icons::icon(if open {
                    icons::ALT_ARROW_DOWN
                } else {
                    icons::ALT_ARROW_RIGHT
                })
                .size(px(13.0))
                .text_color(theme.text_muted),
            )
            .child("More options");
        if !open {
            return toggle.into_any_element();
        }
        let notify_ix = NOTIFY.iter().position(|(n, _)| *n == notify).unwrap_or(0);
        let notify_select =
            widgets::select("automation-notify", "Notify", theme, |p: &mut Self| {
                &mut p.selects.notify
            })
            .options(
                NOTIFY.iter().map(|(_, l)| widgets::SelectOption::new(*l)),
                notify_ix,
            )
            .menu_width(240.0)
            .on_select(|page, ix, _, cx| page.edit(|d| d.form.delivery.notify = NOTIFY[ix].0, cx))
            .render(&self.selects.notify, cx);
        let preflight_ix = PREFLIGHTS
            .iter()
            .position(|(p, _)| *p == preflight)
            .unwrap_or(0);
        let preflight_select = widgets::select(
            "automation-preflight",
            "Before it runs",
            theme,
            |p: &mut Self| &mut p.selects.preflight,
        )
        .options(
            PREFLIGHTS
                .iter()
                .map(|(_, l)| widgets::SelectOption::new(*l)),
            preflight_ix,
        )
        .menu_width(270.0)
        .on_select(|page, ix, _, cx| page.edit(|d| d.preflight = PREFLIGHTS[ix].0, cx))
        .render(&self.selects.preflight, cx);
        let mut card = widgets::section_card(theme)
            .mt(px(10.0))
            .child(option_row(
                theme,
                true,
                "Notify me",
                "Desktop banners. A question always notifies.",
                notify_select.into_any_element(),
            ))
            .when(checks, |card| {
                card.child(option_row(
                    theme,
                    false,
                    "Before it runs",
                    "A check that costs no agent tokens",
                    preflight_select.into_any_element(),
                ))
            });
        if preflight == PreflightForm::Script && checks {
            card = card.child(
                block_row(theme, false).child(
                    div().flex_1().child(
                        popover::dialog_field(script.into_any_element())
                            .font_family(theme.font_mono.clone()),
                    ),
                ),
            );
        }
        if preflight != PreflightForm::None && saved && checks {
            card = card.child(
                block_row(theme, false).child(div().flex_1()).child(
                    widgets::text_action(theme, widgets::ActionTone::Filled, "Try the check")
                        .id("automation-test-preflight")
                        .on_click(cx.listener(|page, _, _, cx| {
                            if let Some(Ok(a)) = page.draft.as_ref().map(|d| d.to_automation(cx)) {
                                page.test_preflight(a, cx);
                            }
                        })),
                ),
            );
        }
        if !messages {
            card = card.child(switch_option(
                theme,
                "automation-archive",
                "Settle runs with nothing to do",
                "Their clean worktree goes too",
                archive,
                cx,
                |d| {
                    d.form.delivery.auto_archive_no_action = !d.form.delivery.auto_archive_no_action
                },
            ));
        }
        card = card
            .child(switch_option(
                theme,
                "automation-reschedule",
                "Let a run move the next run",
                "And nothing else about the automation",
                reschedule,
                cx,
                |d| d.form.allow_self_reschedule = !d.form.allow_self_reschedule,
            ));
        // Only with a schedule or an event trigger: an on-demand automation
        // has nothing to stop.
        if let Some(stop_when) = stop_when {
            card = card
                .child(option_row(
                    theme,
                    false,
                    "Stop when",
                    "After each run, a model checks this against the run’s report. Once it’s met, the automation turns itself off.",
                    div().into_any_element(),
                ))
                .child(
                    div()
                        .mx(px(16.0))
                        .mt(px(-4.0))
                        .pb(px(12.0))
                        .child(popover::dialog_field(stop_when.into_any_element())),
                );
        }
        div()
            .flex()
            .flex_col()
            .child(toggle)
            .child(card)
            .into_any_element()
    }
}

// ---- pieces -------------------------------------------------------------------

/// A section: its label, then the block, a bit closer than settings pages.
fn section(theme: &Theme, label: &str, block: impl IntoElement) -> gpui::Div {
    div()
        .mt(px(26.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(widgets::section_label(theme, label.to_string()))
        .child(block)
}

fn separator(theme: &Theme) -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(14.0))
        .bg(theme.border)
        .into_any_element()
}

fn quiet_text(theme: &Theme, text: &str) -> AnyElement {
    div()
        .flex_none()
        .text_size(crate::typography::ui_rems(13.0))
        .text_color(theme.text_muted)
        .child(text.to_string())
        .into_any_element()
}

fn meta(theme: &Theme, text: &str) -> AnyElement {
    div()
        .mt(px(2.0))
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text_muted)
        .child(text.to_string())
        .into_any_element()
}

/// A row inside a block: icon, content, trailing controls.
fn block_row(theme: &Theme, first: bool) -> gpui::Div {
    div()
        .mx(px(16.0))
        .py(px(11.0))
        .min_h(px(52.0))
        .when(!first, |el| {
            el.border_t_1().border_color(widgets::row_divider(theme))
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .text_size(crate::typography::ui_rems(13.0))
        .text_color(theme.text)
}

/// "+ Add …" at the end of a block.
fn add_row(theme: &Theme, id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .text_color(theme.text_muted)
        .hover(|s| s.text_color(theme.text))
        .child(
            icons::icon(icons::PLUS)
                .size(px(16.0))
                .text_color(theme.text_muted),
        )
        .child(label)
}

fn field(theme: &Theme, label: &str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(control)
        .into_any_element()
}

fn option_row(
    theme: &Theme,
    first: bool,
    title: &str,
    description: &str,
    control: AnyElement,
) -> gpui::Div {
    block_row(theme, first)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(widgets::row_title(theme, title.to_string()))
                .child(meta(theme, description)),
        )
        .child(control)
}

fn switch_option(
    theme: &Theme,
    id: &'static str,
    title: &str,
    description: &str,
    on: bool,
    cx: &mut Context<AutomationsPage>,
    flip: impl Fn(&mut Draft) + 'static,
) -> gpui::Div {
    option_row(
        theme,
        false,
        title,
        description,
        div()
            .id(id)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.edit(&flip, cx)))
            .child(widgets::toggle_switch(theme, on, id))
            .into_any_element(),
    )
}

fn remove_button(
    theme: &Theme,
    id: String,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .flex_none()
        .size(px(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(theme.glass_hover()))
        .on_click(on_click)
        .child(
            icons::icon(icons::TRASH_BIN_MINIMALISTIC)
                .size(px(14.0))
                .text_color(theme.text_muted),
        )
        .into_any_element()
}

fn day_chip(theme: &Theme, label: &str, on: bool) -> gpui::Div {
    div()
        .size(px(24.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(crate::typography::ui_rems(11.5))
        .bg(if on { theme.solid } else { theme.wash(0.06) })
        .text_color(if on { theme.on_solid } else { theme.text_muted })
        .child(label.to_string())
}
