//! A bug's outcome (H20, docs/design/hive.md §10): one number it is trying to
//! move, how that number is measured, where it should get to and how many
//! turns a week it may spend on it.
//!
//! The bug proposes, the person decides, twice. First the measurement: the
//! exact command its host will run, and how often. That gives the baseline
//! without a turn. Then the goal: a target and a weekly budget in turns. Only
//! then does the bug work on it by itself.
//!
//! What the host acts on is its own file (`halterio_engine::hive_outcome`).
//! What is here is the copy it publishes, in the `hive-outcome:<chatId>`
//! row of the synced `preferences`, so every device can show it. The command
//! in that copy is for reading: a host never runs one it took from a row.
//!
//! The web app mirrors the words and the rules below and checks itself
//! against `outcome.golden.json`, which a test here writes.

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

/// Prefix of the `preferences` row that holds a bug's outcome.
pub const OUTCOME_PREFIX: &str = "hive-outcome:";

/// How long the pieces of a proposal may be, in characters.
pub const OUTCOME_TITLE_CHARS: usize = 60;
pub const OUTCOME_UNIT_CHARS: usize = 12;
pub const OUTCOME_WHY_CHARS: usize = 200;
pub const OUTCOME_COMMAND_CHARS: usize = 2_000;

/// How many measurements the row keeps, the newest last. A row is an index
/// entry (16 KiB an op at the edge): this is about 5 KB of it.
pub const MAX_POINTS: usize = 90;

/// The weekly budget when nobody says one, and the most it can be.
pub const DEFAULT_WEEKLY_TURNS: u32 = 60;
pub const MAX_WEEKLY_TURNS: u32 = 1_000;
/// What "Add 20 turns" adds, to this week only.
pub const ADD_TURNS: u32 = 20;

/// How long a measurement may take, in seconds.
pub const DEFAULT_MEASURE_SECS: u32 = 120;
pub const MAX_MEASURE_SECS: u32 = 600;

/// Measurements in a row that fail before the person is asked about it.
pub const FAILURES_BEFORE_ASKING: u32 = 3;

/// Which way is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Better {
    Lower,
    Higher,
}

/// How often the host measures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeasureEvery {
    Hour,
    #[default]
    Day,
    Week,
}

impl MeasureEvery {
    pub fn span(self) -> chrono::Duration {
        match self {
            Self::Hour => chrono::Duration::hours(1),
            Self::Day => chrono::Duration::days(1),
            Self::Week => chrono::Duration::days(7),
        }
    }

    /// "Measured every day".
    pub fn words(self) -> &'static str {
        match self {
            Self::Hour => "every hour",
            Self::Day => "every day",
            Self::Week => "every week",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutcomeStatus {
    /// The bug proposed it. Nothing runs until the person approves the
    /// measurement.
    Proposed,
    /// Measured, with no goal yet: the bug does no work for it.
    Tracking,
    /// The person set a target and a budget: the bug works on it.
    Active,
    /// A measurement met the target. Still measured, no more work.
    Reached,
    /// Written by a newer engine.
    #[serde(other)]
    Other,
}

/// One measurement.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutcomePoint {
    pub at: DateTime<Utc>,
    pub value: f64,
}

/// A bug's outcome, as its row holds it. One a bug.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HiveOutcome {
    pub session_id: String,
    /// New with each proposal: an answer names the one it was given to.
    pub id: String,
    /// What is measured: "Flaky failures a week".
    pub title: String,
    /// Shown after a value: "%", "ms", "failures".
    #[serde(default)]
    pub unit: Option<String>,
    pub better: Better,
    pub status: OutcomeStatus,
    /// How it is measured, in the bug's words.
    #[serde(default)]
    pub why: Option<String>,
    /// The command its host runs, for the person to read.
    pub command: String,
    #[serde(default)]
    pub every: MeasureEvery,
    #[serde(default = "default_secs")]
    pub timeout_secs: u32,
    pub proposed_at: DateTime<Utc>,
    /// The first measurement.
    #[serde(default)]
    pub baseline: Option<f64>,
    /// What the person set, or, before that, what the bug suggests
    /// ([`Self::suggested_target`]).
    #[serde(default)]
    pub target: Option<f64>,
    #[serde(default)]
    pub weekly_turns: Option<u32>,
    #[serde(default)]
    pub suggested_target: Option<f64>,
    #[serde(default)]
    pub suggested_weekly_turns: Option<u32>,
    /// The Monday the count below belongs to, on the host's calendar.
    #[serde(default)]
    pub week: Option<NaiveDate>,
    /// Turns spent this week that nobody typed: the bug's and its crew's.
    #[serde(default)]
    pub turns_used: u32,
    /// Added by the person to this week only.
    #[serde(default)]
    pub extra_turns: u32,
    /// The newest last, at most [`MAX_POINTS`].
    #[serde(default)]
    pub points: Vec<OutcomePoint>,
    /// Being measured now.
    #[serde(default)]
    pub measuring: bool,
    /// Why the last measurement failed, and how many in a row have.
    #[serde(default)]
    pub failure: Option<String>,
    #[serde(default)]
    pub failures: u32,
}

