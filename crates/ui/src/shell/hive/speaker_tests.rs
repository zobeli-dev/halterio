//! You talk to the bug (H19): its face in the titlebar and the session tabs,
//! its name in the composer, for the bug and its other conversations.

use super::speaker::speaker;
use super::tests::{bug_row, seed};
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use gpui::{TestAppContext, VisualTestContext};

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    cx.debug_bounds(selector).is_some()
}

fn open(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str) {
    change(shell, cx, |shell, _, cx| shell.open_chat(id.into(), cx));
    settled(shell, cx);
    settled(shell, cx);
}

fn placeholder(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |shell, cx| {
        shell.composer.read(cx).shown_placeholder(cx)
    })
}

#[gpui::test]
fn a_bug_and_its_conversations_speak_as_the_bug(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell.state.update(cx, |state, _| {
            let mut bug = bug_row("b", Species::Bee, 0);
            bug.hue = Some(210);
            state.sidebar_preferences.hive = vec![bug];
            state.sidebar_preferences.hive_threads = vec![halterio_proto::hive::HiveThread {
                session_id: "c".into(),
                bug_id: "b".into(),
                created_at: Utc::now(),
            }];
            state.chats.iter_mut().find(|chat| chat.id == "b").unwrap().title = Some("Checkout".into());
        });
        let state = shell.state.read(cx);
        let bug = speaker(state, "b").unwrap();
        assert_eq!((bug.name.as_str(), bug.face.hue), ("Checkout", Some(210)));
        assert_eq!(speaker(state, "c"), Some(bug), "a conversation is the bug");
        // Its crew and any other session are their agent's.
        assert_eq!(speaker(state, "b-1"), None);
        assert_eq!(speaker(state, "a"), None);
    });
    for id in ["b", "c"] {
        open(&shell, cx, id);
        assert!(shown(cx, "session-header-face"), "{id}");
        assert_eq!(placeholder(&shell, cx), "Message Checkout…", "{id}");
    }
    open(&shell, cx, "a");
    assert!(!shown(cx, "session-header-face"));
    assert!(placeholder(&shell, cx).starts_with("Reply to "));
}
