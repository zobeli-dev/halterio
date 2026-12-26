//! The Overview's Schedule (H8): which timers it lists and what each says,
//! and the switch, driven with real clicks against a fake engine.

use super::schedule::{Host, timer_rows};
use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime, toasts};
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::HarnessId;
use halterio_proto::automations::{
    AutomationRun, AutomationView, AutomationsSnapshot, Outcome, PendingChange, RunStatus,
    RunTrigger, TriggerKind,
};
use halterio_proto::hive_schedule::message_chat_draft;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::mpsc::{Receiver, Sender};

fn timer(id: &str, name: &str, chat: &str) -> AutomationView {
    let mut automation = message_chat_draft(chat, "web", HarnessId::Mock, "UTC");
    automation.id = id.into();
    automation.name = name.into();
    AutomationView {
        automation,
        next_run_at: Some(Utc::now() + chrono::Duration::hours(20)),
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
    }
}

fn done_run() -> AutomationRun {
    AutomationRun {
        id: "run".into(),
        automation_id: "aut_1".into(),
        trigger: RunTrigger {
            kind: TriggerKind::Schedule,
            event_id: None,
            scheduled_for: None,
            fired_at: Utc::now(),
            catch_up: false,
            label: String::new(),
        },
        status: RunStatus::Settled,
        skip_reason: None,
        outcome: Some(Outcome::Done),
        summary: None,
        error: None,
        chat_id: None,
        branch: None,
        diff_stat: None,
        notes: Vec::new(),
        read: true,
        archived: false,
        created_at: Utc::now(),
        started_at: None,
        finished_at: None,
    }
}

/// "Morning check" (on, done last time), "Friday notes" (off) and one paused
/// because its session is gone, all messaging bug `b`; one for another bug.
fn snapshot() -> AutomationsSnapshot {
    let mut morning = timer("aut_1", "Morning check", "b");
    morning.last_run = Some(done_run());
    let mut friday = timer("aut_2", "Friday notes", "b");
    friday.automation.enabled = false;
    friday.next_run_at = None;
    let mut paused = timer("aut_3", "Old check", "b");
    paused.automation.enabled = false;
    paused.next_run_at = None;
    paused.error = Some("The chat this automation messages is archived or gone".into());
    AutomationsSnapshot {
        automations: vec![paused, friday, timer("aut_9", "Elsewhere", "c"), morning],
        ..Default::default()
    }
}

fn next(_: DateTime<Utc>) -> String {
    "tomorrow 09:00".into()
}

fn place(id: &str) -> String {
    match id {
        "" => "this computer".into(),
        other => other.to_uppercase(),
    }
}

#[test]
fn a_bug_here_lists_its_timers_with_what_each_does_next() {
    let snapshot = snapshot();
    let (rows, pending) = timer_rows(
        "b",
        false,
        &Host::Here,
        Some(&snapshot),
        Some(&snapshot),
        &HashMap::new(),
        &place,
        &next,
    );
    let lines: Vec<(&str, &str, &str, bool)> = rows
        .iter()
        .map(|r| (r.name.as_ref(), r.when.as_str(), r.line.text.as_str(), r.on))
        .collect();
    assert_eq!(
        lines,
        [
            (
                "Morning check",
                "Weekdays at 09:00",
                "Next tomorrow 09:00 · last: done",
                true
            ),
            ("Friday notes", "Weekdays at 09:00", "Off", false),
            (
                "Old check",
                "Weekdays at 09:00",
                "Stopped: The session it messages is settled or gone",
                false
            ),
        ],
        "listed once, though the host is this computer"
    );
    assert!(rows[2].line.danger);
    assert!(rows.iter().all(|r| r.opens && r.engine.is_none()));
    assert!(pending.is_empty());
}

