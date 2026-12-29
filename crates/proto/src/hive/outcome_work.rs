//! The message a bug's host sends it once a day to work on its outcome
//! (H20, docs/design/hive.md §10). Like a goal's continuation, its first line
//! says what it is, so a view can show it as such and the host can tell it
//! from a message somebody typed.

use chrono::NaiveDate;

use super::{Better, HiveOutcome};

pub const OUTCOME_WORK_MARK: &str = "[Halterio outcome";

/// How many measurements the message lists.
const SHOWN_POINTS: usize = 7;

/// Whether `prompt` is a work message the host sent ([`outcome_work_prompt`]).
pub fn is_outcome_work(prompt: &str) -> bool {
    prompt
        .lines()
        .next()
        .is_some_and(|line| line.starts_with(OUTCOME_WORK_MARK))
}

/// The message that starts a day's work on `outcome`.
pub fn outcome_work_prompt(outcome: &HiveOutcome, today: NaiveDate) -> String {
    let title = &outcome.title;
    let mut facts = String::new();
    if let Some(target) = outcome.target {
        let side = match outcome.better {
            Better::Lower => "or less",
            Better::Higher => "or more",
        };
        facts.push_str(&format!("Target: {} {side}.\n", outcome.value(target)));
    }
    if let Some(latest) = outcome.latest() {
        facts.push_str(&format!("Now: {}.", outcome.value(latest)));
        if let Some(baseline) = outcome.baseline {
            facts.push_str(&format!(
                " When it was first measured: {}.",
                outcome.value(baseline)
            ));
        }
        facts.push('\n');
    }
    if outcome.points.len() > 1 {
        let from = outcome.points.len().saturating_sub(SHOWN_POINTS);
        let points: Vec<String> = outcome.points[from..]
            .iter()
            .map(|point| format!("{} {}", point.at.format("%b %-d"), outcome.value(point.value)))
            .collect();
        facts.push_str(&format!("Last measurements: {}.\n", points.join(", ")));
    }
    if let Some(left) = outcome.turns_left(today) {
        let turns = if left == 1 { "1 turn" } else { &format!("{left} turns") };
        facts.push_str(&format!(
            "Left this week: {turns} nobody typed, yours and your crew’s together.\n"
        ));
    }
    format!(
        "{OUTCOME_WORK_MARK} \u{b7} {title} \u{b7} Nobody typed this.]\n\n\
The person set this outcome for you.\n{facts}\n\
Do the next small step that moves the number, yourself or with one crew session, and check \
what the last step did first. Never change what measures it: not the command, nor a script or \
data it reads. Halterio measures it {every}; don’t report a number of your own. If you are \
stuck, or it needs the person, say so in one line under Needs you in your digest and stop. \
The next message like this comes tomorrow.",
        every = outcome.every.words(),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{MeasureEvery, OutcomeProposal, week_of};
    use super::*;
    use chrono::{DateTime, Utc};

    #[test]
    fn the_work_message_has_the_numbers_and_says_nobody_typed_it() {
        let at = |day: u32| -> DateTime<Utc> {
            format!("2026-12-{day:02}T09:00:00Z").parse().unwrap()
        };
        let mut outcome = OutcomeProposal {
            title: "Flaky failures a week".into(),
            unit: None,
            better: Better::Lower,
            command: "echo 8".into(),
            every: MeasureEvery::Day,
            timeout_secs: None,
            why: None,
            target: None,
            weekly_turns: None,
        }
        .validate()
        .unwrap()
        .into_outcome("c1", "o1".into(), at(1));
        for day in 1..=9 {
            outcome.record(f64::from(20 - day), at(day));
        }
        outcome.target = Some(5.0);
        outcome.weekly_turns = Some(60);
        outcome.turns_used = 31;
        let today: NaiveDate = "2026-12-10".parse().unwrap();
        outcome.week = Some(week_of(today));
        let prompt = outcome_work_prompt(&outcome, today);
        assert!(is_outcome_work(&prompt));
        assert!(!super::super::is_ask(&prompt));
        assert!(prompt.contains("Target: 5 or less."), "{prompt}");
        assert!(prompt.contains("Now: 11. When it was first measured: 19."), "{prompt}");
        assert!(prompt.contains("Last measurements: Dec 3 17, "), "{prompt}");
        assert!(prompt.contains("Left this week: 29 turns"), "{prompt}");
        assert!(prompt.contains("Never change what measures it"));
        assert!(!prompt.contains("echo 8"), "the command stays with the host");
        assert!(!is_outcome_work("Lower the flaky failures"));
    }
}
