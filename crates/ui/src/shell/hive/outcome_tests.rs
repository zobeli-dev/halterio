//! A bug's outcome (H20): the only way to approve a measurement and exactly
//! what it sends, the goal, the asks in "Needs you", the trend's geometry,
//! and the outcome of a bug on a paired computer.

use super::outcome::{TRACK_PREFILL, brief, budget_words, today};
use super::outcome_chart::{Plot, spoken};
use super::outcome_forms::{goal_line, more_line, parse_target, parse_turns, tilde};
use super::needs::digest_needs_you;
use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime, toasts};
use chrono::Duration as ChronoDuration;
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::capabilities::HIVE_OUTCOMES_V1;
use halterio_proto::hive::{
    Better, HiveOutcome, OutcomePoint, OutcomeProposal, OutcomeStatus, week_of,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

const COMMAND: &str = "set -e\npnpm test --run\nnode scripts/flaky.js";

fn proposed() -> HiveOutcome {
    OutcomeProposal {
        title: "Flaky tests".into(),
        unit: None,
        better: Better::Lower,
        command: COMMAND.into(),
        every: Default::default(),
        timeout_secs: Some(300),
        why: Some("Every flake costs a rerun".into()),
        target: Some(5.0),
        weekly_turns: Some(60),
    }
    .validate()
    .unwrap()
    .into_outcome("b", "o1".into(), Utc::now())
}

fn tracking(values: &[f64]) -> HiveOutcome {
    let mut outcome = proposed();
    outcome.status = OutcomeStatus::Tracking;
    let start = Utc::now() - ChronoDuration::days(values.len() as i64);
    for (ix, value) in values.iter().enumerate() {
        outcome.record(*value, start + ChronoDuration::days(ix as i64));
    }
    outcome
}

fn active(used: u32) -> HiveOutcome {
    let mut outcome = tracking(&[14.0, 11.0, 8.0]);
    outcome.status = OutcomeStatus::Active;
    outcome.target = Some(5.0);
    outcome.weekly_turns = Some(60);
    outcome.week = Some(week_of(today()));
    outcome.turns_used = used;
    outcome
}

fn put(shell: &Shell, outcomes: Vec<HiveOutcome>, cx: &mut Context<Shell>) {
    shell.state.update(cx, |state, cx| {
        state.sidebar_preferences.hive_outcomes = outcomes;
        cx.notify();
    });
}

fn overview<'a>(
    cx: &'a mut TestAppContext,
    engine: crate::state::EngineHandle,
    outcomes: Vec<HiveOutcome>,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        let engine = engine.with_test_capability(HIVE_OUTCOMES_V1);
        shell.state.update(cx, |state, _| {
            state.set_test_engine(engine);
            for device in &mut state.devices {
                device.capabilities.push(HIVE_OUTCOMES_V1.into());
            }
        });
        put(shell, outcomes, cx);
        let files = halterio_proto::hive::HomeFiles {
            home: "/data/hive/b".into(),
            files: vec![],
        };
        shell.fixture_hive_overview("b".into(), files, None, cx);
    });
    settled(&shell, cx);
    settled(&shell, cx);
    (dir, shell, cx)
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    cx.debug_bounds(selector).is_some()
}

/// Every call about an outcome so far, as `(method, id, params)`.
fn calls(requests: &mut Receiver<String>) -> Vec<Value> {
    std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| {
            request["method"] == methods::HIVE_OUTCOME
                || request["method"] == methods::APPROVE_HIVE_OUTCOME
        })
        .collect()
}

