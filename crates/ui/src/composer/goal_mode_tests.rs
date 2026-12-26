//! Goal armed at the composer like Debug (DAN-108): the target button arms
//! the draft, the chip shows, the send sets the goal, and the new-session
//! canvas starts a session with one.

use super::*;

struct Rig {
    composer: Entity<Composer>,
    state: Entity<AppState>,
    requests: tokio::sync::mpsc::Receiver<String>,
    replies: tokio::sync::mpsc::Sender<String>,
    runtime: tokio::runtime::Runtime,
}

fn chat(id: &str) -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "title": id, "deviceId": "local", "archived": false,
        "createdAt": chrono::Utc::now(),
        "config": {"harness": "mock", "model": null, "reasoning": null, "sandbox": "workspace-write"},
    }))
    .unwrap()
}

/// A composer on the canvas, or on the open session `open`.
fn rig(open: Option<&str>, cx: &mut gpui::TestAppContext) -> Rig {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let guard = runtime.enter();
    let (out, requests) = tokio::sync::mpsc::channel::<String>(64);
    let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
    let state = cx.new(|_| AppState::new());
    state.update(cx, |state, _| {
        state.set_test_engine(crate::state::EngineHandle::from_test_client(
            halterio_rpc::RpcClient::new(out, inbound),
        ));
        if let Some(open) = open {
            state.chats = vec![chat(open)];
            state.selected_chat = Some(open.into());
        }
    });
    drop(guard);
    let composer = cx.new(|cx| Composer::new(state.clone(), cx));
    composer.update(cx, |composer, cx| composer.on_state_changed(cx));
    Rig {
        composer,
        state,
        requests,
        replies,
        runtime,
    }
}

fn type_and_send(rig: &Rig, text: &str, cx: &mut gpui::TestAppContext) {
    rig.composer.update(cx, |composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text(text, cx));
        composer.on_submit(cx);
    });
    cx.run_until_parked();
}

fn settle(rig: &Rig, cx: &mut gpui::TestAppContext) {
    for _ in 0..4 {
        rig.runtime
            .block_on(async { tokio::task::yield_now().await });
        cx.run_until_parked();
    }
}

/// Answer every request, with an error for the method `fail` names, until
/// nothing more comes. Returns what was asked, in order.
fn answer_all(
    rig: &mut Rig,
    fail: Option<&str>,
    cx: &mut gpui::TestAppContext,
) -> Vec<halterio_rpc::ClientFrame> {
    let mut seen = Vec::new();
    for _ in 0..12 {
        let mut any = false;
        while let Ok(frame) = rig.requests.try_recv() {
            any = true;
            let frame: halterio_rpc::ClientFrame = serde_json::from_str(&frame).unwrap();
            let (ok, err) = if fail.is_some() && frame.method.as_deref() == fail {
                (None, Some("the host is gone".to_string()))
            } else {
                (Some(serde_json::json!({})), None)
            };
            rig.replies
                .try_send(
                    serde_json::to_string(&halterio_rpc::ServerFrame {
                        id: frame.id,
                        ok,
                        err,
                        ..Default::default()
                    })
                    .unwrap(),
                )
                .unwrap();
            seen.push(frame);
        }
        settle(rig, cx);
        if !any {
            break;
        }
    }
    seen
}

fn method<'a>(
    frames: &'a [halterio_rpc::ClientFrame],
    name: &str,
) -> Vec<&'a halterio_rpc::ClientFrame> {
    frames
        .iter()
        .filter(|f| f.method.as_deref() == Some(name))
        .collect()
}

#[gpui::test]
fn the_button_arms_a_goal_chip_and_the_chip_disarms_it(cx: &mut gpui::TestAppContext) {
    let rig = rig(Some("open"), cx);
    rig.composer.update(cx, |composer, cx| {
        assert!(composer.goal_available(cx));
        assert!(!composer.goal_chip_shown(cx));
        composer.set_goal_mode(true, cx);
        assert!(composer.goal_armed());
        assert!(composer.goal_chip_shown(cx));
        // The switch belongs to this draft.
        composer.current_key = "another".into();
        assert!(!composer.goal_armed());
        composer.current_key = "open".into();
        composer.set_goal_mode(false, cx);
        assert!(!composer.goal_chip_shown(cx));
        // Not while a queued message is being edited.
        composer.set_goal_mode(true, cx);
        composer.editing_queued = Some("q1".into());
        assert!(!composer.goal_available(cx));
        assert!(!composer.goal_chip_shown(cx));
    });
}

