//! A new bug's starters: when they show, and that a click is the person's
//! own message, sent by the composer.

use super::starters::starters_for;
use super::tests::{seed, set_status};
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{fake_engine, press, runtime};
use gpui::{TestAppContext, VisualTestContext};
use halterio_doc::SessionMessageEntry;
use halterio_proto::hive::templates::find;
use serde_json::{Value, json};

fn entry(id: &str, role: &str, text: &str) -> SessionMessageEntry {
    serde_json::from_value(json!({
        "id": id, "role": role, "deviceId": "local",
        "createdAt": Utc::now().timestamp_millis() - 60_000,
        "status": (role == "assistant").then_some("complete"),
        "parts": [{ "id": "t", "kind": "text", "text": text }],
    }))
    .unwrap()
}

/// Bug `b`, made from "CI failures", open after its first reply.
fn introduced(shell: &mut Shell, cx: &mut Context<Shell>) {
    seed(shell, cx);
    let kickoff =
        halterio_proto::hive::templates::kickoff_prompt("b", find("ci-failures").unwrap(), None);
    shell.state.update(cx, |state, _| {
        state.sidebar_preferences.hive[0].template = Some("ci-failures".into());
        state.selected_chat = Some("b".into());
        state.transcript = vec![
            entry("u1", "user", &kickoff),
            entry("a1", "assistant", "Hello, I look after CI."),
        ];
    });
}

fn offered(shell: &Shell, cx: &App) -> usize {
    starters_for(shell.state.read(cx), "b").len()
}

#[gpui::test]
fn starters_show_only_after_the_first_reply_and_before_the_person_writes(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        introduced(shell, cx);
        assert_eq!(
            offered(shell, cx),
            find("ci-failures").unwrap().starters.len()
        );

        type Case = (&'static str, fn(&mut AppState));
        let cases: [Case; 7] = [
            ("no template", |state| {
                state.sidebar_preferences.hive[0].template = None;
            }),
            ("one of the person's own", |state| {
                state.sidebar_preferences.hive[0].template = Some("my-1".into());
            }),
            ("no reply yet", |state| {
                state.transcript.pop();
            }),
            ("still writing", |state| {
                state.transcript[1].status = Some(halterio_doc::MessageStatus::Streaming);
            }),
            ("the person wrote", |state| {
                state.transcript.push(entry("u2", "user", "Hi"));
                state.transcript.push(entry("a2", "assistant", "Hi."));
            }),
            ("another session is open", |state| {
                state.selected_chat = Some("a".into());
            }),
            ("not made by a kickoff", |state| {
                state.transcript[0] = entry("u1", "user", "Hello");
            }),
        ];
        for (what, spoil) in cases {
            introduced(shell, cx);
            shell.state.update(cx, |state, _| spoil(state));
            assert_eq!(offered(shell, cx), 0, "{what}");
        }

        introduced(shell, cx);
        set_status(shell, "b", "working", cx);
        assert_eq!(offered(shell, cx), 0, "it is working");
        set_status(shell, "b", "idle", cx);
        assert!(offered(shell, cx) > 0, "done, read or not");
        // One of its other conversations is a session with no row here.
        assert!(starters_for(shell.state.read(cx), "c").is_empty());
    });
}

/// The `Run` commands and queued messages that reached the engine.
fn prompts(sent: &[Value], text: &str) -> usize {
    sent.iter()
        .filter(|request| {
            request["method"] != halterio_rpc::methods::MUTATE && request.to_string().contains(text)
        })
        .count()
}

/// A click sends the line once, as the person's message, and the starters
/// are gone; what was in the composer stays there.
#[gpui::test]
fn a_click_sends_the_line_and_keeps_the_draft(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, _replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        introduced(shell, cx);
        shell.state.update(cx, |state, cx| {
            state.set_test_engine(engine);
            // The composer moves to b.
            cx.notify();
        });
    });
    settled(&shell, cx);
    change(&shell, cx, |shell, _, cx| {
        assert_eq!(shell.composer.read(cx).current_key, "b");
        shell.composer.update(cx, |composer, cx| {
            composer.set_starter_test_draft("half a thought", cx);
            composer.set_debug_mode(true, cx);
        });
    });
    settled(&shell, cx);
    let text = find("ci-failures").unwrap().starters[0];
    let click = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        change(shell, cx, |shell, _, cx| {
            shell.send_bug_starter("b", text, cx)
        });
        settled(shell, cx);
    };
    let mut sent: Vec<Value> = Vec::new();
    click(&shell, cx);
    click(&shell, cx);
    cx.run_until_parked();
    sent.extend(
        std::iter::from_fn(|| requests.try_recv().ok())
            .map(|request| serde_json::from_str::<Value>(&request).unwrap()),
    );
    assert_eq!(prompts(&sent, text), 1, "{sent:?}");
    shell.read_with(cx, |shell, cx| {
        assert_eq!(offered(shell, cx), 0, "gone at once");
        let state = shell.state.read(cx);
        let echoes = state.pending_echoes();
        assert_eq!(echoes.len(), 1);
        assert_eq!(echoes[0].role, halterio_doc::MessageRole::User);
        assert_eq!(
            shell.composer.read(cx).starter_test_draft(cx),
            "half a thought"
        );
        assert!(shell.composer.read(cx).debug_mode(), "armed for the draft");
    });
    assert!(!format!("{sent:?}").contains(halterio_proto::debug_mode::BLOCK.lines().next().unwrap()));
}

/// Drawn under the reply, and clickable there.
#[gpui::test]
fn the_buttons_are_under_the_first_reply(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        introduced(shell, cx);
        shell
            .state
            .update(cx, |state, _| state.set_test_engine(engine));
        shell.active_chat = "b".into();
        shell.state.update(cx, |_, cx| cx.notify());
    });
    settled(&shell, cx);
    settled(&shell, cx);
    press(&shell, cx, "bug-starter-0");
    shell.read_with(cx, |shell, cx| assert_eq!(offered(shell, cx), 0));
}
