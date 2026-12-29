use super::*;
use halterio_proto::hive::{MeasureEvery, OutcomeProposal};
use serde_json::json;

fn at(text: &str) -> Moment {
    let now = DateTime::parse_from_rfc3339(text).unwrap().to_utc();
    Moment::in_zone(now, &Utc)
}

/// A Wednesday.
fn wednesday() -> Moment {
    at("2027-01-06T10:00:00Z")
}

fn proposal(command: &str) -> OutcomeProposal {
    serde_json::from_value(json!({
        "title": "Flaky failures", "better": "lower", "command": command, "every": "day",
    }))
    .unwrap()
}

fn action(value: serde_json::Value) -> OutcomeAction {
    serde_json::from_value(value).unwrap()
}

fn go(kept: &mut Option<Kept>, value: serde_json::Value) -> Result<bool, String> {
    act(kept, "b", action(value), || "o1".into(), &wednesday())
}

fn approval(id: &str, command: &str) -> ApproveOutcome {
    ApproveOutcome {
        chat_id: "b".into(),
        id: id.into(),
        command: command.into(),
        every: MeasureEvery::Hour,
        timeout_secs: None,
        folder: None,
    }
}

/// Tracked, with one measurement of 8.
fn tracked() -> Option<Kept> {
    let mut kept = None;
    go(&mut kept, json!({"kind": "propose", "proposal": proposal("echo 8")})).unwrap();
    approve(&mut kept, &approval("o1", "echo 8"), "/w".into()).unwrap();
    let mut done = kept.unwrap();
    begin(&mut done, wednesday().now);
    finish(&mut done, Some(Ok("8\n".into())), &[], wednesday().now);
    Some(done)
}

fn active() -> Kept {
    let mut kept = tracked();
    go(&mut kept, json!({"kind": "setGoal", "id": "o1", "target": 5, "weeklyTurns": 2})).unwrap();
    kept.unwrap()
}

#[test]
fn nothing_runs_until_the_person_approves_the_exact_command() {
    let mut kept = None;
    go(&mut kept, json!({"kind": "propose", "proposal": proposal("echo 8")})).unwrap();
    let now = wednesday().now;
    let waiting = kept.clone().unwrap();
    assert_eq!(waiting.outcome.status, OutcomeStatus::Proposed);
    assert!(!measure_due(&waiting, now));
    assert!(go(&mut kept, json!({"kind": "measureNow", "id": "o1"})).is_err());
    assert!(go(&mut kept, json!({"kind": "setGoal", "id": "o1", "target": 5, "weeklyTurns": 9})).is_err());

    // Another proposal than the one they read.
    let stale = approve(&mut kept, &approval("o0", "echo 9"), "/w".into());
    assert_eq!(stale.unwrap_err(), CHANGED);
    // An empty command, and one that hides text, are checked again.
    assert!(approve(&mut kept, &approval("o1", " "), "/w".into()).is_err());
    assert!(approve(&mut kept, &approval("o1", "echo \u{202e}8"), "/w".into()).is_err());
    assert_eq!(kept, Some(waiting));

    // What they sent is what runs, not what was proposed.
    approve(&mut kept, &approval("o1", "echo 9"), "/w".into()).unwrap();
    let approved = kept.clone().unwrap();
    assert_eq!(approved.outcome.command, "echo 9");
    assert_eq!(approved.outcome.every, MeasureEvery::Hour);
    assert_eq!(approved.folder.as_deref(), Some("/w"));
    assert!(measure_due(&approved, now), "at once");
    // A second approval can't swap the command, nor can a new proposal.
    assert!(approve(&mut kept, &approval("o1", "echo 1"), "/w".into()).is_err());
    let other = go(&mut kept, json!({"kind": "propose", "proposal": proposal("echo 1")}));
    assert!(other.unwrap_err().contains("There is an outcome already"));
    assert_eq!(kept, Some(approved));
}