#[gpui::test]
fn an_armed_send_sets_the_goal_instead_of_sending_a_message(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(Some("open"), cx);
    rig.composer
        .update(cx, |composer, cx| composer.set_goal_mode(true, cx));
    type_and_send(&rig, "  make every test pass ", cx);
    let frames = answer_all(&mut rig, None, cx);
    let goals = method(&frames, methods::GOAL);
    assert_eq!(goals.len(), 1);
    assert_eq!(goals[0].params["chatId"], "open");
    assert_eq!(goals[0].params["action"]["kind"], "set");
    assert_eq!(goals[0].params["action"]["text"], "make every test pass");
    assert!(
        method(&frames, methods::QUEUE_COMMAND).is_empty(),
        "no message"
    );
    rig.composer.read_with(cx, |composer, cx| {
        assert!(!composer.goal_armed(), "the send uses the switch up");
        assert!(composer.input.read(cx).text().is_empty());
    });
}

#[gpui::test]
fn a_goal_that_fails_gives_back_the_words_and_the_chip(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(Some("open"), cx);
    rig.composer
        .update(cx, |composer, cx| composer.set_goal_mode(true, cx));
    type_and_send(&rig, "make every test pass", cx);
    answer_all(&mut rig, Some(methods::GOAL), cx);
    rig.composer.read_with(cx, |composer, cx| {
        assert_eq!(composer.input.read(cx).text(), "make every test pass");
        assert!(composer.goal_armed());
        assert!(composer.failure.is_some());
    });
}

#[gpui::test]
fn the_typed_command_still_sets_a_goal(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(Some("open"), cx);
    type_and_send(&rig, "/goal ship it", cx);
    let frames = answer_all(&mut rig, None, cx);
    let goals = method(&frames, methods::GOAL);
    assert_eq!(goals.len(), 1);
    assert_eq!(goals[0].params["action"]["text"], "ship it");
}

#[gpui::test]
fn a_leading_command_goes_out_as_typed_and_keeps_the_chip(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(Some("open"), cx);
    rig.composer
        .update(cx, |composer, cx| composer.set_goal_mode(true, cx));
    type_and_send(&rig, "/compact", cx);
    let frames = answer_all(&mut rig, None, cx);
    assert!(method(&frames, methods::GOAL).is_empty());
    rig.composer
        .read_with(cx, |composer, _| assert!(composer.goal_armed()));
}

#[gpui::test]
fn the_canvas_offers_goal_and_its_send_starts_a_session_with_one(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(None, cx);
    rig.composer.update(cx, |composer, cx| {
        assert!(composer.goal_available(cx), "the button shows on new chats");
        composer.set_goal_mode(true, cx);
    });
    type_and_send(&rig, "make every test pass", cx);
    let frames = answer_all(&mut rig, None, cx);
    let create = method(&frames, methods::MUTATE)
        .into_iter()
        .find(|f| f.params["op"] == "createChat")
        .expect("the session is created");
    let chat_id = create.params["chatId"].as_str().unwrap();
    let run = method(&frames, methods::QUEUE_COMMAND);
    assert_eq!(run.len(), 1, "the words go out as the first message");
    assert_eq!(
        run[0].params["command"]["request"]["prompt"],
        "make every test pass"
    );
    let goals = method(&frames, methods::GOAL);
    assert_eq!(goals.len(), 1, "and become its goal");
    assert_eq!(goals[0].params["chatId"], chat_id);
    assert_eq!(goals[0].params["action"]["text"], "make every test pass");
    // Set after the first message, so the goal's loop counts it as a turn
    // on its way rather than a message from the person.
    let position =
        |frame: &halterio_rpc::ClientFrame| frames.iter().position(|f| f.id == frame.id).unwrap();
    assert!(position(goals[0]) > position(run[0]));
    rig.composer.read_with(cx, |composer, _| {
        assert!(composer.goal_mode.is_empty(), "the send uses the switch up");
    });
    let _ = &rig.state;
}

#[gpui::test]
fn a_canvas_send_that_fails_gives_the_chip_back(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(None, cx);
    rig.composer
        .update(cx, |composer, cx| composer.set_goal_mode(true, cx));
    type_and_send(&rig, "make every test pass", cx);
    // The first message doesn't go out.
    let frames = answer_all(&mut rig, Some(methods::QUEUE_COMMAND), cx);
    assert_eq!(method(&frames, methods::QUEUE_COMMAND).len(), 1);
    assert!(method(&frames, methods::GOAL).is_empty());
    rig.composer.read_with(cx, |composer, cx| {
        assert!(composer.goal_mode.contains(""), "back on the canvas draft");
        assert_eq!(composer.current_key, "");
        assert_eq!(composer.input.read(cx).text(), "make every test pass");
    });
}
