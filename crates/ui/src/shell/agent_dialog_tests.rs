//! Agent dialogs in the app (docs/design/agent-dialogs.md): opened only by
//! the person, exactly what an answer sends, what closing keeps, and a
//! dialog that ends elsewhere while it is up.

use super::panel_interaction_tests::{change, settled, setup};
use super::sidebar_selection_tests::{fake_engine, press, runtime};
use super::*;
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::dialogs::{Answer, Block, Choice, Dialog, DialogOutcome, OpenDialog, Response};
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

fn choice(label: &str, suggested: bool) -> Choice {
    Choice {
        label: label.into(),
        suggested,
        ..Default::default()
    }
}

fn dialog(approval: bool) -> Dialog {
    Dialog {
        title: "Which checkout button?".into(),
        blocks: vec![
            Block::Text {
                text: "Both pass the **contrast** check.".into(),
            },
            Block::Choice {
                id: String::new(),
                label: "Button".into(),
                options: vec![choice("Green", false), choice("Blue", true)],
                multiple: false,
                optional: approval,
            },
            Block::Input {
                id: String::new(),
                label: "Its words".into(),
                placeholder: None,
                value: Some("Pay now".into()),
                multiline: false,
                optional: true,
            },
        ],
        approval,
    }
    .validate()
    .unwrap()
}

fn session(chat_id: &str, open: &[&str]) -> halterio_proto::Session {
    let mut session: halterio_proto::Session = serde_json::from_value(json!({
        "chatId": chat_id, "deviceId": "local", "status": "idle", "updatedAt": Utc::now(),
    }))
    .unwrap();
    session.open_dialogs = open
        .iter()
        .map(|id| OpenDialog {
            id: (*id).into(),
            title: "Which checkout button?".into(),
            at: Utc::now(),
        })
        .collect();
    session
}

/// Chat `a` is open, and its agent asks with dialog `d1`.
fn asked<'a>(
    cx: &'a mut TestAppContext,
    engine: crate::state::EngineHandle,
    approval: bool,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    // Or a dialog would still be sliding in while it is measured.
    cx.update(|_, cx| crate::motion::set_reduced_motion(cx, true));
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.set_test_engine(engine);
            state.local_device_id = Some("local".into());
            state.sessions = vec![session("a", &["d1"])];
            state.transcript = vec![halterio_doc::dialog::dialog_entry(
                "d1",
                dialog(approval),
                Utc::now().timestamp_millis(),
                "local",
            )];
            state.transcript_replayed = true;
            cx.notify();
        });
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

/// What was sent to end a dialog so far.
fn answers(requests: &mut Receiver<String>) -> Vec<Value> {
    std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == methods::RESOLVE_DIALOG)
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
fn an_answer_sends_what_was_filled_in_and_closing_keeps_it(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = asked(cx, engine, false);
    assert!(!shown(cx, "agent-dialog"), "it never opens by itself");
    assert!(shown(cx, "dialog-line"));
    press(&shell, cx, "dialog-card-d1");
    assert!(shown(cx, "agent-dialog"));

    // Nothing is picked for them, the suggested one included.
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    assert!(answers(&mut requests).is_empty());
    assert!(shown(cx, "dialog-error"));

    press(&shell, cx, "dialog-option-0-0");
    press(&shell, cx, "dialog-later");
    assert!(!shown(cx, "agent-dialog"));
    assert!(answers(&mut requests).is_empty(), "closing answers nothing");

    // From the line this time: what was picked is still there.
    press(&shell, cx, "dialog-line-open");
    press(&shell, cx, "dialog-send");
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    let sent = answers(&mut requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0]["params"],
        json!({
            "chatId": "a", "dialogId": "d1", "targetDeviceId": "local",
            "response": { "answers": [
                { "id": "q1", "picks": [0] },
                { "id": "q2", "text": "Pay now" },
            ] },
        })
    );
    // It fails: the dialog stays, with what went wrong.
    reply(&runtime, &replies, cx, &sent[0], "err", json!("disk full"));
    assert!(shown(cx, "dialog-error"));
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    let sent = answers(&mut requests);
    assert_eq!(sent.len(), 1);
    reply(&runtime, &replies, cx, &sent[0], "ok", json!({}));
    settled(&shell, cx);
    assert!(!shown(cx, "agent-dialog"));
}

