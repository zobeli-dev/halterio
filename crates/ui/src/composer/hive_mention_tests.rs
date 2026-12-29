//! H16: `@<bug>` in a composer ([`super`]).

use super::super::tests::composer_focus_window;
use super::*;
use chrono::{Duration as ChronoDuration, Utc};
use halterio_proto::hive::Species;
use std::cell::RefCell;
use std::rc::Rc;

fn chat(id: &str, title: &str, parent: Option<&str>) -> halterio_proto::Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "title": title, "deviceId": "local", "archived": false,
        "parentChatId": parent, "createdAt": Utc::now(),
    }))
    .unwrap()
}

/// A bug's row as the registry publishes it (fields added later read as
/// their defaults).
fn bug(id: &str, species: Species, minutes_ago: i64) -> halterio_proto::hive::HiveBug {
    serde_json::from_value(serde_json::json!({
        "sessionId": id,
        "species": species,
        "createdAt": Utc::now() - ChronoDuration::minutes(minutes_ago),
    }))
    .unwrap()
}

/// Session `main` ("Fix login"), bugs Scout (the oldest), Ant and Checkout,
/// a side chat, and a bug row whose session this view doesn't know.
fn seed(state: &mut AppState) {
    state.chats = vec![
        chat("main", "Fix login", None),
        chat("bug-1", "Scout", None),
        chat("bug-2", "Ant", None),
        chat("bug-3", "Checkout", None),
        chat("side", "Side", Some("main")),
    ];
    state.sidebar_preferences.hive = vec![
        bug("bug-2", Species::Ant, 5),
        bug("bug-1", Species::Bee, 9),
        bug("bug-3", Species::Moth, 1),
        bug("gone", Species::Beetle, 20),
        bug("side", Species::Ant, 30),
    ];
}

fn names(rows: &[BugRow]) -> Vec<&str> {
    rows.iter().map(|row| row.name.as_str()).collect()
}

#[test]
fn the_list_offers_known_bugs_by_name_but_not_this_one() {
    let mut state = AppState::new();
    seed(&mut state);
    // The oldest first; a bug whose session isn't known, or is a side chat,
    // isn't offered.
    assert_eq!(
        names(&bug_rows(&state, Some("main"), "")),
        ["Scout", "Ant", "Checkout"]
    );
    assert_eq!(
        names(&bug_rows(&state, None, "")),
        ["Scout", "Ant", "Checkout"]
    );
    // By name, any case.
    assert_eq!(names(&bug_rows(&state, Some("main"), "sc")), ["Scout"]);
    assert_eq!(
        names(&bug_rows(&state, Some("main"), "C")),
        ["Scout", "Checkout"]
    );
    // Not the bug this is typed in.
    assert_eq!(
        names(&bug_rows(&state, Some("bug-1"), "")),
        ["Ant", "Checkout"]
    );
    // Nor, from one of Scout's other conversations (H13), Scout.
    state.chats.push(chat("talk", "Pricing", None));
    state.sidebar_preferences.hive_threads = vec![
        serde_json::from_value(serde_json::json!({
            "sessionId": "talk", "bugId": "bug-1", "createdAt": Utc::now(),
        }))
        .unwrap(),
    ];
    assert_eq!(
        names(&bug_rows(&state, Some("talk"), "")),
        ["Ant", "Checkout"]
    );
    // A path is for files.
    assert!(bug_rows(&state, Some("main"), "src/").is_empty());
    assert!(bug_rows(&state, Some("main"), "Scout.md").is_empty());
    // At most five.
    for n in 0..8 {
        let id = format!("more-{n}");
        state.chats.push(chat(&id, &format!("Bee {n}"), None));
        state
            .sidebar_preferences
            .hive
            .push(bug(&id, Species::Bee, 0));
    }
    assert_eq!(bug_rows(&state, Some("main"), "").len(), SHOWN);
    assert_eq!(bugs(&state, Some("main")).len(), 11);
}

struct Rig {
    _dir: tempfile::TempDir,
    handle: gpui::WindowHandle<Composer>,
    requests: tokio::sync::mpsc::Receiver<String>,
    replies: tokio::sync::mpsc::Sender<String>,
    events: Rc<RefCell<Vec<String>>>,
    runtime: tokio::runtime::Runtime,
    _subscription: gpui::Subscription,
}

/// The composer of session `main`, on an engine that answers only when told.
fn rig(cx: &mut gpui::TestAppContext) -> Rig {
    let (dir, handle) = composer_focus_window(cx);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let guard = runtime.enter();
    let (out, requests) = tokio::sync::mpsc::channel::<String>(64);
    let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
    let client = halterio_rpc::RpcClient::new(out, inbound);
    drop(guard);
    handle
        .update(cx, |composer, _, cx| {
            composer.state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(client));
                seed(state);
                state.selected_chat = Some("main".into());
            });
            composer.on_state_changed(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let subscription = cx.update(|cx| {
        cx.subscribe(
            &handle.entity(cx).unwrap(),
            move |_, event: &ComposerEvent, _| {
                seen.borrow_mut().push(match event {
                    ComposerEvent::HandedToBug {
                        bug_id,
                        bug_name,
                        from_chat_id,
                    } => format!("handed {bug_id} {bug_name} {from_chat_id:?}"),
                    ComposerEvent::Sent { chat_id, .. } => format!("sent {chat_id}"),
                    ComposerEvent::Queued { chat_id, .. } => format!("queued {chat_id}"),
                    ComposerEvent::NewThreadTransitionStarted => "transition".into(),
                    // The draft marker and the rest say nothing about a send.
                    _ => return,
                });
            },
        )
    });
    Rig {
        _dir: dir,
        handle,
        requests,
        replies,
        events,
        runtime,
        _subscription: subscription,
    }
}

