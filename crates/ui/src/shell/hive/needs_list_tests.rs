//! "Needs you" as one block (H19): putting a line off, letting it go and
//! bringing it back, the suggested answer, a conversation's line answered in
//! that conversation, and a named pull request. Driven with real clicks.

use super::needs_list::{bug_needs, Fold, PutOff};
use super::needs::digest_needs_you;
use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{
    accept_mutates, fake_engine, press, runtime, toasts,
};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::hive::{HiveNeeds, NeedSnooze, need_key};
use halterio_proto::session_pull_requests::{PullRequestLinkSource, SessionPullRequest};
use serde_json::{Value, json};

const PLAIN: &str = "Name the new bug";
const FLAKE: &str = "The totals test is flaky [Fix first (suggested) | Quarantine it]";

fn needs(items: &[&str], snoozed: &[(&str, Option<i64>)]) -> HiveNeeds {
    HiveNeeds {
        session_id: "b".into(),
        items: items.iter().map(|item| (*item).to_owned()).collect(),
        updated_at: Utc::now(),
        from: Vec::new(),
        snoozed: snoozed
            .iter()
            .map(|(item, until_ms)| NeedSnooze {
                item: need_key(item),
                until_ms: *until_ms,
            })
            .collect(),
    }
}

fn set_needs(shell: &Shell, needs: HiveNeeds, cx: &mut Context<Shell>) {
    shell.state.update(cx, |state, cx| {
        state.sidebar_preferences.hive_needs = vec![needs];
        cx.notify();
    });
}

fn capable(engine: crate::state::EngineHandle) -> crate::state::EngineHandle {
    engine.with_test_capability(halterio_proto::capabilities::HIVE_OUTCOMES_V1)
}

fn overview<'a>(
    cx: &'a mut TestAppContext,
    engine: crate::state::EngineHandle,
    row: HiveNeeds,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell
            .state
            .update(cx, |state, _| state.set_test_engine(engine));
        set_needs(shell, row, cx);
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

fn attention(shell: &Shell, cx: &App) -> Option<String> {
    shell.hive_rows(cx)[0]
        .line
        .attention
        .as_ref()
        .map(ToString::to_string)
}

#[gpui::test]
fn a_line_put_off_is_neither_listed_nor_counted(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let later = Utc::now().timestamp_millis() + 3_600_000;
    let row = needs(&[PLAIN, FLAKE, "Third"], &[(PLAIN, Some(later)), ("Third", None)]);
    let (_dir, shell, cx) = overview(cx, capable(engine), row);
    shell.read_with(cx, |shell, cx| {
        assert_eq!(attention(shell, cx).as_deref(), Some("1 needs you"));
        assert!(digest_needs_you(shell.state.read(cx), "b"));
        let listed = bug_needs(shell.state.read(cx), "b", &[], Utc::now());
        assert_eq!(listed.lines.len(), 1);
        assert_eq!(listed.lines[0].suggested, Some(0));
        assert_eq!(
            listed.put_off,
            [
                PutOff {
                    bug: "b".into(),
                    item: PLAIN.into(),
                    text: PLAIN.into(),
                    until_ms: Some(later),
                },
                PutOff {
                    bug: "b".into(),
                    item: "Third".into(),
                    text: "Third".into(),
                    until_ms: None,
                },
            ]
        );
    });
    assert!(shown(cx, "hive-overview-need-0"));
    assert!(!shown(cx, "hive-overview-need-1"));
    // Folded until asked for.
    assert!(shown(cx, "hive-put-off"));
    assert!(!shown(cx, "hive-put-off-0"));

    // Everything put off: the bug asks for nothing, in any count.
    change(&shell, cx, |shell, _, cx| {
        set_needs(shell, needs(&[PLAIN], &[(PLAIN, None)]), cx)
    });
    settled(&shell, cx);
    shell.read_with(cx, |shell, cx| {
        assert_eq!(attention(shell, cx), None);
        assert!(!digest_needs_you(shell.state.read(cx), "b"));
        assert!(!shell.hive.needs.menu_open());
    });
    assert!(!shown(cx, "hive-overview-need-0"));
}

#[gpui::test]
fn bringing_a_line_back_asks_the_engine_to(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let row = needs(&[PLAIN, FLAKE], &[(FLAKE, None)]);
    let (_dir, shell, cx) = overview(cx, capable(engine), row);
    press(&shell, cx, "hive-put-off");
    assert!(shown(cx, "hive-put-off-0"));
    press(&shell, cx, "hive-bring-back-0");
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(
        ops,
        [json!({ "op": "snoozeHiveNeed", "chatId": "b", "item": FLAKE, "restore": true })]
    );
    press(&shell, cx, "hive-put-off");
    assert!(!shown(cx, "hive-put-off-0"), "folds again");
}

#[gpui::test]
fn later_puts_a_line_off_or_lets_it_go_and_can_be_undone(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, capable(engine), needs(&[PLAIN, FLAKE], &[]));
    press(&shell, cx, "hive-need-0-later");
    assert!(shown(cx, "hive-later-0"), "the presets of the inbox");
    let first = crate::shell::sidebar_snooze::snooze_presets(chrono::Local::now())[0].until;
    press(&shell, cx, "hive-later-0");
    shell.read_with(cx, |shell, _| assert!(!shell.hive.needs.menu_open()));
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0]["op"], "snoozeHiveNeed");
    assert_eq!(ops[0]["item"], PLAIN);
    let until = ops[0]["untilMs"].as_i64().unwrap();
    assert!((until - first.timestamp_millis()).abs() < 60_000, "{until}");
    assert!(
        toasts(cx).iter().any(|toast| toast.starts_with("Put off until")),
        "{:?}",
        toasts(cx)
    );

    press(&shell, cx, "hive-need-1-later");
    press(&shell, cx, "hive-later-let-go");
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ops, [json!({ "op": "snoozeHiveNeed", "chatId": "b", "item": FLAKE })]);

    // Once its row says so, Undo brings it back.
    change(&shell, cx, |shell, _, cx| {
        set_needs(shell, needs(&[PLAIN, FLAKE], &[(FLAKE, None)]), cx);
        shell.undo_newest(cx);
    });
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(
        ops,
        [json!({ "op": "snoozeHiveNeed", "chatId": "b", "item": FLAKE, "restore": true })]
    );
}