fn reply(
    runtime: &tokio::runtime::Runtime,
    replies: &Sender<String>,
    cx: &mut VisualTestContext,
    request: &Value,
    name: &str,
    value: Value,
) {
    let mut frame = json!({ "id": request["id"] });
    frame[name] = value;
    runtime.block_on(async {
        replies.send(frame.to_string()).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
}

#[gpui::test]
fn track_it_sends_exactly_the_text_shown(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![proposed()]);
    // The list only opens the panel: nothing there, or on the card, approves.
    assert!(shown(cx, "hive-outcome-ask-review"));
    assert!(!shown(cx, "hive-outcome-track-it"));
    assert!(!shown(cx, "hive-outcome-measure"));
    press(&shell, cx, "hive-outcome-ask-review");
    cx.run_until_parked();
    assert!(calls(&mut requests).is_empty(), "opening it runs nothing");
    assert!(shown(cx, "hive-outcome-panel"));
    assert!(shown(cx, "hive-outcome-where"));
    assert!(!shown(cx, "hive-outcome-command-more"), "three lines fit");

    // The person changes the command and how often.
    let edited = "pnpm test --run  # \"quoted\" & kept\n\tnode scripts/flaky.js --since=7d";
    change(&shell, cx, |shell, _, cx| {
        assert_eq!(shell.runs_where("b", cx), "Runs on this computer, in /code/web, as you");
        let input = shell.hive.outcomes.panel.as_ref().unwrap().command().unwrap().clone();
        assert_eq!(input.read(cx).text(), COMMAND);
        input.update(cx, |input, cx| input.set_text(edited, cx));
    });
    settled(&shell, cx);
    press(&shell, cx, "hive-outcome-every-0");
    press(&shell, cx, "hive-outcome-track-it");
    // A second press while it is on its way sends nothing more.
    press(&shell, cx, "hive-outcome-track-it");
    cx.run_until_parked();
    let sent = calls(&mut requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["method"], methods::APPROVE_HIVE_OUTCOME);
    assert_eq!(
        sent[0]["params"],
        json!({
            "chatId": "b", "id": "o1", "command": edited, "every": "hour", "timeoutSecs": 300,
            "folder": "/code/web",
        })
    );
    // It fails: the panel stays, with what went wrong, and what was typed.
    reply(&runtime, &replies, cx, &sent[0], "err", json!("disk full"));
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-panel-error"));
    press(&shell, cx, "hive-outcome-track-it");
    cx.run_until_parked();
    let sent = calls(&mut requests);
    assert_eq!(sent[0]["params"]["command"], edited);
    reply(&runtime, &replies, cx, &sent[0], "ok", json!({ "outcome": null }));
    settled(&shell, cx);
    assert!(!shown(cx, "hive-outcome-panel"));
}

/// The host answers about a panel that was closed: the one open now stays,
/// with what was typed in it.
#[gpui::test]
fn a_late_answer_leaves_another_panel_open(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![proposed()]);
    press(&shell, cx, "hive-outcome-ask-review");
    press(&shell, cx, "hive-outcome-track-it");
    cx.run_until_parked();
    let sent = calls(&mut requests);
    assert_eq!(sent.len(), 1);
    let mut other = proposed();
    other.id = "o2".into();
    change(&shell, cx, |shell, window, cx| {
        shell.close_outcome_panel(cx);
        put(shell, vec![other.clone()], cx);
        shell.open_outcome_review("b", &other, window, cx);
        let input = shell.hive.outcomes.panel.as_ref().unwrap().command().unwrap().clone();
        input.update(cx, |input, cx| input.set_text("echo mine", cx));
    });
    settled(&shell, cx);
    reply(&runtime, &replies, cx, &sent[0], "ok", json!({ "outcome": null }));
    settled(&shell, cx);
    shell.read_with(cx, |shell, cx| {
        let input = shell.hive.outcomes.panel.as_ref().unwrap().command().unwrap();
        assert_eq!(input.read(cx).text(), "echo mine");
    });
}

