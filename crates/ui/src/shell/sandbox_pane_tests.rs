//! The Sandbox surface through the shell: offered only for a session with a
//! sandbox record, opened from the surface picker, one tab per session.
use super::panel_interaction_tests::{change, settled as drawn, setup};
use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use halterio_proto::cloud_sandbox::{SessionSandbox, SessionSandboxState};

fn settled(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    drawn(shell, cx);
    cx.run_until_parked();
    drawn(shell, cx);
}

fn tabs(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
    shell.read_with(cx, |shell, cx| {
        shell
            .right_surface_rows(cx)
            .into_iter()
            .map(|(_, title, _, _)| title.to_string())
            .collect()
    })
}

fn open_session(shell: &Entity<Shell>, cx: &mut VisualTestContext, chat: &str) {
    let chat = chat.to_owned();
    change(shell, cx, move |shell, _, cx| {
        let state = shell.state.clone();
        state.update(cx, |s, cx| s.select_chat(Some(chat), cx));
        shell.on_state_changed(&state, cx);
    });
    settled(shell, cx);
}

#[gpui::test]
fn only_a_session_with_a_sandbox_is_offered_its_surface(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.sidebar_preferences.cloud_sandboxes = vec![SessionSandbox {
                session_id: "b".into(),
                host_device_id: "local".into(),
                state: SessionSandboxState::Idle,
                cores: Some(4),
                memory_gb: Some(8.0),
                ..Default::default()
            }];
            cx.notify();
        });
    });
    settled(&shell, cx);
    // Session `a` has none: no picker row, and asking opens nothing.
    change(&shell, cx, |shell, _, cx| {
        assert!(!shell.sandbox_offered(cx));
        shell.open_sandbox_surface(None, cx);
        shell.set_surfaces_open(true, cx);
    });
    settled(&shell, cx);
    assert!(tabs(&shell, cx).is_empty());
    assert!(cx.debug_bounds("surface-card-sandbox").is_none());

    open_session(&shell, cx, "b");
    change(&shell, cx, |shell, _, cx| {
        assert!(shell.sandbox_offered(cx));
        shell.set_surfaces_open(true, cx);
    });
    settled(&shell, cx);
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    let at = cx
        .debug_bounds("surface-card-sandbox")
        .expect("the picker offers the sandbox")
        .center();
    cx.simulate_click(at, Modifiers::default());
    settled(&shell, cx);
    assert_eq!(tabs(&shell, cx), ["Sandbox"]);
    // Asked again (the sandbox line), it is the same tab.
    change(&shell, cx, |shell, _, cx| {
        shell.open_sandbox_surface(None, cx)
    });
    settled(&shell, cx);
    assert_eq!(tabs(&shell, cx), ["Sandbox"]);
    // The explanation showed once; it is remembered.
    cx.update(|_, cx| assert!(crate::settings::current(cx).cloud_sandbox_explained));
}

#[gpui::test]
fn several_sandboxes_get_a_switcher_and_the_pane_shows_the_one_picked(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.sidebar_preferences.cloud_sandboxes = vec![SessionSandbox {
                session_id: "b".into(),
                host_device_id: "local".into(),
                state: SessionSandboxState::Idle,
                cores: Some(4),
                others: vec![SessionSandbox {
                    session_id: "b".into(),
                    name: Some("tests-2".into()),
                    host_device_id: "local".into(),
                    state: SessionSandboxState::Running,
                    cores: Some(8),
                    ..Default::default()
                }],
                ..Default::default()
            }];
            cx.notify();
        });
    });
    settled(&shell, cx);
    open_session(&shell, cx, "b");
    let panel = shell
        .update(cx, |shell, cx| shell.fixture_sandbox_panel(cx))
        .expect("the surface opens");
    settled(&shell, cx);
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    assert!(cx.debug_bounds("sandbox-switcher").is_some());
    assert!(cx.debug_bounds("sandbox-switch-first").is_some());
    panel.read_with(cx, |panel, _| assert_eq!(panel.selected(), None));
    let at = cx
        .debug_bounds("sandbox-switch-tests-2")
        .expect("the named one is offered")
        .center();
    cx.simulate_click(at, Modifiers::default());
    settled(&shell, cx);
    panel.read_with(cx, |panel, _| assert_eq!(panel.selected(), Some("tests-2")));
    // Still one tab for the session.
    assert_eq!(tabs(&shell, cx), ["Sandbox"]);
}