#[test]
fn a_goal_needs_a_measurement_and_something_left_to_do() {
    let mut kept = tracked();
    for target in [8, 9] {
        let met = go(&mut kept, json!({"kind": "setGoal", "id": "o1", "target": target, "weeklyTurns": 9}));
        assert!(met.unwrap_err().contains("met already"));
    }
    go(&mut kept, json!({"kind": "suggestGoal", "target": 5, "weeklyTurns": 30})).unwrap();
    let suggested = &kept.as_ref().unwrap().outcome;
    assert_eq!((suggested.suggested_target, suggested.target), (Some(5.0), None));
    assert_eq!(suggested.status, OutcomeStatus::Tracking);
    assert_eq!(
        go(&mut kept, json!({"kind": "setGoal", "id": "o0", "target": 5, "weeklyTurns": 9})).unwrap_err(),
        CHANGED
    );
    go(&mut kept, json!({"kind": "setGoal", "id": "o1", "target": 5, "weeklyTurns": 9})).unwrap();
    let mut goal = kept.clone().unwrap();
    assert_eq!(goal.outcome.status, OutcomeStatus::Active);
    // The bug doesn't talk over the goal the person set.
    assert!(go(&mut kept, json!({"kind": "suggestGoal", "target": 6})).is_err());

    // Reached: measured on, no more work, until a new target.
    begin(&mut goal, wednesday().now);
    finish(&mut goal, Some(Ok("4".into())), &[], wednesday().now);
    assert_eq!(goal.outcome.status, OutcomeStatus::Reached);
    assert!(!may_work(&goal, &Seen::default(), &wednesday()));
    assert!(goal.measured());
    let mut kept = Some(goal);
    go(&mut kept, json!({"kind": "setGoal", "id": "o1", "target": 2, "weeklyTurns": 9})).unwrap();
    let again = kept.clone().unwrap();
    assert!(may_work(&again, &Seen::default(), &wednesday()) && work_due(&again, wednesday().now));
    go(&mut kept, json!({"kind": "end", "id": "o1"})).unwrap();
    assert_eq!(kept, None);
}

#[test]
fn it_is_measured_once_however_long_the_host_was_away() {
    let mut kept = tracked().unwrap();
    kept.outcome.every = MeasureEvery::Day;
    let now = wednesday().now;
    assert!(!measure_due(&kept, now + chrono::Duration::hours(23)));
    let back = now + chrono::Duration::days(9);
    assert!(measure_due(&kept, back));
    begin(&mut kept, back);
    assert!(!measure_due(&kept, back), "one at a time");
    finish(&mut kept, Some(Err("nope".into())), &[], back);
    assert!(!measure_due(&kept, back), "a failure is an attempt");
    // Stopped with Halterio: as if it wasn't tried.
    let next = back + chrono::Duration::days(1);
    begin(&mut kept, next);
    finish(&mut kept, None, &[], next);
    assert_eq!(kept.outcome.failures, 1);
    assert!(measure_due(&kept, next));
}

#[test]
fn a_failure_says_why_in_one_line_without_the_environment() {
    let mut kept = tracked().unwrap();
    let environment = [
        ("API_KEY".to_owned(), "s3cret-value".to_owned()),
        ("PORT".to_owned(), "80".to_owned()),
    ];
    let now = wednesday().now;
    let mut fail = |result: Result<String, String>| {
        begin(&mut kept, now);
        finish(&mut kept, Some(result), &environment, now);
        kept.outcome.failure.clone().unwrap()
    };
    assert_eq!(fail(Err("\n no s3cret-value on 80\nmore".into())), "no $API_KEY on 80");
    assert!(fail(Ok("8\nkey s3cret-value".into())).contains("“key $API_KEY”"));
    assert!(fail(Err("x".repeat(5_000))).chars().count() <= REASON_CHARS + 1);
    assert!(fail(Ok(String::new())).contains("printed nothing"));
    assert_eq!(kept.outcome.failures, 4);
    assert_eq!(kept.outcome.latest(), Some(8.0), "the last value stays");
    finish(&mut kept, Some(Ok("7".into())), &environment, now);
    assert_eq!((kept.outcome.failures, kept.outcome.failure.clone()), (0, None));
}