#[gpui::test]
fn a_command_that_is_empty_hidden_or_replaced_cant_be_approved(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![proposed()]);
    press(&shell, cx, "hive-outcome-ask-review");
    for bad in ["", "   \n", "echo 1\u{202e}2", "echo\u{200b}1"] {
        change(&shell, cx, |shell, _, cx| {
            let input = shell.hive.outcomes.panel.as_ref().unwrap().command().unwrap().clone();
            input.update(cx, |input, cx| input.set_text(bad, cx));
        });
        settled(&shell, cx);
        assert!(shown(cx, "hive-outcome-panel-error"), "{bad:?}");
        press(&shell, cx, "hive-outcome-track-it");
        change(&shell, cx, |shell, _, cx| shell.track_it(cx));
    }
    // Taller than the field: it says so, right under it.
    change(&shell, cx, |shell, _, cx| {
        let input = shell.hive.outcomes.panel.as_ref().unwrap().command().unwrap().clone();
        let long = (0..60).map(|n| format!("echo {n}")).collect::<Vec<_>>().join("\n");
        input.update(cx, |input, cx| input.set_text(long, cx));
    });
    settled(&shell, cx);
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-command-more"));
    // The keyboard's Save doesn't approve: only the button does.
    let save = if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" };
    cx.simulate_keystrokes(save);
    // The bug proposed another one meanwhile: this panel is about the old.
    change(&shell, cx, |shell, _, cx| {
        let mut other = proposed();
        other.id = "o2".into();
        put(shell, vec![other], cx);
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-panel-error"));
    press(&shell, cx, "hive-outcome-track-it");
    change(&shell, cx, |shell, _, cx| shell.track_it(cx));
    cx.run_until_parked();
    assert!(calls(&mut requests).is_empty());
    press(&shell, cx, "hive-outcome-panel-cancel");
    assert!(!shown(cx, "hive-outcome-panel"));
}

#[gpui::test]
fn setting_a_goal_starts_from_what_the_bug_suggests(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![tracking(&[14.0])]);
    press(&shell, cx, "hive-outcome-ask-set-goal");
    change(&shell, cx, |shell, _, cx| {
        let (target, turns) = shell.hive.outcomes.panel.as_ref().unwrap().fields().unwrap();
        assert_eq!((target.read(cx).text(), turns.read(cx).text()), ("5", "60"));
        let (target, turns) = (target.clone(), turns.clone());
        target.update(cx, |input, cx| input.set_text("a few", cx));
        turns.update(cx, |input, cx| input.set_text("40", cx));
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-panel-error"), "checked as it is typed");
    press(&shell, cx, "hive-outcome-goal-save");
    change(&shell, cx, |shell, _, cx| {
        let (target, _) = shell.hive.outcomes.panel.as_ref().unwrap().fields().unwrap();
        target.clone().update(cx, |input, cx| input.set_text("4.5", cx));
    });
    settled(&shell, cx);
    press(&shell, cx, "hive-outcome-goal-save");
    cx.run_until_parked();
    let sent = calls(&mut requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0]["params"],
        json!({
            "chatId": "b",
            "action": { "kind": "setGoal", "id": "o1", "target": 4.5, "weeklyTurns": 40 },
        })
    );
}

#[gpui::test]
fn the_card_measures_and_asks_before_it_ends(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![active(31)]);
    for selector in [
        "hive-outcome-value",
        "hive-outcome-chart",
        "hive-outcome-budget",
        "hive-outcome-measured",
        "hive-outcome-edit",
    ] {
        assert!(shown(cx, selector), "{selector}");
    }
    assert!(!shown(cx, "hive-outcome-ask"), "nothing to ask");
    press(&shell, cx, "hive-outcome-end");
    cx.run_until_parked();
    assert!(calls(&mut requests).is_empty(), "asked first");
    press(&shell, cx, "hive-outcome-keep");
    press(&shell, cx, "hive-outcome-measure");
    cx.run_until_parked();
    let sent = calls(&mut requests);
    assert_eq!(sent[0]["params"]["action"], json!({ "kind": "measureNow", "id": "o1" }));
    reply(&runtime, &replies, cx, &sent[0], "err", json!("offline"));
    settled(&shell, cx);
    assert!(
        toasts(cx).iter().any(|toast| toast.starts_with("Couldn’t measure it")),
        "{:?}",
        toasts(cx)
    );
    press(&shell, cx, "hive-outcome-end");
    press(&shell, cx, "hive-outcome-end-now");
    cx.run_until_parked();
    let sent = calls(&mut requests);
    assert_eq!(sent[0]["params"]["action"], json!({ "kind": "end", "id": "o1" }));
}

