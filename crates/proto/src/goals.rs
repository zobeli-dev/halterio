//! Persistent goals (IM3, docs/design/goals.md): a session keeps going, one
//! turn after another, until its agent says the goal is met, a stop rule
//! fires, or the person pauses it.
//!
//! A goal lives in the synced registry's `preferences` rows as
//! `goal:<chatId>`, written only by the session's host, and reaches clients on
//! [`crate::SidebarPreferencesState::goals`].

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Prefix of the `preferences` row that holds a session's goal.
pub const GOAL_PREFIX: &str = "goal:";
/// The default budget: this many continuation turns…
pub const DEFAULT_MAX_TURNS: u32 = 20;
/// …or this long, whichever comes first, from when the goal was set or last
/// resumed.
pub const DEFAULT_MAX_MINUTES: u32 = 120;
/// The most a budget can ask for, either way.
pub const MAX_TURNS_LIMIT: u32 = 200;
pub const MAX_MINUTES_LIMIT: u32 = 24 * 60;
/// The longest goal text, in characters.
pub const MAX_GOAL_CHARS: usize = 4_000;
/// The longest summary an agent's `goal_update` keeps, in characters.
pub const MAX_SUMMARY_CHARS: usize = 1_000;
/// Goal turns in a row with no tool call before the goal pauses.
pub const QUIET_TURNS: u32 = 2;
/// The first line of every continuation starts with this.
pub const CONTINUATION_MARK: &str = "[Halterio goal";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GoalStatus {
    Active,
    Paused,
    Achieved,
}

/// Why a goal paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GoalPause {
    /// The turns ran out.
    TurnBudget,
    /// The time ran out.
    TimeBudget,
    /// The person sent or queued a message.
    UserMessage,
    /// Someone stopped a turn.
    Stopped,
    /// A turn failed, or the next one couldn't start.
    Failed,
    /// A turn was interrupted without a Stop.
    TimedOut,
    /// The session is in plan mode.
    PlanMode,
    /// The agent said it can't go on.
    Blocked,
    /// Turns in a row ended with no tool call.
    NoProgress,
    /// The engine started again in the middle of a turn.
    Restarted,
    /// The person paused it.
    Paused,
    /// Written by a newer engine.
    #[serde(other)]
    Other,
}

impl GoalPause {
    /// What the strip says about it, after "Paused: ".
    pub fn describe(self) -> &'static str {
        match self {
            Self::TurnBudget => "the turn budget ran out",
            Self::TimeBudget => "the time budget ran out",
            Self::UserMessage => "you sent a message",
            Self::Stopped => "a turn was stopped",
            Self::Failed => "a turn failed",
            Self::TimedOut => "a turn timed out",
            Self::PlanMode => "the session is in plan mode",
            Self::Blocked => "the agent is blocked",
            Self::NoProgress => "two turns in a row made no progress",
            Self::Restarted => "Halterio restarted during a turn",
            Self::Paused => "you paused it",
            Self::Other => "for a reason this version doesn\u{2019}t know",
        }
    }
}

/// A session's goal, as its row holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGoal {
    pub session_id: String,
    pub text: String,
    pub status: GoalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<GoalPause>,
    /// What the agent said with `goal_update`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// When the goal was set or last resumed. The budget counts from here.
    pub started_at: DateTime<Utc>,
    /// When it paused or was achieved: the elapsed time stops here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    /// Continuation turns sent since `started_at`.
    #[serde(default)]
    pub turns_used: u32,
    pub max_turns: u32,
    pub max_minutes: u32,
}

