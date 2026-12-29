//! What an outcome does next, without the engine: the verbs, the schedule,
//! the turn count and when the bug may work on it.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use halterio_proto::hive::{
    ADD_TURNS, ApproveOutcome, FAILURES_BEFORE_ASKING, HiveOutcome, MAX_MEASURE_SECS, MAX_WEEKLY_TURNS, OutcomeAction,
    OutcomeStatus, check_command, check_target, clean_weekly_turns, parse_measurement, week_of,
};
use serde::{Deserialize, Serialize};

/// The answer to an action given to another outcome than the one there is.
pub(crate) const CHANGED: &str = "It changed. Look at it again.";

/// How often the bug is sent to work on it, at most.
const WORK_EVERY: chrono::Duration = chrono::Duration::days(1);

/// How long a failure's reason may be, in characters.
const REASON_CHARS: usize = 160;

/// Shorter environment values than this aren't looked for in a reason: they
/// are words and numbers ("true", "8080"), not something to hide.
const HIDDEN_VALUE_LEN: usize = 6;

/// A work message on its way: saved before its Run is queued, so a restart
/// in between neither loses it nor sends it twice (as `hive_pause` does).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Sending {
    pub message_id: String,
}

/// One bug's outcome as its host keeps it: the outcome, which its row copies,
/// and what only the host needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Kept {
    pub outcome: HiveOutcome,
    /// Where the command runs: the bug's project when the person approved
    /// it. Kept here because the project's row is synced, and a command is
    /// only as safe as the folder it runs in.
    #[serde(default)]
    pub folder: Option<String>,
    /// The last time it was measured, or tried.
    #[serde(default)]
    pub attempted_at: Option<DateTime<Utc>>,
    /// `attempted_at` before the measurement running now.
    #[serde(default)]
    pub attempted_before: Option<DateTime<Utc>>,
    /// The last time the bug was sent to work on it.
    #[serde(default)]
    pub worked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub sending: Option<Sending>,
    /// Turns that ended before this aren't counted.
    #[serde(default)]
    pub counting_since: Option<DateTime<Utc>>,
    /// By session: the last turn end counted, or let through.
    #[serde(default)]
    pub counted: BTreeMap<String, DateTime<Utc>>,
    /// A run held to Can edit worked for the bug after the approval
    /// ([`distrust`]): not measured again.
    #[serde(default)]
    pub distrusted: bool,
    /// `Enforcement::edits` at the approval. That count starts over with the
    /// engine, so this does too.
    #[serde(skip)]
    pub approved_edits: u64,
}

impl Kept {
    pub fn new(outcome: HiveOutcome) -> Self {
        Self {
            outcome,
            folder: None,
            attempted_at: None,
            attempted_before: None,
            worked_at: None,
            sending: None,
            counting_since: None,
            counted: BTreeMap::new(),
            distrusted: false,
            approved_edits: 0,
        }
    }

    /// The person approved the measurement and hasn't ended it.
    pub fn measured(&self) -> bool {
        matches!(
            self.outcome.status,
            OutcomeStatus::Tracking | OutcomeStatus::Active | OutcomeStatus::Reached
        )
    }
}

/// A moment, on the host's calendar.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Moment {
    pub now: DateTime<Utc>,
    pub today: NaiveDate,
    /// When this week's Monday began.
    pub week_start: DateTime<Utc>,
}

impl Moment {
    pub fn here() -> Self {
        Self::in_zone(Utc::now(), &chrono::Local)
    }

    pub fn in_zone<Tz: TimeZone>(now: DateTime<Utc>, zone: &Tz) -> Self {
        let today = now.with_timezone(zone).date_naive();
        let monday = week_of(today).and_time(chrono::NaiveTime::MIN);
        // A Monday whose midnight a clock change skipped begins an hour on.
        let week_start = zone
            .from_local_datetime(&monday)
            .earliest()
            .or_else(|| {
                zone.from_local_datetime(&(monday + chrono::Duration::hours(1)))
                    .earliest()
            })
            .map_or_else(|| monday.and_utc(), |at| at.with_timezone(&Utc));
        Self {
            now,
            today,
            week_start,
        }
    }
}

