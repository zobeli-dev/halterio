//! The goal loop's state machine ([`decide`]), one stop rule at a time.

use super::*;

fn at(minutes: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap() + chrono::Duration::minutes(minutes)
}

fn goal(max_turns: u32) -> SessionGoal {
    SessionGoal::new(
        "c",
        "make the tests pass",
        Some(max_turns),
        Some(120),
        at(0),
    )
}

fn end(minutes: i64, status: DoneStatus) -> Option<TurnEnd> {
    Some(TurnEnd {
        finished_at: at(minutes),
        status,
        limited: false,
    })
}

fn idle_after(minutes: i64, used_tools: bool) -> Observation {
    Observation {
        last_end: end(minutes, DoneStatus::Completed),
        used_tools: Some(used_tools),
        ..Observation::default()
    }
}

fn busy() -> Observation {
    Observation {
        busy: true,
        ..Observation::default()
    }
}

/// What the engine does after a Send: note the continuation.
fn sent(track: &mut Track, minutes: i64) {
    track.sent = Some(Sent {
        message_id: format!("m-{minutes}"),
        command_id: format!("c-{minutes}"),
        at: at(minutes),
    });
}

/// Run `goal` through clean turns that each take a minute; returns the step
/// that ended it and the turns sent.
fn run_clean(goal: &mut SessionGoal, track: &mut Track, used_tools: bool) -> (Step, u32) {
    let mut minute = 1;
    let mut seen = Observation::default();
    loop {
        match decide(goal, track, &seen, at(minute)) {
            Step::Send => {
                goal.turns_used += 1;
                sent(track, minute);
                assert_eq!(decide(goal, track, &busy(), at(minute)), Step::Wait);
                minute += 1;
                seen = idle_after(minute, used_tools);
            }
            other => return (other, goal.turns_used),
        }
        assert!(minute < 1000, "looped");
    }
}

#[test]
fn a_new_goal_on_an_idle_session_starts_a_turn_at_once() {
    let mut track = Track::default();
    let seen = Observation {
        // A turn from before the goal: not its business.
        last_end: Some(TurnEnd {
            finished_at: at(-5),
            status: DoneStatus::Errored,
            limited: false,
        }),
        ..Observation::default()
    };
    assert_eq!(decide(&goal(20), &mut track, &seen, at(0)), Step::Send);
    assert_eq!(track.epoch, Some(at(0)));
    assert_eq!(track.handled, Some(at(-5)));
}

#[test]
fn a_goal_set_while_a_turn_runs_starts_when_that_turn_ends() {
    let goal = goal(20);
    let mut track = Track::default();
    assert_eq!(decide(&goal, &mut track, &busy(), at(0)), Step::Wait);
    assert!(track.busy);
    let seen = Observation {
        last_end: end(3, DoneStatus::Completed),
        ..Observation::default()
    };
    assert_eq!(decide(&goal, &mut track, &seen, at(3)), Step::Send);
    assert!(!track.busy);
    assert_eq!(
        track.quiet, 0,
        "the person's own turn isn't counted as quiet"
    );
}

#[test]
fn the_turn_budget_stops_it_after_that_many_turns() {
    let mut goal = goal(2);
    let mut track = Track::default();
    let (step, turns) = run_clean(&mut goal, &mut track, true);
    assert_eq!(step, Step::Pause(GoalPause::TurnBudget));
    assert_eq!(turns, 2);
}

#[test]
fn twenty_turns_by_default() {
    let mut goal = SessionGoal::new("c", "x", None, Some(10_000), at(0));
    let mut track = Track::default();
    let (step, turns) = run_clean(&mut goal, &mut track, true);
    assert_eq!((step, turns), (Step::Pause(GoalPause::TurnBudget), 20));
}

#[test]
fn the_time_budget_stops_it_at_the_next_clean_end_not_mid_turn() {
    let goal = SessionGoal::new("c", "x", Some(20), Some(60), at(0));
    let mut track = Track::default();
    assert_eq!(
        decide(&goal, &mut track, &Observation::default(), at(0)),
        Step::Send
    );
    sent(&mut track, 0);
    assert_eq!(
        decide(&goal, &mut track, &busy(), at(90)),
        Step::Wait,
        "never cut short"
    );
    assert_eq!(
        decide(&goal, &mut track, &idle_after(95, true), at(95)),
        Step::Pause(GoalPause::TimeBudget)
    );
}

#[test]
fn a_message_from_the_person_pauses_it_even_mid_turn() {
    let goal = goal(20);
    let mut track = Track::default();
    let seen = Observation {
        busy: true,
        foreign_message: true,
        ..Observation::default()
    };
    assert_eq!(
        decide(&goal, &mut track, &seen, at(1)),
        Step::Pause(GoalPause::UserMessage)
    );
}