impl SessionGoal {
    pub fn new(
        session_id: &str,
        text: &str,
        max_turns: Option<u32>,
        max_minutes: Option<u32>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            session_id: session_id.to_owned(),
            text: text.trim().to_owned(),
            status: GoalStatus::Active,
            reason: None,
            summary: None,
            started_at: now,
            ended_at: None,
            turns_used: 0,
            max_turns: max_turns
                .unwrap_or(DEFAULT_MAX_TURNS)
                .clamp(1, MAX_TURNS_LIMIT),
            max_minutes: max_minutes
                .unwrap_or(DEFAULT_MAX_MINUTES)
                .clamp(1, MAX_MINUTES_LIMIT),
        }
    }

    pub fn is_active(&self) -> bool {
        self.status == GoalStatus::Active
    }

    /// Time spent on it since it was set or resumed, stopped while paused.
    pub fn elapsed(&self, now: DateTime<Utc>) -> chrono::Duration {
        let end = self.ended_at.unwrap_or(now);
        end.signed_duration_since(self.started_at)
            .max(chrono::Duration::zero())
    }

    pub fn time_budget(&self) -> chrono::Duration {
        chrono::Duration::minutes(i64::from(self.max_minutes))
    }

    pub fn turns_left(&self) -> u32 {
        self.max_turns.saturating_sub(self.turns_used)
    }

    pub fn time_left(&self, now: DateTime<Utc>) -> chrono::Duration {
        (self.time_budget() - self.elapsed(now)).max(chrono::Duration::zero())
    }

    /// Whether the budget has room for one more turn as of `now`.
    pub fn budget_stop(&self, now: DateTime<Utc>) -> Option<GoalPause> {
        if self.turns_used >= self.max_turns {
            Some(GoalPause::TurnBudget)
        } else if self.elapsed(now) >= self.time_budget() {
            Some(GoalPause::TimeBudget)
        } else {
            None
        }
    }

    pub fn pause(&mut self, reason: GoalPause, now: DateTime<Utc>) {
        self.status = GoalStatus::Paused;
        self.reason = Some(reason);
        self.ended_at = Some(now);
    }

    /// Back to work, with the whole budget again.
    pub fn resume(&mut self, now: DateTime<Utc>) {
        self.status = GoalStatus::Active;
        self.reason = None;
        self.summary = None;
        self.started_at = now;
        self.ended_at = None;
        self.turns_used = 0;
    }

    pub fn achieve(&mut self, summary: Option<String>, now: DateTime<Utc>) {
        self.status = GoalStatus::Achieved;
        self.reason = None;
        if summary.is_some() {
            self.summary = summary;
        }
        self.ended_at = Some(now);
    }
}

/// What the agent's `goal_update` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GoalReport {
    Achieved,
    Blocked,
}

/// The `Goal` RPC's verbs, all carried out on the session's host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GoalAction {
    #[serde(rename_all = "camelCase")]
    Set {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_turns: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_minutes: Option<u32>,
    },
    Pause,
    Resume,
    Achieve,
    Clear,
    /// The agent's `goal_update`.
    Report {
        status: GoalReport,
        summary: String,
    },
}