/// An engine from before H19 can't keep a line put off: nothing offers it.
#[gpui::test]
fn an_older_engine_offers_no_later(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let engine = engine.with_test_engine_info(|info| info.capabilities.clear());
    let (_dir, _shell, cx) = overview(cx, engine, needs(&[PLAIN], &[]));
    assert!(shown(cx, "hive-overview-need-0"));
    assert!(!shown(cx, "hive-need-0-later"));
}

#[gpui::test]
fn a_line_comes_back_when_its_time_is_up_with_no_action(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, capable(engine), needs(&[PLAIN], &[]));
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.hive.needs.wakes_at(), None, "nothing waits, no timer")
    });
    // The rule reads the real clock; the timer runs on the test's.
    let until = Utc::now().timestamp_millis() + 400;
    let far = until + 86_400_000;
    change(&shell, cx, |shell, _, cx| {
        let row = needs(&[PLAIN, FLAKE], &[(PLAIN, Some(until)), (FLAKE, Some(far))]);
        set_needs(shell, row, cx);
        shell.sync_dock_badge(cx);
        assert_eq!(attention(shell, cx), None);
    });
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.hive.needs.wakes_at(), Some(until), "one timer, the soonest")
    });
    std::thread::sleep(std::time::Duration::from_millis(420));
    let notified = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = notified.clone();
    let _watch = cx.update(|_, cx| cx.observe(&shell, move |_, _| seen.set(seen.get() + 1)));
    cx.executor().advance_clock(std::time::Duration::from_millis(1_000));
    cx.run_until_parked();
    assert!(notified.get() > 0, "the timer redraws by itself");
    shell.read_with(cx, |shell, cx| {
        assert_eq!(attention(shell, cx).as_deref(), Some("1 needs you"));
        assert!(digest_needs_you(shell.state.read(cx), "b"));
        assert_eq!(shell.hive.needs.wakes_at(), Some(far), "then the next one");
    });
    assert!(shown(cx, "hive-overview-need-0"));
}

/// H13's line with answers: buttons, and the tap goes to the conversation.
#[gpui::test]
fn a_conversation_s_line_is_answered_in_that_conversation(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let mut row = needs(&["Retry how often? [3 tries | 5 tries]", FLAKE], &[]);
    row.from = vec!["a".into(), "b".into()];
    let (_dir, shell, cx) = overview(cx, capable(engine), row);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.sidebar_preferences.hive_threads = vec![halterio_proto::hive::HiveThread {
                session_id: "a".into(),
                bug_id: "b".into(),
                created_at: Utc::now(),
            }];
        });
        let needs = bug_needs(shell.state.read(cx), "b", &[], Utc::now());
        assert_eq!(needs.lines[0].text.as_ref(), "Retry how often?");
        assert_eq!(needs.lines[0].thread.as_deref(), Some("a"));
        assert_eq!(needs.lines[1].thread, None);
    });
    settled(&shell, cx);
    press(&shell, cx, "hive-need-0-choice-1");
    press(&shell, cx, "hive-need-1-choice-0");
    cx.run_until_parked();
    let sent: Vec<Value> = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == methods::QUEUE_MESSAGE)
        .map(|request| request["params"].clone())
        .collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0]["chatId"], "a");
    assert_eq!(sent[0]["text"], "> Retry how often?\n\n5 tries");
    assert_eq!(sent[1]["chatId"], "b");
    // The mark is for the person; the answer is the words.
    assert_eq!(sent[1]["text"], "> The totals test is flaky\n\nFix first");
}

#[gpui::test]
fn a_named_pull_request_of_the_crew_can_be_opened(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(
        cx,
        capable(engine),
        needs(&["Merge PR #413", "Merge PR #9"], &[]),
    );
    assert!(!shown(cx, "hive-need-0-pull"), "no linked one has that number");
    let url = "https://github.com/kestrel/shop/pull/413";
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.sidebar_preferences.pull_requests = vec![SessionPullRequest {
                session_id: "b-1".into(),
                url: url.into(),
                source: PullRequestLinkSource::Agent,
                linked_at_ms: 0,
                summary: None,
            }];
        });
        let needs = bug_needs(shell.state.read(cx), "b", &[], Utc::now());
        assert_eq!(needs.lines[0].pull.as_deref(), Some(url));
        assert_eq!(needs.lines[1].pull, None);
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-need-0-pull"));
    assert!(!shown(cx, "hive-need-1-pull"));
    press(&shell, cx, "hive-need-0-pull");
    assert_eq!(cx.opened_url().as_deref(), Some(url));
}

#[test]
fn the_two_lists_fold_on_their_own() {
    assert_ne!(Fold::Bug("b".into()), Fold::Page);
    assert_ne!(Fold::Bug("b".into()), Fold::Bug("c".into()));
}