#[gpui::test]
fn what_it_asks_leads_needs_you_and_counts(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![active(60)]);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.sidebar_preferences.hive_needs = vec![halterio_proto::hive::HiveNeeds {
                session_id: "b".into(),
                items: vec!["Name the new bug".into()],
                updated_at: Utc::now(),
                from: Vec::new(),
                snoozed: Vec::new(),
            }];
        });
        let row = shell.hive_rows(cx).remove(0);
        assert_eq!(row.line.attention.as_deref(), Some("2 need you"));
        assert!(digest_needs_you(shell.state.read(cx), "b"));
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-ask-add-turns"));
    let ask = cx.debug_bounds("hive-outcome-ask").unwrap();
    let line = cx.debug_bounds("hive-overview-need-0").unwrap();
    assert!(ask.top() < line.top(), "the outcome's is the first line");
    press(&shell, cx, "hive-outcome-ask-add-turns");
    cx.run_until_parked();
    assert_eq!(
        calls(&mut requests)[0]["params"]["action"],
        json!({ "kind": "addTurns", "id": "o1", "turns": 20 })
    );

    // Reached, and failing: their own buttons, ending asked again in place.
    let mut reached = active(10);
    reached.id = "o2".into();
    reached.status = OutcomeStatus::Reached;
    change(&shell, cx, |shell, _, cx| {
        shell.hive.outcomes.busy.clear();
        put(shell, vec![reached], cx)
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-ask-new-target"));
    press(&shell, cx, "hive-outcome-ask-end");
    assert!(shown(cx, "hive-outcome-ask-keep"));
    let mut failing = active(10);
    failing.failures = 3;
    failing.failure = Some("exit 1".into());
    change(&shell, cx, |shell, _, cx| put(shell, vec![failing], cx));
    settled(&shell, cx);
    assert!(shown(cx, "hive-outcome-ask-measure-again"));
    assert!(!shown(cx, "hive-outcome-failure"), "said once, where it is asked");
    let mut once = active(10);
    once.failures = 1;
    once.failure = Some("exit 1".into());
    change(&shell, cx, |shell, _, cx| put(shell, vec![once], cx));
    settled(&shell, cx);
    assert!(!shown(cx, "hive-outcome-ask"));
    assert!(shown(cx, "hive-outcome-failure"));
}

#[gpui::test]
fn with_no_outcome_one_line_asks_the_bug_for_one(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![]);
    let draft = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            shell.composer.read(cx).input.read(cx).text().to_owned()
        })
    };
    press(&shell, cx, "hive-outcome-track");
    assert_eq!(draft(&shell, cx), TRACK_PREFILL);
    cx.run_until_parked();
    assert!(calls(&mut requests).is_empty(), "the person sends it");
    // What is typed there stays.
    change(&shell, cx, |shell, _, cx| {
        let input = shell.composer.read(cx).input.clone();
        input.update(cx, |input, cx| input.set_text("my own words", cx));
    });
    press(&shell, cx, "hive-outcome-track");
    assert_eq!(draft(&shell, cx), "my own words");
}

/// A bug on a paired computer that publishes no outcome here: its host is
/// asked, where it knows how.
#[gpui::test]
fn a_paired_host_is_asked_only_when_it_knows_outcomes(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, vec![]);
    change(&shell, cx, |shell, _, cx| {
        assert_eq!(shell.outcome_get_params("b", cx), None, "this computer's own");
        shell.state.update(cx, |state, _| {
            state.chats.iter_mut().find(|chat| chat.id == "b").unwrap().device_id =
                "remote".into();
        });
        assert_eq!(
            shell.outcome_get_params("b", cx),
            Some(json!({
                "chatId": "b", "targetDeviceId": "remote", "action": { "kind": "get" },
            }))
        );
        shell.keep_outcome("b", Some(active(1)), cx);
        assert_eq!(shell.bug_outcome("b", cx), Some(active_like(shell, cx)));
        // A row here is newer than any answer.
        let mut synced = active(1);
        synced.title = "Synced".into();
        put(shell, vec![synced], cx);
        assert_eq!(shell.bug_outcome("b", cx).unwrap().title, "Synced");
        assert_eq!(shell.outcome_get_params("b", cx), None);
        shell.keep_outcome("b", Some(active(1)), cx);
        put(shell, vec![], cx);
        assert_eq!(shell.bug_outcome("b", cx), None);
        // An older host is never asked, and shows nothing.
        shell.state.update(cx, |state, _| {
            for device in &mut state.devices {
                device.capabilities.clear();
            }
        });
        assert_eq!(shell.outcome_get_params("b", cx), None);
    });
    settled(&shell, cx);
    assert!(!shown(cx, "hive-outcome-track"));
}

fn active_like(shell: &Shell, cx: &App) -> HiveOutcome {
    let kept = shell.bug_outcome("b", cx).unwrap();
    assert_eq!((kept.id.as_str(), kept.turns_used), ("o1", 1));
    kept
}

fn points(values: &[f64]) -> Vec<OutcomePoint> {
    let start = Utc::now();
    values
        .iter()
        .enumerate()
        .map(|(ix, value)| OutcomePoint {
            at: start + ChronoDuration::days(ix as i64),
            value: *value,
        })
        .collect()
}