fn default_secs() -> u32 {
    DEFAULT_MEASURE_SECS
}

/// What an outcome waits on the person for. A view lists it with the bug's
/// "Needs you" lines, first, with the buttons of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutcomeAsk {
    /// "Review…" shows the command; "Track it" sends `ApproveHiveOutcome`,
    /// "No thanks" ends it.
    ApproveMeasure,
    /// It has a baseline: "Set goal…".
    SetGoal,
    /// "Add 20 turns", or it waits for Monday.
    BudgetSpent,
    /// "New target…" or "End outcome".
    Reached,
    /// "Measure again" or "End outcome".
    MeasureFailing,
}

impl HiveOutcome {
    pub fn latest(&self) -> Option<f64> {
        self.points.last().map(|point| point.value)
    }

    /// This week's budget, with what was added to it. `None` before the
    /// person set one.
    pub fn budget(&self) -> Option<u32> {
        self.weekly_turns
            .map(|turns| turns.saturating_add(self.extra_turns))
    }

    /// Whether the budget of the week `today` is in is spent. The count of
    /// another week is no count.
    pub fn budget_spent(&self, today: NaiveDate) -> bool {
        let used = if self.week == Some(week_of(today)) {
            self.turns_used
        } else {
            0
        };
        self.budget().is_some_and(|budget| used >= budget)
    }

    /// How many of this week's turns are left. `None` before the person set
    /// a budget.
    pub fn turns_left(&self, today: NaiveDate) -> Option<u32> {
        let used = if self.week == Some(week_of(today)) {
            self.turns_used
        } else {
            0
        };
        self.budget().map(|budget| budget.saturating_sub(used))
    }

    /// Whether `value` meets the target.
    pub fn met_by(&self, value: f64) -> bool {
        self.target.is_some_and(|target| match self.better {
            Better::Lower => value <= target,
            Better::Higher => value >= target,
        })
    }

    /// What it waits on the person for.
    pub fn ask(&self, today: NaiveDate) -> Option<OutcomeAsk> {
        match self.status {
            OutcomeStatus::Proposed => Some(OutcomeAsk::ApproveMeasure),
            OutcomeStatus::Other => None,
            _ if self.failures >= FAILURES_BEFORE_ASKING => Some(OutcomeAsk::MeasureFailing),
            OutcomeStatus::Tracking => self.baseline.map(|_| OutcomeAsk::SetGoal),
            OutcomeStatus::Active => self
                .budget_spent(today)
                .then_some(OutcomeAsk::BudgetSpent),
            OutcomeStatus::Reached => Some(OutcomeAsk::Reached),
        }
    }

    /// `value` with its unit: "8", "4.2%", "310 ms".
    pub fn value(&self, value: f64) -> String {
        format_value(value, self.unit.as_deref())
    }