#[test]
fn a_stopped_turn_pauses_it_and_one_cut_without_a_stop_timed_out() {
    let goal = goal(20);
    for (stop_at, reason) in [
        (Some(at(2)), GoalPause::Stopped),
        (None, GoalPause::TimedOut),
        // A Stop of an earlier turn says nothing about this one.
        (Some(at(-1)), GoalPause::TimedOut),
    ] {
        let mut track = Track::default();
        assert_eq!(
            decide(&goal, &mut track, &Observation::default(), at(0)),
            Step::Send
        );
        sent(&mut track, 1);
        let seen = Observation {
            last_end: end(3, DoneStatus::Interrupted),
            stop_at,
            ..Observation::default()
        };
        assert_eq!(decide(&goal, &mut track, &seen, at(3)), Step::Pause(reason));
    }
}

#[test]
fn a_failed_turn_pauses_it() {
    let goal = goal(20);
    let mut track = Track::default();
    decide(&goal, &mut track, &Observation::default(), at(0));
    sent(&mut track, 0);
    let seen = Observation {
        last_end: end(2, DoneStatus::Errored),
        ..Observation::default()
    };
    assert_eq!(
        decide(&goal, &mut track, &seen, at(2)),
        Step::Pause(GoalPause::Failed)
    );
}

#[test]
fn a_continuation_the_host_rejected_pauses_it() {
    let goal = goal(20);
    let mut track = Track::default();
    decide(&goal, &mut track, &Observation::default(), at(0));
    sent(&mut track, 0);
    assert_eq!(
        decide(&goal, &mut track, &Observation::default(), at(0)),
        Step::Wait,
        "not started yet"
    );
    let seen = Observation {
        sent_failed: true,
        ..Observation::default()
    };
    assert_eq!(
        decide(&goal, &mut track, &seen, at(1)),
        Step::Pause(GoalPause::Failed)
    );
}

#[test]
fn a_usage_limit_doesnt_pause_it_and_the_resumed_turn_carries_on() {
    let goal = goal(20);
    let mut track = Track::default();
    decide(&goal, &mut track, &Observation::default(), at(0));
    sent(&mut track, 0);
    let limited = Observation {
        last_end: Some(TurnEnd {
            finished_at: at(2),
            status: DoneStatus::Errored,
            limited: true,
        }),
        ..Observation::default()
    };
    for minute in [2, 30, 60] {
        assert_eq!(decide(&goal, &mut track, &limited, at(minute)), Step::Wait);
    }
    assert!(track.sent.is_some(), "still that turn");
    // Q8 sent it again, and it finished.
    assert_eq!(
        decide(&goal, &mut track, &idle_after(70, true), at(70)),
        Step::Send
    );

    // The person cancelling the wait leaves a failed turn.
    sent(&mut track, 70);
    let cancelled = Observation {
        last_end: end(80, DoneStatus::Errored),
        ..Observation::default()
    };
    let mut waiting = limited.clone();
    waiting.last_end = Some(TurnEnd {
        finished_at: at(80),
        status: DoneStatus::Errored,
        limited: true,
    });
    assert_eq!(decide(&goal, &mut track, &waiting, at(80)), Step::Wait);
    assert_eq!(
        decide(&goal, &mut track, &cancelled, at(81)),
        Step::Pause(GoalPause::Failed)
    );
}

#[test]
fn plan_mode_pauses_it_before_another_turn() {
    let goal = goal(20);
    let mut track = Track::default();
    let seen = Observation {
        plan_mode: true,
        ..Observation::default()
    };
    assert_eq!(
        decide(&goal, &mut track, &seen, at(0)),
        Step::Pause(GoalPause::PlanMode)
    );
}

#[test]
fn two_quiet_turns_in_a_row_pause_it_and_a_tool_call_resets_the_count() {
    let goal = goal(20);
    let mut track = Track::default();
    decide(&goal, &mut track, &Observation::default(), at(0));
    sent(&mut track, 0);
    assert_eq!(
        decide(&goal, &mut track, &idle_after(1, false), at(1)),
        Step::Send
    );
    assert_eq!(track.quiet, 1);
    sent(&mut track, 1);
    assert_eq!(
        decide(&goal, &mut track, &idle_after(2, true), at(2)),
        Step::Send
    );
    assert_eq!(track.quiet, 0);
    sent(&mut track, 2);
    assert_eq!(
        decide(&goal, &mut track, &idle_after(3, false), at(3)),
        Step::Send
    );
    sent(&mut track, 3);
    assert_eq!(
        decide(&goal, &mut track, &idle_after(4, false), at(4)),
        Step::Pause(GoalPause::NoProgress)
    );
}

