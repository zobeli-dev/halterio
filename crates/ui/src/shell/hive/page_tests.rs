//! The Hive page (H21): how it opens, what it lists and in which order, and
//! that a line is answered there without leaving it.

use super::page::columns;
use super::tests::{bug_row, seed, set_status};
use super::*;
use crate::settings::HiveSort;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{accept_mutates, fake_engine, press, runtime};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::capabilities::HIVE_OUTCOMES_V1;
use halterio_proto::hive::HiveNeeds;
use serde_json::{Value, json};

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    cx.debug_bounds(selector).is_some()
}

fn needs(bug: &str, item: &str) -> HiveNeeds {
    HiveNeeds {
        session_id: bug.into(),
        items: vec![item.into()],
        updated_at: Utc::now(),
        from: Vec::new(),
        snoozed: Vec::new(),
    }
}

/// Bugs a, b and c, in that order in the sidebar; c and b each have a line.
fn three(shell: &mut Shell, cx: &mut Context<Shell>) {
    seed(shell, cx);
    shell.state.update(cx, |state, _| {
        state.sidebar_preferences.hive = vec![
            bug_row("a", Species::Ant, 1),
            bug_row("b", Species::Bee, 2),
            bug_row("c", Species::Firefly, 3),
        ];
        state.sidebar_preferences.hive_needs = vec![
            needs("b", "Ship it? [Now (suggested) | Tomorrow]"),
            needs("c", "Name the release"),
        ];
    });
}

fn page(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Shell>, &mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        three(shell, cx);
        shell.open_hive_page(cx);
    });
    settled(&shell, cx);
    settled(&shell, cx);
    (dir, shell, cx)
}

#[test]
fn it_lays_out_one_two_or_three_cards_a_row() {
    assert_eq!([320.0, 599.0, 600.0, 939.0, 940.0, 1080.0].map(columns), [1, 1, 2, 2, 3, 3]);
}

#[gpui::test]
fn the_word_opens_it_and_the_rest_of_the_header_folds(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        three(shell, cx);
        shell.open_chat("a".into(), cx);
    });
    settled(&shell, cx);
    let folded = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, _| shell.hive.collapsed)
    };
    let before = folded(&shell, cx);
    press(&shell, cx, "hive-word");
    shell.read_with(cx, |shell, _| assert_eq!(shell.route, Route::Hive));
    assert_eq!(folded(&shell, cx), before, "opening it doesn't fold the section");
    assert!(shown(cx, "hive-page"));
    // Back goes to the session, forward to the page.
    change(&shell, cx, |shell, _, cx| shell.navigate_back(cx));
    settled(&shell, cx);
    shell.read_with(cx, |shell, cx| {
        assert_eq!(shell.route, Route::Chat);
        assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("a"));
    });
    change(&shell, cx, |shell, _, cx| shell.navigate_forward(cx));
    settled(&shell, cx);
    shell.read_with(cx, |shell, _| assert_eq!(shell.route, Route::Hive));
}

#[gpui::test]
fn what_needs_you_comes_first_or_the_sidebar_s_order(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = page(cx);
    let order = |shell: &Shell, cx: &App| -> Vec<String> {
        shell
            .hive_cards(cx)
            .iter()
            .map(|card| card.row.chat_id.clone())
            .collect()
    };
    change(&shell, cx, |shell, _, cx| {
        let sidebar: Vec<String> =
            shell.hive_rows(cx).iter().map(|row| row.chat_id.clone()).collect();
        let first = order(shell, cx);
        assert_eq!(first.last().map(String::as_str), Some("a"), "it needs nothing");
        let waiting: Vec<usize> = shell.hive_cards(cx).iter().map(|card| card.waiting()).collect();
        assert_eq!(waiting, [1, 1, 0]);
        shell.settings.hive_sort = HiveSort::Sidebar;
        assert_eq!(order(shell, cx), sidebar);
        // A bug that asks its own question waits for the person too.
        shell.settings.hive_sort = HiveSort::NeedsYouFirst;
        set_status(shell, "a", "awaitingInput", cx);
        assert_eq!(order(shell, cx), sidebar);
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-page-question-a"));
    for selector in ["hive-card-a", "hive-card-b", "hive-card-c", "hive-page-sort"] {
        assert!(shown(cx, selector), "{selector}");
    }
}

#[gpui::test]
fn a_line_is_answered_in_place(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = page(cx);
    change(&shell, cx, |shell, _, cx| {
        let engine = engine.with_test_capability(HIVE_OUTCOMES_V1);
        shell
            .state
            .update(cx, |state, _| state.set_test_engine(engine));
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-need-c-0-later"));
    press(&shell, cx, "hive-need-b-0-choice-0");
    cx.run_until_parked();
    let sent: Vec<Value> = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == methods::QUEUE_MESSAGE)
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["chatId"], "b");
    assert_eq!(sent[0]["params"]["text"], "> Ship it?\n\nNow");
    shell.read_with(cx, |shell, _| assert_eq!(shell.route, Route::Hive, "still on the page"));
    // The line itself opens its bug.
    press(&shell, cx, "hive-page-need-c-0");
    shell.read_with(cx, |shell, cx| {
        assert_eq!(shell.route, Route::Chat);
        assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("c"));
    });
}

#[gpui::test]
fn a_paused_bug_resumes_from_its_card(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = page(cx);
    assert!(!shown(cx, "hive-page-resume-a"));
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.set_test_engine(engine);
            state.sidebar_preferences.hive[0].paused = true;
        });
    });
    settled(&shell, cx);
    press(&shell, cx, "hive-page-resume-a");
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(ops[0]["chatId"], "a");
    assert_eq!(ops[0]["paused"], json!(false));
    shell.read_with(cx, |shell, _| assert_eq!(shell.route, Route::Hive));
    press(&shell, cx, "hive-card-a");
    shell.read_with(cx, |shell, cx| {
        assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("a"));
    });
}

#[gpui::test]
fn with_no_bugs_it_says_what_one_is(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = page(cx);
    assert!(!shown(cx, "hive-page-empty"));
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| state.sidebar_preferences.hive.clear());
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-page-empty"));
    assert!(!shown(cx, "hive-page-sort"));
    press(&shell, cx, "hive-page-new");
    shell.read_with(cx, |shell, _| assert!(shell.hive.overlay_open()));
}