    /// [`Self::ask`] as the line a view shows.
    pub fn ask_line(&self, today: NaiveDate) -> Option<String> {
        let title = &self.title;
        Some(match self.ask(today)? {
            OutcomeAsk::ApproveMeasure => format!("Track “{title}”? See how it’s measured first."),
            OutcomeAsk::SetGoal => format!(
                "{title}: {} now. Set where it should get to.",
                self.value(self.latest().or(self.baseline)?)
            ),
            OutcomeAsk::BudgetSpent => format!(
                "{title}: this week’s {} turns are used. Work on it waits until Monday.",
                self.budget()?
            ),
            OutcomeAsk::Reached => {
                format!("{title}: reached {}.", self.value(self.latest()?))
            }
            OutcomeAsk::MeasureFailing => format!(
                "{title}: the last {} measurements failed.",
                self.failures
            ),
        })
    }

    /// The line under the title: "8 · from 14 · target 5 or less".
    pub fn progress_line(&self) -> Option<String> {
        let latest = self.latest()?;
        let mut line = self.value(latest);
        if let Some(baseline) = self.baseline.filter(|_| self.points.len() > 1) {
            line.push_str(&format!(" · from {}", self.value(baseline)));
        }
        if let Some(target) = self.target {
            let side = match self.better {
                Better::Lower => "or less",
                Better::Higher => "or more",
            };
            line.push_str(&format!(" · target {} {side}", self.value(target)));
        }
        Some(line)
    }

    /// "31 of 60 turns this week", the count of another week being none.
    pub fn budget_line(&self, today: NaiveDate) -> Option<String> {
        let budget = self.budget()?;
        let used = if self.week == Some(week_of(today)) {
            self.turns_used
        } else {
            0
        };
        Some(format!("{used} of {budget} turns this week"))
    }

    /// Add a measurement, the oldest going past [`MAX_POINTS`]. The first is
    /// the baseline.
    pub fn record(&mut self, value: f64, at: DateTime<Utc>) {
        self.baseline.get_or_insert(value);
        self.points.push(OutcomePoint { at, value });
        let over = self.points.len().saturating_sub(MAX_POINTS);
        self.points.drain(..over);
        self.failure = None;
        self.failures = 0;
    }
}

/// The Monday of the week `day` is in.
pub fn week_of(day: NaiveDate) -> NaiveDate {
    day - chrono::Days::new(u64::from(day.weekday().num_days_from_monday()))
}

/// `value` as people read it: at most two decimals, none that say nothing,
/// thousands apart, and its unit ("%" close, a word after a space).
pub fn format_value(value: f64, unit: Option<&str>) -> String {
    let rounded = (value.abs() * 100.0).round() / 100.0;
    let text = format!("{rounded:.2}");
    let (whole, decimals) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    if value < 0.0 && rounded != 0.0 {
        out.push('-');
    }
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    let decimals = decimals.trim_end_matches('0');
    if !decimals.is_empty() {
        out.push('.');
        out.push_str(decimals);
    }
    match unit.map(str::trim).filter(|unit| !unit.is_empty()) {
        Some("%") => out.push('%'),
        Some(unit) => {
            out.push(' ');
            out.push_str(unit);
        }
        None => {}
    }
    out
}