/// H11: a paused bug's computer skips its timers, so their rows say that
/// in place of the next run; a timer on another computer keeps its line.
#[test]
fn a_paused_bug_s_timers_say_they_skip() {
    let theirs = snapshot();
    let here = AutomationsSnapshot {
        automations: vec![timer("aut_local", "From here", "b")],
        ..Default::default()
    };
    let studio = Host::Other("studio".into());
    let (rows, _) = timer_rows(
        "b",
        true,
        &studio,
        Some(&theirs),
        Some(&here),
        &HashMap::new(),
        &place,
        &next,
    );
    let lines: Vec<&str> = rows.iter().map(|r| r.line.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "Skips while paused · last: done",
            "Off",
            "Stopped: The session it messages is settled or gone",
            "Next tomorrow 09:00 · runs on this computer",
        ]
    );
}

#[test]
fn a_bug_elsewhere_lists_its_computers_timers_and_this_ones() {
    let theirs = snapshot();
    let here = AutomationsSnapshot {
        automations: vec![timer("aut_local", "From here", "b")],
        pending: vec![PendingChange {
            id: "chg_1".into(),
            automation_id: None,
            proposed: timer("", "Proposed here", "b").automation,
            requested_by_chat: Some("b".into()),
            note: None,
            created_at: Utc::now(),
            unheld: None,
        }],
        ..Default::default()
    };
    let mut flipped = HashMap::new();
    flipped.insert((Some("studio".to_owned()), "aut_1".to_owned()), false);
    let studio = Host::Other("studio".into());
    let (rows, pending) =
        timer_rows("b", false, &studio, Some(&theirs), Some(&here), &flipped, &place, &next);
    assert_eq!(rows.len(), 4);
    // Its own computer's timers say nothing of where they run.
    assert_eq!(rows[0].engine.as_deref(), Some("studio"));
    assert_eq!(rows[0].line.text, "Next tomorrow 09:00 · last: done");
    // A flip shows at once; the engine's state is kept beside it.
    assert!(!rows[0].on && rows[0].engine_on);
    // The page can't show a Direct Link host's automations.
    assert!(!rows[0].opens);
    let local = rows.last().unwrap();
    assert_eq!(local.engine, None);
    assert_eq!(
        local.line.text,
        "Next tomorrow 09:00 · runs on this computer"
    );
    assert!(local.opens);
    // This computer's proposal can be reviewed here.
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].engine, None);

    // On a Cloud computer, its rows open in the page and its proposals show.
    let theirs = AutomationsSnapshot {
        pending: here.pending.clone(),
        ..snapshot()
    };
    let cloud = Host::Cloud("cc".into());
    let (rows, pending) = timer_rows(
        "b",
        false,
        &cloud,
        Some(&theirs),
        None,
        &HashMap::new(),
        &place,
        &next,
    );
    assert!(rows.iter().all(|r| r.opens && r.engine.as_deref() == Some("cc")));
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].engine.as_deref(), Some("cc"));
}

/// Bug `b` open with its Overview, the timers of `snapshot()` standing for
/// its computer's, on a fake engine.
fn overview<'a>(
    cx: &'a mut TestAppContext,
    engine: crate::state::EngineHandle,
    device: &str,
    cloud: bool,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    overview_with(cx, engine, device, cloud, true)
}

/// The same, and with `pin` false nothing stands for the bug's computer:
/// the block reads it as the app does.
fn overview_with<'a>(
    cx: &'a mut TestAppContext,
    engine: crate::state::EngineHandle,
    device: &str,
    cloud: bool,
    pin: bool,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    let device = device.to_owned();
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell.state.update(cx, |state, _| {
            state.set_test_engine(engine);
            let bug = state.chats.iter_mut().find(|chat| chat.id == "b").unwrap();
            bug.device_id = device.clone();
            if cloud {
                state
                    .cloud_computer_devices
                    .insert(device.clone(), "Cloud computer".into());
            }
        });
        let listing = halterio_proto::hive::HomeFiles {
            home: "/data/hive/b".into(),
            files: Vec::new(),
        };
        shell.fixture_hive_overview("b".into(), listing, None, cx);
        if pin {
            shell.fixture_hive_timers("b".into(), snapshot(), cx);
        }
    });
    settled(&shell, cx);
    settled(&shell, cx);
    (dir, shell, cx)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    redraw(cx);
    cx.debug_bounds(selector).is_some()
}

