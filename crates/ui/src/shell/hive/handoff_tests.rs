//! H16: after a hand-off, and "Hand to a bug…" ([`super`]).

use super::super::tests::shell;
use super::*;
use gpui::TestAppContext;

#[gpui::test]
fn a_hand_off_offers_the_crew_only_to_a_session_that_can_join_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            // `a` could join bug `b`'s crew.
            assert_eq!(
                shell.handed("b", "b", Some("a"), cx),
                Handed {
                    message: "Sent to b".into(),
                    offer: Some((
                        "a".into(),
                        "b".into(),
                        "Move this session to b’s crew".into()
                    )),
                }
            );
            // The canvas has no session to move; a crew session is in one.
            assert_eq!(shell.handed("b", "b", None, cx).offer, None);
            assert_eq!(shell.handed("b", "b", Some("b-1"), cx).offer, None);
        })
        .unwrap();
}

#[gpui::test]
fn the_toast_s_button_moves_the_session_into_the_crew(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.on_handed_to_bug(
                &ComposerEvent::HandedToBug {
                    bug_id: "b".into(),
                    bug_name: "b".into(),
                    from_chat_id: Some("a".into()),
                },
                cx,
            );
            assert!(
                shell.hive.crew_requests.is_empty(),
                "nothing moves by itself"
            );
        })
        .unwrap();
    let (label, run) = cx
        .update(|cx| crate::toast::last_action(cx))
        .expect("a button");
    assert_eq!(label.as_ref(), "Move this session to b’s crew");
    assert_eq!(
        cx.update(|cx| crate::toast::messages(cx)),
        vec![SharedString::from("Sent to b")]
    );
    cx.update_window(window.into(), |_, window, cx| run(window, cx))
        .unwrap();
    window
        .update(cx, |shell, _, _| {
            assert_eq!(
                shell.hive.crew_requests,
                [serde_json::json!({ "op": "adoptIntoCrew", "chatId": "a", "bugChatId": "b" })]
            );
        })
        .unwrap();

    // From the canvas: a plain toast.
    window
        .update(cx, |shell, _, cx| {
            shell.on_handed_to_bug(
                &ComposerEvent::HandedToBug {
                    bug_id: "b".into(),
                    bug_name: "b".into(),
                    from_chat_id: None,
                },
                cx,
            );
        })
        .unwrap();
    assert!(cx.update(|cx| crate::toast::last_action(cx)).is_none());
}

#[gpui::test]
fn a_quote_handed_to_a_bug_waits_in_its_composer(cx: &mut TestAppContext) {
    use crate::shell::panel_interaction_tests::{change, settled, setup};
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        super::super::tests::seed(shell, cx);
        let state = shell.state.clone();
        state.update(cx, |state, cx| state.select_chat(Some("a".into()), cx));
        shell.on_state_changed(&state, cx);
    });
    settled(&shell, cx);
    change(&shell, cx, |shell, _, cx| {
        shell.quote_to_bug(Some("a"), "the backoff never resets", "b", cx);
    });
    settled(&shell, cx);
    shell.read_with(cx, |shell, cx| {
        assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("b"));
        let raw = shell.composer.read(cx).input.read(cx).text().to_string();
        assert_eq!(
            crate::composer::paste_card_labels(&raw),
            ["the backoff never resets"],
            "{raw}"
        );
        assert_eq!(
            crate::composer::expand_paste_cards(&raw),
            "> the backoff never resets\n\nFrom “a”, chat a\n\n"
        );
    });
}

#[test]
fn the_quote_says_where_it_came_from() {
    assert_eq!(
        quote_comment("Fix login", "c1"),
        "From “Fix login”, chat c1"
    );
}