/// The number a measuring command printed: its last line that isn't blank,
/// which must be a number and nothing else (a "%" after it is dropped, and
/// so are commas between digits).
pub fn parse_measurement(stdout: &str) -> Result<f64, String> {
    let line = stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or("The command printed nothing. Its last line must be the number.")?;
    let digits: String = line
        .strip_suffix('%')
        .unwrap_or(line)
        .trim()
        .chars()
        .filter(|c| *c != ',')
        .collect();
    digits
        .parse::<f64>()
        .ok()
        .filter(|value| value.abs() <= MAX_VALUE)
        .ok_or_else(|| {
            let mut shown: String = line.chars().take(80).collect();
            if shown.len() < line.len() {
                shown.push('…');
            }
            format!("The command’s last line must be a number. It was “{shown}”.")
        })
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a bug proposes to measure, as it is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeProposal {
    pub title: String,
    #[serde(default)]
    pub unit: Option<String>,
    pub better: Better,
    pub command: String,
    #[serde(default)]
    pub every: MeasureEvery,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    #[serde(default)]
    pub why: Option<String>,
    /// Where the bug thinks it could get to, and for how many turns a week.
    #[serde(default)]
    pub target: Option<f64>,
    #[serde(default)]
    pub weekly_turns: Option<u32>,
}

/// The largest number, either way, a measurement or a target may be: what a
/// view can still write out.
pub const MAX_VALUE: f64 = 1e15;

/// Whether `c` draws as nothing, as a space that isn't one, or changes the
/// order of what is around it: controls, every space but the plain one, and
/// Unicode's format and default-ignorable characters.
fn unseen(c: char) -> bool {
    if matches!(c, '\n' | '\t' | ' ') {
        return false;
    }
    c.is_control()
        || c.is_whitespace()
        || matches!(u32::from(c),
            0xad | 0x34f | 0x600..=0x605 | 0x61c | 0x6dd | 0x70f | 0x890..=0x891 | 0x8e2
            | 0x115f..=0x1160 | 0x17b4..=0x17b5 | 0x180b..=0x180f | 0x200b..=0x200f
            | 0x2028..=0x202e | 0x2060..=0x206f | 0x2800 | 0x3164 | 0xfe00..=0xfe0f | 0xfeff
            | 0xffa0 | 0xfff0..=0xfffb | 0x110bd | 0x110cd | 0x13430..=0x1343f
            | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff)
}

/// `command` as it may be stored and run, or why not. Kept as written but
/// for its ends: what the person reads is what runs.
pub fn check_command(command: &str) -> Result<String, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("Say which command measures it.".into());
    }
    if command.chars().count() > OUTCOME_COMMAND_CHARS {
        return Err(format!(
            "The command can be at most {OUTCOME_COMMAND_CHARS} characters long. Put it in a \
script in the project and run that."
        ));
    }
    // A person approves what they see: nothing that hides or reorders text.
    if command.chars().any(unseen) {
        return Err("The command has characters that can’t be seen.".into());
    }
    Ok(command.to_owned())
}

/// A weekly budget as it is kept.
pub fn clean_weekly_turns(turns: Option<u32>) -> u32 {
    turns
        .unwrap_or(DEFAULT_WEEKLY_TURNS)
        .clamp(1, MAX_WEEKLY_TURNS)
}

/// A target must be a number.
pub fn check_target(target: f64) -> Result<f64, String> {
    (target.abs() <= MAX_VALUE)
        .then_some(target)
        .ok_or_else(|| "The target must be a number, and not a huge one.".to_owned())
}

impl OutcomeProposal {
    /// Checked and tidied, or why it can't be stored.
    pub fn validate(self) -> Result<Self, String> {
        let title = one_line(&self.title);
        if title.is_empty() || title.chars().count() > OUTCOME_TITLE_CHARS {
            return Err(format!(
                "An outcome’s title is 1 to {OUTCOME_TITLE_CHARS} characters."
            ));
        }
        let unit = self
            .unit
            .as_deref()
            .map(one_line)
            .filter(|unit| !unit.is_empty());
        if unit
            .as_ref()
            .is_some_and(|unit| unit.chars().count() > OUTCOME_UNIT_CHARS)
        {
            return Err(format!(
                "The unit is at most {OUTCOME_UNIT_CHARS} characters: “%”, “ms”."
            ));
        }
        let why = self
            .why
            .as_deref()
            .map(one_line)
            .filter(|why| !why.is_empty())
            .map(|why| why.chars().take(OUTCOME_WHY_CHARS).collect());
        Ok(Self {
            title,
            unit,
            better: self.better,
            command: check_command(&self.command)?,
            every: self.every,
            timeout_secs: Some(
                self.timeout_secs
                    .unwrap_or(DEFAULT_MEASURE_SECS)
                    .clamp(1, MAX_MEASURE_SECS),
            ),
            why,
            target: self.target.map(check_target).transpose()?,
            weekly_turns: self
                .weekly_turns
                .map(|turns| clean_weekly_turns(Some(turns))),
        })
    }