#[gpui::test]
fn asking_for_changes_needs_words_and_skipping_sends_no_answer(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = asked(cx, engine, true);
    press(&shell, cx, "dialog-card-d1");
    press(&shell, cx, "dialog-changes");
    assert!(shown(cx, "dialog-comment"));
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    assert!(answers(&mut requests).is_empty());
    assert!(shown(cx, "dialog-error"));
    cx.simulate_input("Make it rounder");
    settled(&shell, cx);
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    let sent = answers(&mut requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let response = &sent[0]["params"]["response"];
    assert_eq!(response["decision"], "requestChanges");
    assert_eq!(response["comment"], "Make it rounder");
    reply(&runtime, &replies, cx, &sent[0], "err", json!("busy"));

    press(&shell, cx, "dialog-back");
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    let sent = answers(&mut requests);
    assert_eq!(sent[0]["params"]["response"]["decision"], "approve");
    assert_eq!(sent[0]["params"]["response"].get("comment"), None);
    reply(&runtime, &replies, cx, &sent[0], "err", json!("busy"));

    press(&shell, cx, "dialog-skip");
    cx.run_until_parked();
    let sent = answers(&mut requests);
    assert_eq!(sent[0]["params"]["skip"], true);
    assert_eq!(sent[0]["params"].get("response"), None);
}

/// Answered on another device while it is up here: it shows that answer and
/// sends nothing. Its card stays, to read it again.
#[gpui::test]
fn a_dialog_answered_elsewhere_becomes_a_record(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = asked(cx, engine, false);
    press(&shell, cx, "dialog-card-d1");
    press(&shell, cx, "dialog-option-0-0");
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.sessions = vec![session("a", &[])];
            state.transcript.push(halterio_doc::dialog::done_entry(
                "d1",
                DialogOutcome::Answered,
                Some(Response {
                    answers: vec![Answer {
                        id: "q1".into(),
                        picks: vec![],
                        text: "Orange".into(),
                    }],
                    ..Default::default()
                }),
                Utc::now().timestamp_millis(),
                "local",
            ));
            cx.notify();
        });
    });
    settled(&shell, cx);
    assert!(shown(cx, "dialog-ended"));
    assert!(shown(cx, "dialog-own-0"), "their own words are shown");
    assert!(!shown(cx, "dialog-send"));
    assert!(!shown(cx, "dialog-line"));
    cx.simulate_keystrokes("escape");
    settled(&shell, cx);
    assert!(!shown(cx, "agent-dialog"));
    press(&shell, cx, "dialog-card-d1");
    assert!(shown(cx, "dialog-ended"));
    press(&shell, cx, "dialog-close");
    assert!(!shown(cx, "agent-dialog"));
    assert!(answers(&mut requests).is_empty());
}

/// From the Hive page: the session opens, and the dialog once its
/// transcript has it. Going elsewhere first drops it.
#[gpui::test]
fn a_dialog_picked_on_another_page_opens_with_its_chat(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    let arrive = |shell: &mut Shell, cx: &mut Context<Shell>| {
        shell.state.update(cx, |state, cx| {
            state.transcript = vec![halterio_doc::dialog::dialog_entry(
                "d1",
                dialog(false),
                Utc::now().timestamp_millis(),
                "local",
            )];
            cx.notify();
        });
    };
    let pick = |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
        shell
            .state
            .update(cx, |state, _| state.sessions = vec![session("b", &["d1"])]);
        shell.open_chat_dialog("b".into(), "d1".into(), cx);
    };
    change(&shell, cx, pick);
    settled(&shell, cx);
    assert!(!shown(cx, "agent-dialog"));
    change(&shell, cx, |shell, _, cx| arrive(shell, cx));
    settled(&shell, cx);
    assert!(shown(cx, "agent-dialog"));

    change(&shell, cx, |shell, _, cx| {
        assert!(shell.dismiss_agent_dialog(cx));
    });
    change(&shell, cx, |shell, _, cx| {
        shell.open_chat("a".into(), cx);
    });
    settled(&shell, cx);
    change(&shell, cx, pick);
    change(&shell, cx, |shell, _, cx| shell.open_chat("a".into(), cx));
    settled(&shell, cx);
    change(&shell, cx, |shell, _, cx| arrive(shell, cx));
    settled(&shell, cx);
    assert!(!shown(cx, "agent-dialog"));
}