/// The `SetAutomationEnabled` calls sent so far.
fn switches(requests: &mut Receiver<String>) -> Vec<Value> {
    std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == halterio_rpc::methods::SET_AUTOMATION_ENABLED)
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

fn switch_on(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str) -> bool {
    shell.read_with(cx, |shell, _| {
        shell.hive.overview.timers.get("b").unwrap().switch(id).unwrap()
    })
}

#[gpui::test]
fn the_switch_turns_a_timer_off_on_this_computer(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, "local", false);
    assert!(shown(cx, "hive-schedule-aut_1"));
    assert!(shown(cx, "hive-schedule-add"));
    assert!(
        !shown(cx, "hive-schedule-outside"),
        "an engine before H15 takes no webhook"
    );
    assert!(!shown(cx, "hive-schedule-ask"));
    assert!(!shown(cx, "hive-schedule-aut_9"), "another bug’s timer");

    press(&shell, cx, "hive-schedule-switch-aut_1");
    let sent = switches(&mut requests);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"], json!({ "id": "aut_1", "enabled": false }));
    assert!(!switch_on(&shell, cx, "aut_1"), "it flips at once");
    reply(&runtime, &replies, cx, json!({ "id": sent[0]["id"], "ok": {} }));
    assert!(toasts(cx).is_empty());
    assert!(!switch_on(&shell, cx, "aut_1"));
}

#[gpui::test]
fn on_another_computer_the_switch_goes_there_and_a_refusal_puts_it_back(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, "remote", false);
    // The page can't make one there: the bug is asked to.
    assert!(!shown(cx, "hive-schedule-add"));
    assert!(shown(cx, "hive-schedule-ask"));

    press(&shell, cx, "hive-schedule-switch-aut_2");
    let sent = switches(&mut requests);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["params"],
        json!({ "id": "aut_2", "enabled": true, "targetDeviceId": "remote" }),
        "looking never wakes, and a paired computer isn’t woken"
    );
    assert!(switch_on(&shell, cx, "aut_2"));
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": sent[0]["id"], "err": "failed: this device may not change automations" }),
    );
    assert!(!switch_on(&shell, cx, "aut_2"), "back as the engine has it");
    let toasts = toasts(cx);
    assert_eq!(toasts.len(), 1);
    assert!(toasts[0].starts_with("Couldn’t turn the timer on"), "{toasts:?}");

    // Asking the bug fills its composer.
    press(&shell, cx, "hive-schedule-ask");
    let text = shell.read_with(cx, |shell, cx| {
        shell.composer.read(cx).input.read(cx).text().to_owned()
    });
    assert_eq!(text, halterio_proto::hive_schedule::ASK_PREFILL);
}

#[gpui::test]
fn a_cloud_computers_timer_is_switched_there_and_may_wake_it(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, "remote", true);
    assert!(shown(cx, "hive-schedule-add"));
    press(&shell, cx, "hive-schedule-switch-aut_1");
    let sent = switches(&mut requests);
    assert_eq!(
        sent[0]["params"],
        json!({ "id": "aut_1", "enabled": false, "targetDeviceId": "remote",
            "wakeCloudComputer": true })
    );
}

#[gpui::test]
fn asking_the_bug_keeps_what_was_typed(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, "remote", false);
    change(&shell, cx, |shell, _, cx| {
        shell.composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text("Half a thought", cx))
        });
    });
    press(&shell, cx, "hive-schedule-ask");
    let text = shell.read_with(cx, |shell, cx| {
        shell.composer.read(cx).input.read(cx).text().to_owned()
    });
    assert_eq!(text, "Half a thought", "the example never replaces a draft");
}

