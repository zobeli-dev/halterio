//! What a bug's guide says about its outcome (`crate::hive::GUIDE_SECTIONS`):
//! what one is, and where its own stands. This is how a bug reads it: the
//! guide is written before every turn, so no tool is needed for it.

use halterio_proto::hive::{HiveOutcome, OutcomeStatus};

pub(crate) fn guide_section(cx: &crate::hive::GuideContext<'_>) -> Option<String> {
    let outcome = super::kept_outcome(cx.data_dir, &cx.bug.session_id);
    Some(section(
        outcome.as_ref(),
        super::Moment::here().today,
    ))
}

/// Halterio's own line asks for it: a second one from the bug would count
/// twice, and stay after the person answered the first.
const SHOWN: &str = "Halterio asks the person for it under Needs you: don’t add a line about it to \
your digest.";

const RULE: &str = "Never change what measures it: not the command, nor a script or data it \
reads. If it measures the wrong thing, tell the person: they can end it, and you propose another.";

fn section(outcome: Option<&HiveOutcome>, today: chrono::NaiveDate) -> String {
    let Some(outcome) = outcome else {
        return "## Outcome\n\n\
An outcome is one number you try to move for the person (flaky failures a week, minutes a test \
run takes). Halterio measures it, not you. You have none. When they want one, or your work has a \
number that says whether it goes well, propose it with `propose_outcome`: a shell command that \
only reads, and whose last line is the number and nothing else. Nothing runs until the person \
approves the command. Halterio asks them, so it needs no line in your digest.\n"
            .into();
    };
    let title = &outcome.title;
    let every = outcome.every.words();
    let progress = outcome.progress_line();
    let state = match outcome.status {
        OutcomeStatus::Proposed => format!(
            "You proposed “{title}”. The person hasn’t approved how it is measured, and nothing \
runs until they do. {SHOWN} `propose_outcome` replaces the proposal."
        ),
        OutcomeStatus::Tracking => match progress {
            Some(progress) => format!(
                "Halterio measures “{title}” {every}: {progress}. The person hasn’t set a goal, \
so do no work for it by yourself yet. {SHOWN} You may suggest a target and a weekly number of turns, \
once, with `suggest_goal`."
            ),
            None => format!(
                "The person approved “{title}”. Halterio measures it {every}; there is no number \
yet."
            ),
        },
        OutcomeStatus::Active => {
            let spent = if outcome.budget_spent(today) {
                " They are used: no work on it by yourself, and no new crew sessions, until \
Monday or until the person adds turns. What they ask you for still goes."
            } else {
                ""
            };
            format!(
                "The person set this outcome for you: “{title}”, {}. Halterio measures it {every} \
and sends you one message a day to work on it. {} counted: every turn of yours and your crew’s \
that nobody typed.{spent}",
                progress.unwrap_or_else(|| "not measured yet".into()),
                outcome.budget_line(today).unwrap_or_default(),
            )
        }
        OutcomeStatus::Reached => format!(
            "“{title}” reached its target: {}. Halterio still measures it {every}. Do no more \
work for it unless the person sets a new target; you may suggest one with `suggest_goal`.",
            progress.unwrap_or_default()
        ),
        OutcomeStatus::Other => {
            format!("“{title}” is kept by a newer Halterio. Leave it to the person.")
        }
    };
    let failing = outcome
        .failure
        .as_ref()
        .map(|failure| format!("\n\nThe last measurement failed: {failure}"))
        .unwrap_or_default();
    format!("## Outcome\n\n{state} {RULE}{failing}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::{Better, MeasureEvery, OutcomeProposal, week_of};

    #[test]
    fn the_guide_says_what_an_outcome_is_and_where_it_stands() {
        let today: chrono::NaiveDate = "2026-12-29".parse().unwrap();
        let none = section(None, today);
        assert!(none.starts_with("## Outcome\n\n"));
        assert!(none.contains("`propose_outcome`") && none.contains("approves the command"));

        let mut outcome = OutcomeProposal {
            title: "Flaky failures".into(),
            unit: None,
            better: Better::Lower,
            command: "echo secret-command".into(),
            every: MeasureEvery::Day,
            timeout_secs: None,
            why: None,
            target: None,
            weekly_turns: None,
        }
        .validate()
        .unwrap()
        .into_outcome("b", "o".into(), chrono::Utc::now());
        let says = |outcome: &HiveOutcome| section(Some(outcome), today);
        assert!(says(&outcome).contains("hasn’t approved how it is measured"));
        assert!(says(&outcome).contains(SHOWN));
        outcome.status = OutcomeStatus::Tracking;
        assert!(says(&outcome).contains("there is no number yet"));
        outcome.record(14.0, chrono::Utc::now());
        assert!(says(&outcome).contains("every day: 14. The person hasn’t set a goal"));
        assert!(says(&outcome).contains("`suggest_goal`") && says(&outcome).contains(SHOWN));
        outcome.status = OutcomeStatus::Active;
        outcome.target = Some(5.0);
        outcome.weekly_turns = Some(60);
        outcome.week = Some(week_of(today));
        outcome.turns_used = 31;
        let active = says(&outcome);
        assert!(active.contains("31 of 60 turns this week counted"), "{active}");
        assert!(!active.contains("They are used"));
        outcome.turns_used = 60;
        outcome.failure = Some("measurement: boom".into());
        let spent = says(&outcome);
        assert!(spent.contains("They are used") && spent.contains("failed: measurement: boom"));
        outcome.status = OutcomeStatus::Reached;
        assert!(says(&outcome).contains("reached its target"));
        for text in [active, spent] {
            assert!(text.contains("Never change what measures it"));
        }
    }
}