/// As many questions as a dialog can ask, in a window that doesn't fit them:
/// they scroll, the buttons stay, and Send goes to the one left open.
#[gpui::test]
fn a_long_dialog_scrolls_and_send_goes_to_the_missed_question(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = asked(cx, engine, false);
    let long = Dialog {
        title: "Before I set up the shop".into(),
        blocks: (0..8)
            .map(|n| Block::Choice {
                id: String::new(),
                label: format!("Question {n}"),
                options: vec![choice("Yes", false), choice("No", false)],
                multiple: false,
                optional: false,
            })
            .collect(),
        approval: false,
    }
    .validate()
    .unwrap();
    cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(600.0)));
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.transcript = vec![halterio_doc::dialog::dialog_entry(
                "d1",
                long,
                Utc::now().timestamp_millis(),
                "local",
            )];
            cx.notify();
        });
    });
    settled(&shell, cx);
    press(&shell, cx, "dialog-line-open");
    let at = |cx: &mut VisualTestContext, selector: &'static str| {
        assert!(shown(cx, selector), "{selector}");
        cx.debug_bounds(selector).unwrap()
    };
    let body = at(cx, "agent-dialog-body");
    let send = at(cx, "dialog-send");
    assert!(send.bottom() < gpui::px(600.0), "the buttons fit");
    assert!(at(cx, "dialog-question-7").top() > body.bottom());

    // The wheel reaches the last one, and the buttons don't move.
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: body.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-5000.0))),
        ..Default::default()
    });
    settled(&shell, cx);
    assert!(at(cx, "dialog-question-7").bottom() <= body.bottom() + gpui::px(1.0));
    assert_eq!(at(cx, "dialog-send").top(), send.top());

    // Everything but the third is answered, and Send pressed at the end.
    change(&shell, cx, |shell, _, cx| {
        shell.fill_agent_dialog(&[0, 1, 3, 4, 5, 6, 7], cx);
    });
    settled(&shell, cx);
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    assert!(answers(&mut requests).is_empty());
    let (view, missed) = (at(cx, "agent-dialog-body"), at(cx, "dialog-question-2"));
    assert!(missed.top() >= view.top() && missed.bottom() <= view.bottom());

    // The keyboard is there: Tab, then Space picks its first option.
    // A button is pressed when Space comes up again.
    cx.simulate_keystrokes("tab space");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    settled(&shell, cx);
    assert!(!shown(cx, "dialog-error"));
    press(&shell, cx, "dialog-send");
    cx.run_until_parked();
    let sent = answers(&mut requests);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let answered = sent[0]["params"]["response"]["answers"].as_array().unwrap();
    assert_eq!(answered.len(), 8);
    assert_eq!(answered[2], json!({ "id": "q3", "picks": [0] }));
}

/// Tab brings the question it lands in into view.
#[gpui::test]
fn tab_scrolls_to_the_question_it_reaches(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = asked(cx, engine, false);
    cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(330.0)));
    settled(&shell, cx);
    press(&shell, cx, "dialog-line-open");
    assert!(shown(cx, "dialog-question-1"));
    let body = cx.debug_bounds("agent-dialog-body").unwrap();
    assert!(cx.debug_bounds("dialog-question-1").unwrap().bottom() > body.bottom());
    // ✕, the two options, “Something else”, then the field.
    cx.simulate_keystrokes("tab tab tab tab tab");
    settled(&shell, cx);
    assert!(shown(cx, "dialog-question-1"));
    let field = cx.debug_bounds("dialog-question-1").unwrap();
    assert!(
        field.bottom() <= body.bottom() + gpui::px(1.0),
        "{field:?} {body:?}"
    );
}