#[gpui::test]
fn add_goes_through_the_history_so_back_returns_to_the_bug(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, "local", false);
    press(&shell, cx, "hive-schedule-add");
    shell.read_with(cx, |shell, _| {
        assert!(shell.route == Route::Automations);
        assert_eq!(shell.nav.current(), &NavEntry::Automations);
    });
}

/// The `ListAutomations` calls sent to another computer so far (the
/// request queue is drained twice: a full one holds later calls back).
fn reads_elsewhere(requests: &mut Receiver<String>, cx: &mut VisualTestContext) -> Vec<Value> {
    let mut all: Vec<String> = std::iter::from_fn(|| requests.try_recv().ok()).collect();
    cx.run_until_parked();
    all.extend(std::iter::from_fn(|| requests.try_recv().ok()));
    all.into_iter()
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| {
            request["method"] == halterio_rpc::methods::LIST_AUTOMATIONS
                && request["params"].get("targetDeviceId").is_some()
        })
        .collect()
}

#[gpui::test]
fn a_bug_elsewhere_is_read_there_without_waking_and_an_older_one_says_so(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview_with(cx, engine, "remote", false, false);
    // A timer on this computer that messages the bug.
    change(&shell, cx, |shell, _, cx| {
        let local = AutomationsSnapshot {
            automations: vec![timer("aut_local", "From here", "b")],
            ..Default::default()
        };
        shell
            .automations_page(cx)
            .update(cx, |page, cx| page.test_local_snapshot(local, cx));
    });
    redraw(cx);
    cx.run_until_parked();
    let sent = reads_elsewhere(&mut requests, cx);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0]["params"],
        json!({ "targetDeviceId": "remote" }),
        "looking never wakes"
    );
    assert!(shown(cx, "hive-schedule-aut_local"));
    assert!(
        shown(cx, "hive-schedule-host-status"),
        "the local timer doesn’t hide that the bug’s computer isn’t read yet"
    );

    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": sent[0]["id"], "err": "unknown method: ListAutomations" }),
    );
    let (outdated, error) = shell.read_with(cx, |shell, _| {
        let timers = shell.hive.overview.timers.get("b").unwrap();
        (timers.outdated, timers.error.as_ref().map(|e| e.to_string()))
    });
    assert!(outdated);
    assert!(error.unwrap().starts_with("Update "));
    assert!(shown(cx, "hive-schedule-host-status"));
    assert!(shown(cx, "hive-schedule-aut_local"));
    // An older Halterio isn't asked again, however stale the read.
    change(&shell, cx, |shell, _, _| {
        shell.hive.overview.timers.get_mut("b").unwrap().read_at = None;
    });
    redraw(cx);
    cx.run_until_parked();
    assert!(reads_elsewhere(&mut requests, cx).is_empty());
}

#[gpui::test]
fn an_asleep_cloud_computer_is_not_asked(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    // "remote" is a Cloud computer with no engine up: asleep.
    let (_dir, _shell, cx) = overview_with(cx, engine, "remote", true, false);
    redraw(cx);
    redraw(cx);
    cx.run_until_parked();
    assert!(reads_elsewhere(&mut requests, cx).is_empty());
    assert!(shown(cx, "hive-schedule-host-status"));
}

/// H15: "From outside…" sits beside "Add…" once the bug's computer says it
/// takes webhooks.
#[gpui::test]
fn from_outside_is_offered_where_the_computer_takes_webhooks(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, engine, "local", false);
    assert!(!shown(cx, "hive-schedule-outside"));
    change(&shell, cx, |shell, _, cx| {
        let mut taking = snapshot();
        taking.webhooks = true;
        shell.fixture_hive_timers("b".into(), taking, cx);
    });
    settled(&shell, cx);
    assert!(shown(cx, "hive-schedule-add"));
    assert!(shown(cx, "hive-schedule-outside"));
}