#[test]
fn a_turn_counts_once_unless_the_person_started_it() {
    let mut kept = active();
    let monday = wednesday();
    let end = |hour: i64| monday.now + chrono::Duration::hours(hour);
    // From before the goal.
    assert!(!count_end(&mut kept, "b", end(-1), || false, &monday));
    assert!(count_end(&mut kept, "b", end(1), || false, &monday));
    assert!(!count_end(&mut kept, "b", end(1), || panic!("asked again"), &monday));
    assert!(count_end(&mut kept, "b", end(2), || true, &monday));
    assert_eq!(kept.outcome.turns_used, 1);
    assert!(crew_refusal(&kept, monday.today).is_none());
    assert!(count_end(&mut kept, "crew", end(1), || false, &monday), "each session its own");
    assert_eq!(kept.outcome.turns_used, 2);
    assert!(!may_work(&kept, &Seen::default(), &monday), "spent");
    let refusal = crew_refusal(&kept, monday.today).unwrap();
    assert!(refusal.contains("2 turns") && refusal.contains("add turns"), "{refusal}");

    // A restart keeps what was counted.
    let mut kept: Kept = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
    assert!(!count_end(&mut kept, "crew", end(1), || false, &monday));

    // More turns, for this week alone.
    let mut some = Some(kept);
    go(&mut some, json!({"kind": "addTurns", "id": "o1", "turns": 20})).unwrap();
    let mut kept = some.unwrap();
    assert!(may_work(&kept, &Seen::default(), &monday));
    let next = at("2027-01-11T00:00:01Z");
    assert!(roll_week(&mut kept.outcome, next.today));
    assert_eq!((kept.outcome.turns_used, kept.outcome.extra_turns), (0, 0));
    assert!(!roll_week(&mut kept.outcome, next.today));
    assert!(!count_end(&mut kept, "b", end(3), || false, &next), "last week's end");
    assert!(prune_counted(&mut kept, &next) && kept.counted.is_empty());
}

#[test]
fn a_bug_is_sent_to_work_once_a_day_and_never_in_the_way() {
    let mut kept = active();
    let now = wednesday();
    assert!(may_work(&kept, &Seen::default(), &now) && work_due(&kept, now.now));
    kept.worked_at = Some(now.now);
    assert!(!work_due(&kept, now.now + chrono::Duration::hours(23)));
    assert!(work_due(&kept, now.now + chrono::Duration::hours(24)));
    let idle = Seen::default();
    for seen in [
        Seen { paused: true, ..idle },
        Seen { archived: true, ..idle },
        Seen { busy: true, ..idle },
        Seen { queued: true, ..idle },
        Seen { plan_mode: true, ..idle },
        Seen { goal: true, ..idle },
    ] {
        assert!(!may_work(&kept, &seen, &now), "{seen:?}");
    }
    assert!(!may_work(&tracked().unwrap(), &idle, &now), "no goal, no work");
}

#[test]
fn the_week_begins_on_monday_where_the_host_is() {
    // Sunday 23:30 in UTC is Monday in Berlin.
    let sunday = DateTime::parse_from_rfc3339("2027-01-10T23:30:00Z").unwrap().to_utc();
    let berlin = Moment::in_zone(sunday, &chrono_tz::Europe::Berlin);
    assert_eq!(berlin.today.to_string(), "2027-01-11");
    assert_eq!(berlin.week_start.to_rfc3339(), "2027-01-10T23:00:00+00:00");
    let utc = Moment::in_zone(sunday, &Utc);
    assert_eq!(utc.week_start.to_rfc3339(), "2027-01-04T00:00:00+00:00");
}

#[cfg(windows)]
#[test]
fn a_command_of_more_lines_is_refused_where_only_the_first_would_run() {
    let mut kept = None;
    let error = go(&mut kept, json!({"kind": "propose", "proposal": proposal("cd x\necho 8")}));
    assert!(error.unwrap_err().contains("one line"));
}

#[test]
fn a_distrusted_measurement_stops_for_good_and_asks_at_once() {
    let mut kept = active();
    let later = wednesday().now + chrono::Duration::days(2);
    assert!(measure_due(&kept, later) && may_work(&kept, &Seen::default(), &wednesday()));
    distrust(&mut kept);
    assert!(!measure_due(&kept, later) && !may_work(&kept, &Seen::default(), &wednesday()));
    assert_eq!(
        kept.outcome.ask(wednesday().today),
        Some(halterio_proto::hive::OutcomeAsk::MeasureFailing)
    );
    assert!(DISTRUSTED.chars().count() <= 160, "as long as any failure");
    // Also after a restart.
    let kept: Kept = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
    assert!(kept.distrusted);
}