/// "1 h 42 min", "25 min", "under a minute".
pub fn span(duration: chrono::Duration) -> String {
    let minutes = duration.num_minutes();
    match (minutes / 60, minutes % 60) {
        (0, 0) => "under a minute".into(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// The message the host sends to start turn `turn` (1-based) of `goal`.
pub fn continuation_prompt(goal: &SessionGoal, turn: u32, now: DateTime<Utc>) -> String {
    let turns_left = goal.max_turns.saturating_sub(turn);
    let turns = match turns_left {
        1 => "1 more turn".to_owned(),
        n => format!("{n} more turns"),
    };
    let opening = if turn <= 1 {
        "The person set this goal for the session. Work toward it."
    } else {
        "Keep working toward this goal."
    };
    format!(
        "{CONTINUATION_MARK} \u{b7} turn {turn} of {max} \u{b7} Nobody typed this.]\n\n\
         Goal: {text}\n\n\
         {opening} Budget left after this turn: {turns} and {time}.\n\
         When the goal is met, call the Halterio `goal_update` tool with status \"achieved\" \
         and a one-line summary. If you can't go on without the person, call it with status \
         \"blocked\" and say why. Otherwise carry on with the next step: nobody is watching, \
         and the next turn starts on its own when this one ends.",
        max = goal.max_turns,
        text = goal.text,
        time = span(goal.time_left(now)),
    )
}

/// Whether `prompt` is a continuation the host sent.
pub fn is_continuation(prompt: &str) -> bool {
    prompt
        .lines()
        .next()
        .is_some_and(|line| line.starts_with(CONTINUATION_MARK))
}

/// Whether a chat's model options put it in plan mode: Cursor's `mode`
/// trait, and any agent that names a mode "plan".
pub fn in_plan_mode(model_options: &serde_json::Map<String, serde_json::Value>) -> bool {
    ["mode", "permissionMode", "collaborationMode"]
        .iter()
        .filter_map(|key| model_options.get(*key))
        .filter_map(serde_json::Value::as_str)
        .any(|mode| mode.eq_ignore_ascii_case("plan"))
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(limit).collect();
    cut.push('\u{2026}');
    cut
}

/// A summary as a row keeps it: trimmed, bounded, `None` when empty.
pub fn clean_summary(summary: &str) -> Option<String> {
    let summary = summary.trim();
    (!summary.is_empty()).then(|| truncate(summary, MAX_SUMMARY_CHARS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + chrono::Duration::minutes(minutes)
    }

    #[test]
    fn a_new_goal_has_the_default_budget_and_bounds_what_it_is_given() {
        let goal = SessionGoal::new("c", "  ship it  ", None, None, at(0));
        assert_eq!(goal.text, "ship it");
        assert_eq!((goal.max_turns, goal.max_minutes), (20, 120));
        assert!(goal.is_active());
        let goal = SessionGoal::new("c", "x", Some(0), Some(100_000), at(0));
        assert_eq!((goal.max_turns, goal.max_minutes), (1, MAX_MINUTES_LIMIT));
    }

    #[test]
    fn the_budget_stops_on_turns_or_time_whichever_comes_first() {
        let mut goal = SessionGoal::new("c", "x", Some(2), Some(60), at(0));
        assert_eq!(goal.budget_stop(at(10)), None);
        goal.turns_used = 2;
        assert_eq!(goal.budget_stop(at(10)), Some(GoalPause::TurnBudget));
        goal.turns_used = 1;
        assert_eq!(goal.budget_stop(at(60)), Some(GoalPause::TimeBudget));
    }

    #[test]
    fn pausing_stops_the_clock_and_resuming_restarts_the_budget() {
        let mut goal = SessionGoal::new("c", "x", None, None, at(0));
        goal.turns_used = 7;
        goal.pause(GoalPause::Paused, at(30));
        assert_eq!(goal.elapsed(at(90)), chrono::Duration::minutes(30));
        goal.resume(at(100));
        assert_eq!(goal.turns_used, 0);
        assert_eq!(goal.started_at, at(100));
        assert_eq!(goal.reason, None);
        assert_eq!(goal.elapsed(at(110)), chrono::Duration::minutes(10));
    }

    #[test]
    fn the_continuation_restates_the_goal_and_the_budget_and_names_the_tool() {
        let mut goal = SessionGoal::new("c", "Make the tests pass", Some(20), Some(120), at(0));
        goal.turns_used = 3;
        let prompt = continuation_prompt(&goal, 3, at(18));
        assert!(is_continuation(&prompt), "{prompt}");
        assert!(prompt.contains("turn 3 of 20"), "{prompt}");
        assert!(prompt.contains("Goal: Make the tests pass"), "{prompt}");
        assert!(prompt.contains("17 more turns and 1 h 42 min"), "{prompt}");
        assert!(prompt.contains("`goal_update`"), "{prompt}");
        assert!(!is_continuation("please continue"));
        assert!(!is_continuation("x\n[Halterio goal"));
    }

    #[test]
    fn spans_read_like_a_person_wrote_them() {
        assert_eq!(span(chrono::Duration::seconds(20)), "under a minute");
        assert_eq!(span(chrono::Duration::minutes(25)), "25 min");
        assert_eq!(span(chrono::Duration::minutes(120)), "2 h");
        assert_eq!(span(chrono::Duration::minutes(102)), "1 h 42 min");
    }

    #[test]
    fn plan_mode_is_read_from_the_model_options() {
        let options = |value: serde_json::Value| value.as_object().unwrap().clone();
        assert!(in_plan_mode(&options(
            serde_json::json!({ "mode": "plan" })
        )));
        assert!(in_plan_mode(&options(
            serde_json::json!({ "permissionMode": "Plan" })
        )));
        assert!(!in_plan_mode(&options(
            serde_json::json!({ "mode": "agent" })
        )));
        assert!(!in_plan_mode(&serde_json::Map::new()));
    }

    #[test]
    fn a_reason_from_a_newer_engine_still_reads() {
        let reason: GoalPause = serde_json::from_str("\"somethingNew\"").unwrap();
        assert_eq!(reason, GoalPause::Other);
        let action: GoalAction =
            serde_json::from_value(serde_json::json!({ "kind": "set", "text": "x" })).unwrap();
        assert_eq!(
            action,
            GoalAction::Set {
                text: "x".into(),
                max_turns: None,
                max_minutes: None
            }
        );
    }
}