    /// The outcome it starts, waiting for the person.
    pub fn into_outcome(self, session_id: &str, id: String, now: DateTime<Utc>) -> HiveOutcome {
        HiveOutcome {
            session_id: session_id.to_owned(),
            id,
            title: self.title,
            unit: self.unit,
            better: self.better,
            status: OutcomeStatus::Proposed,
            why: self.why,
            command: self.command,
            every: self.every,
            timeout_secs: self.timeout_secs.unwrap_or(DEFAULT_MEASURE_SECS),
            proposed_at: now,
            baseline: None,
            target: None,
            weekly_turns: None,
            suggested_target: self.target,
            suggested_weekly_turns: self.weekly_turns,
            week: None,
            turns_used: 0,
            extra_turns: 0,
            points: Vec::new(),
            measuring: false,
            failure: None,
            failures: 0,
        }
    }
}

/// The `HiveOutcome` RPC's verbs, all carried out on the bug's host. An
/// agent's token reaches `get`, `propose` and `suggestGoal` only; approving
/// the command is a method of its own (`ApproveHiveOutcome`), because it
/// lets the host run one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OutcomeAction {
    Get,
    /// The bug proposes what to measure. Replaces a proposal still waiting;
    /// refused while the person has one going.
    Propose {
        proposal: OutcomeProposal,
    },
    /// The bug suggests a target and a budget once there is a baseline.
    #[serde(rename_all = "camelCase")]
    SuggestGoal {
        target: f64,
        #[serde(default)]
        weekly_turns: Option<u32>,
    },
    /// The person sets the target and the budget: the bug starts, or goes
    /// on with the new ones.
    #[serde(rename_all = "camelCase")]
    SetGoal {
        id: String,
        target: f64,
        weekly_turns: u32,
    },
    /// More turns, this week only.
    AddTurns { id: String, turns: u32 },
    MeasureNow { id: String },
    /// No to a proposal, or done with it.
    End { id: String },
}