/// `cmd` reads one line of a command; the rest would silently not run.
fn check_for_host(command: &str) -> Result<String, String> {
    let command = check_command(command)?;
    if cfg!(windows) && command.contains('\n') {
        return Err("This bug’s computer runs Windows, where the command must be one line. \
Put it in a script in the project and run that."
            .into());
    }
    Ok(command)
}

/// Begin this week's count when the week is new: what was added to the last
/// one goes with it. True when it was.
pub(crate) fn roll_week(outcome: &mut HiveOutcome, today: NaiveDate) -> bool {
    let week = week_of(today);
    if outcome.weekly_turns.is_none() || outcome.week == Some(week) {
        return false;
    }
    outcome.week = Some(week);
    outcome.turns_used = 0;
    outcome.extra_turns = 0;
    true
}

/// Carry out `action` on what is `kept` for `bug`. True when it should be
/// measured now. The error is a sentence for the person or the agent.
pub(crate) fn act(
    kept: &mut Option<Kept>,
    bug: &str,
    action: OutcomeAction,
    new_id: impl FnOnce() -> String,
    at: &Moment,
) -> Result<bool, String> {
    match action {
        OutcomeAction::Get => Ok(false),
        OutcomeAction::Propose { proposal } => {
            if let Some(going) = kept
                .as_ref()
                .filter(|kept| kept.outcome.status != OutcomeStatus::Proposed)
            {
                return Err(format!(
                    "There is an outcome already: “{}”. To measure something else, or measure \
it another way, ask the person to end it first.",
                    going.outcome.title
                ));
            }
            let mut proposal = proposal.validate()?;
            proposal.command = check_for_host(&proposal.command)?;
            *kept = Some(Kept::new(proposal.into_outcome(bug, new_id(), at.now)));
            Ok(false)
        }
        OutcomeAction::SuggestGoal {
            target,
            weekly_turns,
        } => {
            let target = check_target(target)?;
            let kept = kept
                .as_mut()
                .ok_or("There is no outcome to suggest a goal for. Propose one first.")?;
            let outcome = &mut kept.outcome;
            let Some(latest) = outcome.latest() else {
                return Err("It hasn’t been measured yet. Suggest a goal once it has.".into());
            };
            if outcome.status == OutcomeStatus::Active {
                return Err("The person has set the goal. Ask them if it should change.".into());
            }
            already_met(outcome, target, latest)?;
            outcome.suggested_target = Some(target);
            outcome.suggested_weekly_turns =
                weekly_turns.map(|turns| clean_weekly_turns(Some(turns)));
            Ok(false)
        }
        OutcomeAction::SetGoal {
            id,
            target,
            weekly_turns,
        } => {
            let target = check_target(target)?;
            let kept = named(kept, &id)?;
            if !kept.measured() {
                return Err("Approve how it’s measured first.".into());
            }
            let Some(latest) = kept.outcome.latest() else {
                return Err("It hasn’t been measured yet. Set the goal once it has.".into());
            };
            already_met(&kept.outcome, target, latest)?;
            if kept.outcome.status != OutcomeStatus::Active {
                // The bug starts now: turns from before aren't its work's.
                kept.counting_since = Some(at.now);
                kept.counted.clear();
                kept.worked_at = None;
                kept.sending = None;
            }
            let outcome = &mut kept.outcome;
            outcome.status = OutcomeStatus::Active;
            outcome.target = Some(target);
            outcome.weekly_turns = Some(clean_weekly_turns(Some(weekly_turns)));
            roll_week(outcome, at.today);
            Ok(false)
        }
        OutcomeAction::AddTurns { id, turns } => {
            let outcome = &mut named(kept, &id)?.outcome;
            if outcome.weekly_turns.is_none() {
                return Err("Set the goal first: it has no turns yet.".into());
            }
            roll_week(outcome, at.today);
            let turns = if turns == 0 { ADD_TURNS } else { turns };
            outcome.extra_turns = outcome
                .extra_turns
                .saturating_add(turns)
                .min(MAX_WEEKLY_TURNS);
            Ok(false)
        }
        OutcomeAction::MeasureNow { id } => {
            if !named(kept, &id)?.measured() {
                return Err("Approve how it’s measured first.".into());
            }
            Ok(true)
        }
        OutcomeAction::End { id } => {
            named(kept, &id)?;
            *kept = None;
            Ok(false)
        }
    }
}

