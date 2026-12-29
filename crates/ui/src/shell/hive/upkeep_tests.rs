//! Upkeep in a bug's menu (H14), with real clicks against a fake engine:
//! "Tidy its notes at night" sends the switch, "Look around on weekday
//! mornings…" saves one timer, and nothing is sent until the person clicks.

use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{
    accept_mutates, fake_engine, press, runtime, toasts,
};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::automations::AutomationsSnapshot;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

/// Bug `b` with its timers known (none yet), its menu open.
fn menu<'a>(
    cx: &'a mut TestAppContext,
    engine: crate::state::EngineHandle,
    timers: AutomationsSnapshot,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell.state.update(cx, |state, _| state.set_test_engine(engine));
        shell.fixture_hive_timers("b".into(), timers, cx);
        shell.fixture_open_bug_menu("b".into(), cx);
    });
    settled(&shell, cx);
    (dir, shell, cx)
}

/// How many items the open menu shows.
fn items(cx: &mut VisualTestContext) -> usize {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    const ITEMS: [&str; 10] = [
        "hive-menu-0", "hive-menu-1", "hive-menu-2", "hive-menu-3", "hive-menu-4",
        "hive-menu-5", "hive-menu-6", "hive-menu-7", "hive-menu-8", "hive-menu-9",
    ];
    ITEMS
        .iter()
        .filter(|selector| cx.debug_bounds(selector).is_some())
        .count()
}

fn calls(requests: &mut Receiver<String>, method: &str) -> Vec<Value> {
    std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == method)
        .collect()
}

fn reply(
    runtime: &tokio::runtime::Runtime,
    replies: &Sender<String>,
    cx: &mut VisualTestContext,
    reply: Value,
) {
    runtime.block_on(async {
        replies.send(reply.to_string()).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_menu_turns_tidying_on_and_sends_nothing_before(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = menu(cx, engine, AutomationsSnapshot::default());
    // Opening the menu spends nothing.
    assert!(calls(&mut requests, halterio_rpc::methods::MUTATE).is_empty());
    // Overview, New conversation (H13: this engine keeps them), Edit…, news,
    // Pause, Tidy, Look around, Save as template… (H18), Take out.
    assert_eq!(items(cx), 9);
    press(&shell, cx, "hive-menu-5");
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ops, [json!({ "op": "setHiveTidyNotes", "chatId": "b", "on": true })]);

    assert_eq!(
        crate::user_error::sidebar_action(
            &json!({ "op": "setHiveTidyNotes", "chatId": "b", "on": false })
        ),
        "change the notes tidy-up"
    );
}

#[gpui::test]
fn look_around_saves_one_timer_on_the_bugs_computer(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = menu(cx, engine, AutomationsSnapshot::default());
    assert!(calls(&mut requests, halterio_rpc::methods::SAVE_AUTOMATION).is_empty());
    press(&shell, cx, "hive-menu-6");
    let saved = calls(&mut requests, halterio_rpc::methods::SAVE_AUTOMATION);
    assert_eq!(saved.len(), 1);
    let params = &saved[0]["params"];
    assert!(params.get("targetDeviceId").is_none(), "this computer's");
    let automation = &params["automation"];
    assert_eq!(automation["name"], "b: look around");
    assert_eq!(automation["action"]["kind"], "message_chat");
    assert_eq!(automation["action"]["chat"], "b");
    assert!(automation["action"]["prompt"]
        .as_str()
        .unwrap()
        .starts_with(halterio_proto::hive::LOOK_AROUND_MARK));
    assert_eq!(automation["preflight"]["kind"], "no_new_commits");
    assert_eq!(automation["policy"]["maxRunsPerHour"], 1);
    assert_eq!(automation["triggers"][0]["preset"], "weekdays");
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": saved[0]["id"], "ok": automation }),
    );
    assert_eq!(toasts(cx), ["b will look around on weekday mornings"]);

    // Right after the reply, before the timers are read again, the menu
    // already knows: no second look-around from a stale snapshot.
    change(&shell, cx, |shell, _, cx| shell.fixture_open_bug_menu("b".into(), cx));
    settled(&shell, cx);
    assert_eq!(items(cx), 8, "hidden from the saved reply");
    assert!(calls(&mut requests, halterio_rpc::methods::SAVE_AUTOMATION).is_empty());

    // Once the bug's timers have it, the item is gone.
    let mut made: halterio_proto::automations::Automation =
        serde_json::from_value(automation.clone()).unwrap();
    made.id = "aut_look".into();
    change(&shell, cx, |shell, _, cx| {
        shell.fixture_hive_timers(
            "b".into(),
            AutomationsSnapshot {
                automations: vec![halterio_proto::automations::AutomationView {
                    automation: made,
                    next_run_at: None,
                    last_run: None,
                    activity: Vec::new(),
                    error: None,
                    consecutive_failures: 0,
                    running: 0,
                    queued: 0,
                    project_name: None,
                    stopped: None,
                    webhook_calls: Vec::new(),
                    unheld: None,
                }],
                ..Default::default()
            },
            cx,
        );
        shell.fixture_open_bug_menu("b".into(), cx);
    });
    settled(&shell, cx);
    assert_eq!(items(cx), 8, "no second look-around");
}

#[gpui::test]
fn a_refused_look_around_says_so(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = menu(cx, engine, AutomationsSnapshot::default());
    press(&shell, cx, "hive-menu-6");
    let saved = calls(&mut requests, halterio_rpc::methods::SAVE_AUTOMATION);
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": saved[0]["id"], "err": "failed: disk full" }),
    );
    let shown = toasts(cx);
    assert_eq!(shown.len(), 1);
    assert!(shown[0].starts_with("Couldn’t add the look-around timer"), "{shown:?}");
}