/// Type `typed` at the end of the draft, as the keyboard would.
fn type_text(rig: &Rig, cx: &mut gpui::TestAppContext, typed: &str) {
    let typed = typed.to_owned();
    rig.handle
        .update(cx, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                let end = input.text().len();
                let range = input.range_to_utf16(&(end..end));
                input.replace_text_in_range(Some(range), &typed, window, cx);
            });
        })
        .unwrap();
    cx.run_until_parked();
}

fn text(rig: &Rig, cx: &mut gpui::TestAppContext) -> String {
    rig.handle
        .read_with(cx, |composer, cx| {
            composer.input.read(cx).text().to_string()
        })
        .unwrap()
}

fn frames(rig: &mut Rig) -> Vec<halterio_rpc::ClientFrame> {
    std::iter::from_fn(|| rig.requests.try_recv().ok())
        .map(|frame| serde_json::from_str(&frame).unwrap())
        .collect()
}

fn reply(rig: &Rig, cx: &mut gpui::TestAppContext, frame: &halterio_rpc::ClientFrame, ok: bool) {
    let (ok, err) = if ok {
        (Some(serde_json::json!({ "id": "q1" })), None)
    } else {
        (None, Some("Transport: connection reset".to_string()))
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
    for _ in 0..4 {
        rig.runtime
            .block_on(async { tokio::task::yield_now().await });
        cx.run_until_parked();
    }
}

fn submit(rig: &Rig, cx: &mut gpui::TestAppContext) {
    rig.handle
        .update(cx, |composer, _, cx| composer.submit(false, cx))
        .unwrap();
    cx.run_until_parked();
}

fn queued(frames: &[halterio_rpc::ClientFrame]) -> Vec<&halterio_rpc::ClientFrame> {
    frames
        .iter()
        .filter(|frame| frame.method.as_deref() == Some(methods::QUEUE_MESSAGE))
        .collect()
}

#[gpui::test]
fn at_sc_offers_scout_above_files_and_a_pick_makes_its_chip(cx: &mut gpui::TestAppContext) {
    let rig = rig(cx);
    type_text(&rig, cx, "@Sc");
    rig.handle
        .update(cx, |composer, _, cx| {
            assert_eq!(names(&composer.hive_mention_rows(cx)), ["Scout"]);
            assert_eq!(composer.mention.active, Some(0), "the bug is the first row");
            composer.accept_mention(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(text(&rig, cx), "[@Scout](halterio-hive:bug-1) ");
    // One bug per message: with a chip in the text, no more bugs.
    type_text(&rig, cx, "@A");
    rig.handle
        .update(cx, |composer, _, cx| {
            assert!(composer.mention.token.is_some());
            assert!(composer.hive_mention_rows(cx).is_empty());
            assert_eq!(
                composer.hive_send_tooltip(cx).as_ref().map(|s| s.as_ref()),
                Some("Send to Scout")
            );
        })
        .unwrap();
}

#[gpui::test]
fn rows_after_the_bugs_still_accept_by_their_own_index(cx: &mut gpui::TestAppContext) {
    let rig = rig(cx);
    type_text(&rig, cx, "@");
    rig.handle
        .update(cx, |composer, _, cx| {
            assert_eq!(
                names(&composer.hive_mention_rows(cx)),
                ["Scout", "Ant", "Checkout"]
            );
            // A file result right after the three bugs.
            composer.mention.results = vec![FileSearchMatch {
                path: "docs/notes.md".into(),
                is_dir: false,
            }];
            assert_eq!(composer.mention_pinned(cx), 3);
            composer.move_mention(1, cx);
            composer.move_mention(1, cx);
            assert_eq!(composer.mention.active, Some(2));
            composer.accept_mention(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(text(&rig, cx), "[@Checkout](halterio-hive:bug-3) ");
    rig.handle
        .update(cx, |composer, _, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text("", cx));
        })
        .unwrap();
    type_text(&rig, cx, "@");
    rig.handle
        .update(cx, |composer, _, cx| {
            composer.mention.results = vec![FileSearchMatch {
                path: "docs/notes.md".into(),
                is_dir: false,
            }];
            composer.mention.active = Some(3);
            composer.accept_mention(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(
        text(&rig, cx).contains("halterio-file:docs/notes.md"),
        "{}",
        text(&rig, cx)
    );
}

#[gpui::test]
fn enter_sends_to_the_bug_and_nothing_to_this_session(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(cx);
    type_text(
        &rig,
        cx,
        "[@Scout](halterio-hive:bug-1) the login test flakes.",
    );
    submit(&rig, cx);
    let frames = frames(&mut rig);
    let queued = queued(&frames);
    assert_eq!(queued.len(), 1, "{frames:?}");
    assert!(
        frames
            .iter()
            .all(|frame| frame.method.as_deref() != Some(methods::MUTATE)),
        "this session gets nothing"
    );
    let params = &queued[0].params;
    assert_eq!(params["chatId"], "bug-1");
    assert_eq!(
        params["text"],
        halterio_proto::hive_handoff::handoff_message(
            "Scout the login test flakes.",
            Some(("Fix login", "main"))
        )
    );
    assert_eq!(params["holdForTurnEnd"], true);
    assert!(params.get("sendAt").is_none());
    // Taken at once, so a second Enter can't send it twice.
    assert_eq!(text(&rig, cx), "");
    submit(&rig, cx);
    assert!(rig.requests.try_recv().is_err());
    let frame = queued[0].clone();
    reply(&rig, cx, &frame, true);
    assert_eq!(
        *rig.events.borrow(),
        ["handed bug-1 Scout Some(\"main\")"],
        "no Sent or Queued for this session"
    );
}

#[gpui::test]
fn a_chip_alone_sends_nothing_and_stays(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(cx);
    // `@sc`, Enter on the row, then a second Enter at once.
    type_text(&rig, cx, "@sc");
    rig.handle
        .update(cx, |composer, _, cx| composer.accept_mention(cx))
        .unwrap();
    cx.run_until_parked();
    submit(&rig, cx);
    let frames = frames(&mut rig);
    assert!(
        frames.iter().all(|frame| !matches!(
            frame.method.as_deref(),
            Some(methods::QUEUE_MESSAGE | methods::MUTATE)
        )),
        "nothing goes to Scout or here: {frames:?}"
    );
    assert_eq!(text(&rig, cx), "[@Scout](halterio-hive:bug-1) ");
    assert!(rig.events.borrow().is_empty());
}

#[gpui::test]
fn send_later_never_sends_a_bug_s_message_to_this_session(cx: &mut gpui::TestAppContext) {
    let rig = rig(cx);
    rig.handle
        .update(cx, |composer, _, cx| {
            assert!(composer.refuse_later_handoff("[@Scout](halterio-hive:bug-1) later", cx));
            assert!(!composer.refuse_later_handoff("plain text", cx));
        })
        .unwrap();
    let shown = cx.update(|cx| crate::toast::messages(cx));
    assert_eq!(
        shown,
        vec![SharedString::from(
            "Send later doesn’t go to a bug yet. Send it to Scout now, or take out @Scout."
        )]
    );
}

#[gpui::test]
fn a_failed_hand_off_puts_the_message_back(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(cx);
    let typed = "[@Scout](halterio-hive:bug-1) look.";
    type_text(&rig, cx, typed);
    submit(&rig, cx);
    let frames = frames(&mut rig);
    let frame = queued(&frames)[0].clone();
    type_text(&rig, cx, "next");
    reply(&rig, cx, &frame, false);
    assert_eq!(text(&rig, cx), format!("{typed}\n\nnext"));
    assert!(rig.events.borrow().is_empty());
    let shown = cx.update(|cx| crate::toast::messages(cx));
    assert!(
        shown
            .iter()
            .any(|toast| toast.starts_with("Couldn’t send this to Scout")),
        "{shown:?}"
    );
}

#[gpui::test]
fn images_and_a_gone_bug_are_refused_and_the_draft_kept(cx: &mut gpui::TestAppContext) {
    let mut rig = rig(cx);
    let png = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aF1cAAAAASUVORK5CYII=",
    )
    .unwrap();
    rig.handle
        .update(cx, |composer, _, cx| {
            composer.attachments.insert(
                composer.current_key.clone(),
                vec![attachments::stage_png_bytes("shot.png".into(), png)],
            );
            cx.notify();
        })
        .unwrap();
    let typed = "[@Scout](halterio-hive:bug-1) look.";
    type_text(&rig, cx, typed);
    submit(&rig, cx);
    assert!(queued(&frames(&mut rig)).is_empty());
    assert_eq!(text(&rig, cx), typed);
    let shown = cx.update(|cx| crate::toast::messages(cx));
    assert!(
        shown.contains(
            &"Images, files and comments can’t go to Scout yet. Send them in the session.".into()
        ),
        "{shown:?}"
    );

    rig.handle
        .update(cx, |composer, _, cx| {
            composer.attachments.clear();
            composer
                .input
                .update(cx, |input, cx| input.set_text("", cx));
        })
        .unwrap();
    type_text(&rig, cx, "[@Old](halterio-hive:gone) look.");
    submit(&rig, cx);
    assert!(queued(&frames(&mut rig)).is_empty());
    assert_eq!(text(&rig, cx), "[@Old](halterio-hive:gone) look.");
    let shown = cx.update(|cx| crate::toast::messages(cx));
    assert!(
        shown.contains(&"Old isn’t in the Hive any more".into()),
        "{shown:?}"
    );
    assert!(rig.events.borrow().is_empty());
}