/// The person approved the measurement: exactly `approved.command`, in
/// `folder`, from now on.
pub(crate) fn approve(
    kept: &mut Option<Kept>,
    approved: &ApproveOutcome,
    folder: String,
) -> Result<(), String> {
    let command = check_for_host(&approved.command)?;
    let kept = named(kept, &approved.id)?;
    if kept.outcome.status != OutcomeStatus::Proposed {
        return Err("It’s already being measured. End it to measure it another way.".into());
    }
    kept.folder = Some(folder);
    let outcome = &mut kept.outcome;
    outcome.command = command;
    outcome.every = approved.every;
    outcome.timeout_secs = approved
        .timeout_secs
        .unwrap_or(outcome.timeout_secs)
        .clamp(1, MAX_MEASURE_SECS);
    outcome.status = OutcomeStatus::Tracking;
    Ok(())
}

fn named<'a>(kept: &'a mut Option<Kept>, id: &str) -> Result<&'a mut Kept, String> {
    kept.as_mut()
        .filter(|kept| kept.outcome.id == id)
        .ok_or_else(|| CHANGED.to_owned())
}

/// A goal it is at already would be reached at once, and is a slip.
fn already_met(outcome: &HiveOutcome, target: f64, latest: f64) -> Result<(), String> {
    let asked = HiveOutcome {
        target: Some(target),
        ..outcome.clone()
    };
    if asked.met_by(latest) {
        return Err(format!(
            "It’s at {} now, so {} is met already.",
            outcome.value(latest),
            outcome.value(target)
        ));
    }
    Ok(())
}

/// Whether it is time to measure again: `every` after the last attempt, once
/// however long the host was away.
pub(crate) fn measure_due(kept: &Kept, now: DateTime<Utc>) -> bool {
    kept.measured()
        && !kept.distrusted
        && !kept.outcome.measuring
        && kept.attempted_at.is_none_or(|last| {
            // A clock set back doesn't stop it for as long as it was ahead.
            (now - last).abs() >= kept.outcome.every.span()
        })
}

/// Why a [`distrust`]ed outcome isn't measured.
pub(crate) const DISTRUSTED: &str = "A turn held to Can edit ran after the approval and could \
have changed what the command runs. End the outcome and approve a new one.";

/// A run held to Can edit worked for the bug after the person approved the
/// command. It could have changed a script the command runs, and the command
/// runs outside what held it: never again under this approval. The person
/// hears of it at once, as of a measurement that keeps failing.
pub(crate) fn distrust(kept: &mut Kept) {
    kept.distrusted = true;
    kept.sending = None;
    kept.outcome.failure = Some(DISTRUSTED.into());
    kept.outcome.failures = kept.outcome.failures.max(FAILURES_BEFORE_ASKING);
}

/// A measurement starts.
pub(crate) fn begin(kept: &mut Kept, now: DateTime<Utc>) {
    kept.outcome.measuring = true;
    kept.attempted_before = kept.attempted_at;
    kept.attempted_at = Some(now);
}

/// A measurement ended: what the command printed, or why it didn't. `None`
/// when Halterio stopped it, which is as if it hadn't been tried.
pub(crate) fn finish(
    kept: &mut Kept,
    result: Option<Result<String, String>>,
    environment: &[(String, String)],
    now: DateTime<Utc>,
) {
    kept.outcome.measuring = false;
    let before = kept.attempted_before.take();
    let measured = match result {
        None => {
            kept.attempted_at = before;
            return;
        }
        Some(Ok(stdout)) => parse_measurement(&stdout).map_err(|_| {
            // Said again without what the environment holds: the sentence
            // quotes the line.
            match parse_measurement(&hide(&stdout, environment)) {
                Err(reason) => reason,
                Ok(_) => "The command’s last line must be a number.".into(),
            }
        }),
        Some(Err(error)) => Err(hide(&error, environment)),
    };
    let outcome = &mut kept.outcome;
    match measured {
        Ok(value) => {
            outcome.record(value, now);
            if outcome.status == OutcomeStatus::Active && outcome.met_by(value) {
                outcome.status = OutcomeStatus::Reached;
                kept.sending = None;
            }
        }
        Err(reason) => {
            outcome.failure = Some(first_line(&reason));
            outcome.failures = outcome.failures.saturating_add(1);
        }
    }
}