#[test]
fn the_trend_fits_its_plot_with_any_number_of_measurements() {
    assert_eq!(
        Plot::of(&[], Some(5.0)),
        Plot { line: vec![], target: None }
    );
    // One, alone and with a target under it.
    assert_eq!(Plot::of(&points(&[8.0]), None).line, [(0.0, 0.5)]);
    let one = Plot::of(&points(&[8.0]), Some(5.0));
    assert_eq!((one.line[0], one.target), ((0.0, 0.0), Some(1.0)));
    let two = Plot::of(&points(&[14.0, 8.0]), Some(5.0));
    assert_eq!(two.line[0], (0.0, 0.0));
    assert_eq!(two.line[1].0, 1.0);
    assert!((two.line[1].1 - 2.0 / 3.0).abs() < 1e-6);
    // Flat, on its target or with none.
    let flat = Plot::of(&points(&[3.0; 4]), Some(3.0));
    assert!(flat.line.iter().all(|(_, down)| *down == 0.5));
    assert_eq!(flat.target, Some(0.5));
    // Ninety, all inside, in order; a target far off stays inside too.
    let many: Vec<f64> = (0..90).map(|n| 40.0 + (n as f64 * 0.7).sin() * 9.0).collect();
    let plot = Plot::of(&points(&many), Some(-200.0));
    assert_eq!(plot.line.len(), 90);
    assert!(plot.line.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert!(
        plot.line
            .iter()
            .all(|(across, down)| (0.0..=1.0).contains(across) && (0.0..=1.0).contains(down))
    );
    assert_eq!(plot.target, Some(1.0));
    // Two at the same moment: spread by their order.
    let at = Utc::now();
    let same = [1.0, 2.0].map(|value| OutcomePoint { at, value });
    assert_eq!(Plot::of(&same, None).line, [(0.0, 1.0), (1.0, 0.0)]);
}

#[test]
fn the_trend_says_its_numbers() {
    assert_eq!(spoken(&proposed()), "Flaky tests: not measured yet.");
    assert_eq!(
        spoken(&active(1)),
        "Flaky tests: 14, 11, 8. Target 5 or less."
    );
    let many: Vec<f64> = (0..90).map(f64::from).collect();
    assert_eq!(
        spoken(&tracking(&many)),
        "Flaky tests: 90 measurements, from 0 to 89. Lowest 0, highest 89."
    );
    assert_eq!(spoken(&tracking(&[7.0])), "Flaky tests: 7.");
}

#[test]
fn its_words() {
    assert_eq!(brief(&proposed()), "Proposed");
    assert_eq!(brief(&tracking(&[])), "Not measured yet");
    assert_eq!(brief(&tracking(&[14.0])), "14");
    assert_eq!(brief(&active(1)), "8 · target 5");
    assert_eq!(budget_words(&active(31), today()).as_deref(), Some("31 of 60 turns"));
    assert_eq!(budget_words(&tracking(&[1.0]), today()), None);
    assert_eq!(
        goal_line(60),
        "It starts working on this by itself, at most 60 turns a week. Your own messages don’t count."
    );
    assert!(goal_line(1).contains("at most 1 turn a week"));
    assert!(more_line("a\nb\nc").contains("all 3 lines"));
    assert!(more_line("one long line").contains("all of it"));
}

#[test]
fn a_goal_is_checked_as_it_is_typed() {
    assert_eq!(parse_target(" 4.5 "), Ok(4.5));
    assert_eq!(parse_target("-3"), Ok(-3.0));
    assert_eq!(parse_target("2 %"), Ok(2.0));
    for bad in ["", "  ", "%", "a few", "1,000", "NaN", "inf", "5 ms"] {
        assert!(parse_target(bad).is_err(), "{bad:?}");
    }
    assert_eq!(parse_turns("60"), Ok(60));
    assert_eq!(parse_turns("1000"), Ok(1000));
    for bad in ["", "0", "-1", "1001", "6.5", "many"] {
        assert!(parse_turns(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_folder_is_said_from_the_person_s_home() {
    assert_eq!(tilde("/Users/ana/code/kestrel"), "~/code/kestrel");
    assert_eq!(tilde("/home/ana"), "~");
    assert_eq!(tilde("C:\\Users\\ana\\code"), "~\\code");
    for kept in ["/srv/infra", "/Users", "D:\\code", ""] {
        assert_eq!(tilde(kept), kept);
    }
}