#[test]
fn an_approval_or_a_question_is_a_turn_that_hasnt_ended() {
    let goal = goal(20);
    let mut track = Track::default();
    decide(&goal, &mut track, &Observation::default(), at(0));
    sent(&mut track, 0);
    // AwaitingInput reads as busy.
    for minute in 1..30 {
        assert_eq!(decide(&goal, &mut track, &busy(), at(minute)), Step::Wait);
    }
    assert!(track.mid_turn());
}

#[test]
fn a_resume_starts_the_track_and_the_budget_over() {
    let mut goal = goal(2);
    let mut track = Track::default();
    let (step, _) = run_clean(&mut goal, &mut track, true);
    assert_eq!(step, Step::Pause(GoalPause::TurnBudget));
    goal.pause(GoalPause::TurnBudget, at(50));
    goal.resume(at(60));
    let seen = idle_after(5, true);
    assert_eq!(decide(&goal, &mut track, &seen, at(60)), Step::Send);
    assert_eq!(track.epoch, Some(at(60)));
    assert_eq!(track.quiet, 0);
}

#[test]
fn the_ledger_tells_the_loops_messages_from_anyone_elses() {
    use halterio_proto::{RunRequest, SandboxLevel};
    let run = |prompt: &str, issued_at| SessionCommandEntry {
        id: format!("c{issued_at}"),
        payload: SessionCommandPayload::Run {
            request: RunRequest {
                account: None,
                mcp: None,
                prompt: prompt.into(),
                harness: None,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: "/tmp".into(),
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: false,
                attachments: Vec::new(),
                worktree: None,
                resume: None,
                env: Default::default(),
            },
            message_id: format!("m{issued_at}"),
        },
        issued_by: "dev".into(),
        issued_at,
        based_on: None,
        expires_at: None,
        status: SessionCommandStatus::Applied,
        resolution: None,
        agent: None,
    };
    let mine = continuation_prompt(&goal(20), 1, at(0));
    let commands = vec![run("before the goal", 10), run(&mine, 20)];
    assert!(!foreign_message(&commands, 15));
    let mut commands = commands;
    commands.push(run("also do the docs", 30));
    assert!(foreign_message(&commands, 15));
    commands.push(SessionCommandEntry {
        id: "stop".into(),
        payload: SessionCommandPayload::Interrupt {},
        ..run("", 40)
    });
    assert_eq!(
        latest_stop(&commands, 15),
        DateTime::from_timestamp_millis(40)
    );
    assert_eq!(latest_stop(&commands, 50), None);

    // DAN-108: a prompt the host hasn't started is a turn on its way, so a
    // goal set right behind a new session's first message waits for it.
    assert!(!turn_on_its_way(&commands));
    let mut first = run("make every test pass", 60);
    first.status = SessionCommandStatus::Pending;
    commands.push(first);
    assert!(turn_on_its_way(&commands));
    commands.last_mut().unwrap().status = SessionCommandStatus::Rejected;
    assert!(!turn_on_its_way(&commands));
    let mut stop = run("", 70);
    stop.payload = SessionCommandPayload::Interrupt {};
    stop.status = SessionCommandStatus::Pending;
    commands.push(stop);
    assert!(!turn_on_its_way(&commands), "only a Run or Steer");
}

#[test]
fn only_the_goal_turns_own_tool_calls_count() {
    let entry = |id: &str, role: &str, parts: serde_json::Value| -> SessionMessageEntry {
        serde_json::from_value(serde_json::json!({
            "id": id, "role": role, "parts": parts, "createdAt": 1, "deviceId": "dev",
        }))
        .unwrap()
    };
    let text = |t: &str| serde_json::json!([{ "kind": "text", "id": "p", "text": t }]);
    let tool = serde_json::json!([{
        "kind": "tool", "id": "t", "call": { "kind": "unknown", "name": "Bash" },
    }]);
    let mut entries = vec![
        entry("old", "user", text("hi")),
        entry("a0", "assistant", tool.clone()),
        entry("goal-1", "user", text("[Halterio goal")),
        entry("a1", "assistant", text("thinking about it")),
    ];
    assert!(!used_tools(&entries, "goal-1"));
    assert!(!used_tools(&entries, "missing"), "unknown counts as quiet");
    entries.push(entry("a2", "assistant", tool.clone()));
    assert!(used_tools(&entries, "goal-1"));
    // A later turn's tools aren't this one's.
    entries.truncate(4);
    entries.push(entry("next", "user", text("[Halterio goal")));
    entries.push(entry("a3", "assistant", tool));
    assert!(!used_tools(&entries, "goal-1"));
}