/// `ApproveHiveOutcome` params. The host runs exactly the `command` sent
/// here, which is the one the person read (and may have changed), never one
/// it was given by a row or that the bug proposed after they looked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveOutcome {
    pub chat_id: String,
    pub id: String,
    pub command: String,
    #[serde(default)]
    pub every: MeasureEvery,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    /// The folder they were told it runs in. The host refuses when it would
    /// be another; absent from a view that doesn't know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hours: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_798_416_000, 0).unwrap() + chrono::Duration::hours(hours)
    }

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn proposal() -> OutcomeProposal {
        OutcomeProposal {
            title: " Flaky failures\na week ".into(),
            unit: Some(" ".into()),
            better: Better::Lower,
            command: "  python scripts/flaky.py --days 7\n".into(),
            every: MeasureEvery::Day,
            timeout_secs: Some(9_999),
            why: Some("Counts test runs that failed and then passed.".into()),
            target: Some(5.0),
            weekly_turns: Some(0),
        }
    }

    fn outcome() -> HiveOutcome {
        proposal()
            .validate()
            .unwrap()
            .into_outcome("c1", "o1".into(), at(0))
    }

    #[test]
    fn a_proposal_is_tidied_and_bounded() {
        let clean = proposal().validate().unwrap();
        assert_eq!(clean.title, "Flaky failures a week");
        assert_eq!(clean.unit, None);
        assert_eq!(clean.command, "python scripts/flaky.py --days 7");
        assert_eq!(clean.timeout_secs, Some(MAX_MEASURE_SECS));
        assert_eq!(clean.weekly_turns, Some(1));
        let refused = |change: fn(&mut OutcomeProposal)| {
            let mut p = proposal();
            change(&mut p);
            p.validate().is_err()
        };
        assert!(refused(|p| p.title = " ".into()));
        assert!(refused(|p| p.title = "x".repeat(61)));
        assert!(refused(|p| p.unit = Some("x".repeat(13))));
        assert!(refused(|p| p.command = " \n".into()));
        assert!(refused(|p| p.command = "x".repeat(2_001)));
        assert!(refused(|p| p.target = Some(f64::NAN)));
        // What can't be seen can't be approved.
        assert!(refused(|p| p.command = "echo 1\u{202e} ; rm -rf ~".into()));
        assert!(refused(|p| p.command = "echo 1\r\nrm x".into()));
        for hidden in ['\u{200b}', '\u{a0}', '\u{ad}', '\u{2028}', '\u{3164}', '\u{fe0f}', '\u{e0041}'] {
            assert!(check_command(&format!("echo{hidden} 1")).is_err(), "{hidden:?}");
        }
        assert!(check_command("echo “ñ 日本 é” | wc -l").is_ok());
        assert!(refused(|p| p.target = Some(1e16)));
        assert!(!refused(|p| p.command = "a\n\tb".into()));
    }

    #[test]
    fn it_asks_twice_before_any_work() {
        let monday = day("2026-12-28");
        let mut o = outcome();
        assert_eq!(o.ask(monday), Some(OutcomeAsk::ApproveMeasure));
        o.status = OutcomeStatus::Tracking;
        assert_eq!(o.ask(monday), None, "nothing measured yet");
        o.record(14.0, at(0));
        assert_eq!(o.baseline, Some(14.0));
        assert_eq!(o.ask(monday), Some(OutcomeAsk::SetGoal));

        o.status = OutcomeStatus::Active;
        o.target = Some(5.0);
        o.weekly_turns = Some(60);
        o.week = Some(monday);
        o.turns_used = 59;
        assert_eq!(o.ask(monday), None);
        o.turns_used = 60;
        assert_eq!(o.ask(monday), Some(OutcomeAsk::BudgetSpent));
        assert_eq!(o.ask(day("2027-01-03")), Some(OutcomeAsk::BudgetSpent));
        assert_eq!(o.ask(day("2027-01-04")), None, "a new week is a new count");
        o.extra_turns = ADD_TURNS;
        assert_eq!(o.ask(monday), None);
        assert_eq!(o.budget(), Some(80));

        assert!(!o.met_by(5.1) && o.met_by(5.0));
        o.better = Better::Higher;
        assert!(o.met_by(5.1) && !o.met_by(4.9));

        o.failures = FAILURES_BEFORE_ASKING;
        assert_eq!(o.ask(monday), Some(OutcomeAsk::MeasureFailing));
        o.record(9.0, at(1));
        assert_eq!((o.failures, o.ask(monday)), (0, None));
        assert_eq!(o.baseline, Some(14.0), "the first stays the baseline");
    }

    #[test]
    fn only_the_newest_points_are_kept() {
        let mut o = outcome();
        for n in 0..200 {
            o.record(f64::from(n), at(i64::from(n)));
        }
        assert_eq!(o.points.len(), MAX_POINTS);
        assert_eq!((o.latest(), o.baseline), (Some(199.0), Some(0.0)));
        assert!(serde_json::to_vec(&o).unwrap().len() < 12 * 1024);
    }

    #[test]
    fn a_measurement_is_the_last_line() {
        assert_eq!(parse_measurement("collecting…\n 8 \n\n"), Ok(8.0));
        assert_eq!(parse_measurement("4.25%"), Ok(4.25));
        assert_eq!(parse_measurement("1,234"), Ok(1234.0));
        assert_eq!(parse_measurement("-3e2"), Ok(-300.0));
        for bad in ["", "\n", "8 failures", "NaN", "inf", "1e300", "8\ndone"] {
            assert!(parse_measurement(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_week_starts_on_monday() {
        assert_eq!(week_of(day("2026-12-28")), day("2026-12-28"));
        assert_eq!(week_of(day("2027-01-03")), day("2026-12-28"));
        assert_eq!(week_of(day("2027-01-04")), day("2027-01-04"));
    }

    #[test]
    fn a_row_reads_without_its_optional_fields_and_with_nulls() {
        let bare: HiveOutcome = serde_json::from_value(serde_json::json!({
            "sessionId": "c1", "id": "o1", "title": "T", "better": "lower",
            "status": "resting", "command": "x", "proposedAt": "2026-12-28T00:00:00Z",
            "unit": null, "baseline": null,
        }))
        .unwrap();
        assert_eq!(bare.status, OutcomeStatus::Other);
        assert_eq!(bare.ask(day("2026-12-28")), None);
        assert_eq!(bare.timeout_secs, DEFAULT_MEASURE_SECS);
        let o = outcome();
        let json = serde_json::to_value(&o).unwrap();
        assert!(json.as_object().unwrap().contains_key("target"), "null, not absent");
        assert_eq!(serde_json::from_value::<HiveOutcome>(json).unwrap(), o);
    }

    /// The web app mirrors the words and rules above and compares itself
    /// against this file. `HALTERIO_UPDATE_HIVE_OUTCOME=1` writes it.
    #[test]
    fn the_web_mirror_matches() {
        let today = day("2026-12-30");
        let mut cases: Vec<HiveOutcome> = vec![outcome()];
        let mut o = outcome();
        o.status = OutcomeStatus::Tracking;
        cases.push(o.clone());
        o.record(14.0, at(0));
        cases.push(o.clone());
        o.status = OutcomeStatus::Active;
        o.target = Some(5.0);
        o.weekly_turns = Some(60);
        o.week = Some(week_of(today));
        o.turns_used = 31;
        o.record(8.0, at(24));
        cases.push(o.clone());
        o.turns_used = 60;
        cases.push(o.clone());
        o.week = Some(day("2026-12-21"));
        cases.push(o.clone());
        o.failures = 3;
        o.failure = Some("measurement timed out after 120s".into());
        cases.push(o.clone());
        o.failures = 0;
        o.status = OutcomeStatus::Reached;
        o.better = Better::Higher;
        o.unit = Some("%".into());
        o.target = Some(92.5);
        o.record(1_234.567, at(48));
        cases.push(o);
        let cases: Vec<serde_json::Value> = cases
            .into_iter()
            .map(|o| {
                serde_json::json!({
                    "ask": o.ask(today),
                    "askLine": o.ask_line(today),
                    "progressLine": o.progress_line(),
                    "budgetLine": o.budget_line(today),
                    "outcome": o,
                })
            })
            .collect();
        let values: Vec<serde_json::Value> = [
            (0.0, None),
            (-0.001, None),
            (8.0, Some("ms")),
            (4.25, Some("%")),
            (4.255, None),
            (999.999, None),
            (-1_234_567.5, Some("failures")),
        ]
        .into_iter()
        .map(|(value, unit)| {
            serde_json::json!({ "value": value, "unit": unit, "text": format_value(value, unit) })
        })
        .collect();
        let json = serde_json::to_string_pretty(&serde_json::json!({
            "today": today, "cases": cases, "values": values,
        }))
        .unwrap()
            + "\n";
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/hive/outcome.golden.json");
        if std::env::var_os("HALTERIO_UPDATE_HIVE_OUTCOME").is_some() {
            std::fs::write(path, &json).unwrap();
            return;
        }
        assert_eq!(
            std::fs::read_to_string(path)
                .unwrap_or_default()
                .replace("\r\n", "\n"),
            json,
            "run with HALTERIO_UPDATE_HIVE_OUTCOME=1 and update the web app's mirror"
        );
    }
}