/// `text` with every value the environment holds shown as its name.
fn hide(text: &str, environment: &[(String, String)]) -> String {
    let mut values: Vec<&(String, String)> = environment
        .iter()
        .filter(|(_, value)| value.len() >= HIDDEN_VALUE_LEN && text.contains(value.as_str()))
        .collect();
    // A value inside another goes with the longer one.
    values.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
    let mut text = text.to_owned();
    for (name, value) in values {
        text = text.replace(value.as_str(), &format!("${name}"));
    }
    text
}

/// The first line of `reason` that says something, bounded.
fn first_line(reason: &str) -> String {
    let line = reason
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("It failed without saying why.");
    match line.char_indices().nth(REASON_CHARS) {
        Some((cut, _)) => format!("{}…", line[..cut].trim_end()),
        None => line.to_owned(),
    }
}

/// A turn of `chat` ended at `ended`. Counted when nobody typed what started
/// it (`person` false), once. True when it is news to `kept`. `person` is
/// only asked then.
pub(crate) fn count_end(
    kept: &mut Kept,
    chat: &str,
    ended: DateTime<Utc>,
    person: impl FnOnce() -> bool,
    at: &Moment,
) -> bool {
    let Some(since) = kept.counting_since.filter(|_| kept.outcome.status == OutcomeStatus::Active)
    else {
        return false;
    };
    // An end from before this Monday belongs to no count there is.
    if ended <= since.max(at.week_start)
        || kept.counted.get(chat).is_some_and(|last| ended <= *last)
    {
        return false;
    }
    kept.counted.insert(chat.to_owned(), ended);
    if !person() {
        kept.outcome.turns_used = kept.outcome.turns_used.saturating_add(1);
    }
    true
}

/// Forget the ends no count can hold again. True when there were any.
pub(crate) fn prune_counted(kept: &mut Kept, at: &Moment) -> bool {
    let before = kept.counted.len();
    kept.counted.retain(|_, ended| *ended > at.week_start);
    kept.counted.len() != before
}

/// What keeps a bug from being sent to work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    pub paused: bool,
    /// Settled: nobody expects it to go on by itself.
    pub archived: bool,
    /// The bug or its crew runs a turn, is about to, or waits on an answer.
    pub busy: bool,
    /// A message waits in the bug's queue.
    pub queued: bool,
    pub plan_mode: bool,
    /// A goal (IM3) drives it already, and pauses for any other message.
    pub goal: bool,
}

/// Whether the bug may be sent to work on it now, whenever it last was.
pub(crate) fn may_work(kept: &Kept, seen: &Seen, at: &Moment) -> bool {
    let outcome = &kept.outcome;
    outcome.status == OutcomeStatus::Active
        // Nobody would see whether the work helped.
        && !kept.distrusted
        && !outcome.measuring
        && !outcome.budget_spent(at.today)
        && *seen == Seen::default()
}

/// Whether a day has gone since the bug was last sent to work on it.
pub(crate) fn work_due(kept: &Kept, now: DateTime<Utc>) -> bool {
    kept.worked_at
        .is_none_or(|last| (now - last).abs() >= WORK_EVERY)
}

/// Why the bug gets no new crew session: its week's turns are spent, and the
/// person didn't start this turn.
pub(crate) fn crew_refusal(kept: &Kept, today: NaiveDate) -> Option<String> {
    let outcome = &kept.outcome;
    (outcome.status == OutcomeStatus::Active && outcome.budget_spent(today)).then(|| {
        format!(
            "This week’s {} turns for “{}” are used, so you can’t start another crew session by \
yourself until Monday. Sessions already running go on. The person can add turns in the Hive, \
or ask you for it in a message. If it can’t wait, say so under Needs you in your digest.",
            outcome.budget().unwrap_or_default(),
            outcome.title
        )
    })
}

#[cfg(test)]
#[path = "decide_tests.rs"]
mod tests;
