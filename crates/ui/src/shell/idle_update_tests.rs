//! IM23: what a window counts as busy for restarting to update when idle.
use super::panel_interaction_tests::{change, settled, setup};
use super::*;
use gpui::TestAppContext;

fn busy(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> crate::app_update::idle_restart::Busy {
    cx.update(|_, cx| shell.read(cx).idle_update_busy(cx))
}

fn session(chat_id: &str, device: &str, status: &str) -> halterio_proto::Session {
    serde_json::from_value(serde_json::json!({
        "chatId": chat_id,
        "deviceId": device,
        "status": status,
        "updatedAt": Utc::now(),
    }))
    .unwrap()
}

#[gpui::test]
fn a_window_is_busy_while_it_holds_work(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    settled(&shell, cx);
    assert!(!busy(&shell, cx).any(), "{:?}", busy(&shell, cx));

    // A turn running on this computer; one on another computer doesn't count.
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.local_device_id = Some("local".into());
            state.sessions = vec![session("b", "other", "working")];
        });
    });
    assert!(!busy(&shell, cx).session_running);
    for status in ["working", "awaitingInput"] {
        change(&shell, cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.sessions = vec![session("a", "local", status)];
            });
        });
        assert!(busy(&shell, cx).session_running, "{status}");
    }
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| state.sessions.clear());
    });

    // Unsent text in the composer.
    change(&shell, cx, |shell, _, cx| {
        let input = shell.composer.read(cx).input.clone();
        input.update(cx, |input, cx| input.set_text("half a thought", cx));
    });
    assert!(busy(&shell, cx).unsent_work);
    change(&shell, cx, |shell, _, cx| {
        let input = shell.composer.read(cx).input.clone();
        input.update(cx, |input, cx| input.set_text("", cx));
    });
    assert!(!busy(&shell, cx).unsent_work);

    // A dialog drawn over the window.
    change(&shell, cx, |shell, _, _| shell.delete_confirm = Some("a".into()));
    settled(&shell, cx);
    assert!(busy(&shell, cx).dialog_open);
    change(&shell, cx, |shell, _, _| shell.delete_confirm = None);
    settled(&shell, cx);
    assert!(!busy(&shell, cx).any(), "{:?}", busy(&shell, cx));
}

#[gpui::test]
fn a_terminal_holds_the_restart_while_its_shell_runs(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    settled(&shell, cx);
    assert!(!busy(&shell, cx).terminal_open);

    let mut tab = None;
    change(&shell, cx, |shell, _, cx| {
        let panel = match shell.terminal.clone() {
            Some(panel) => panel,
            None => {
                let state = shell.state.clone();
                let panel = cx.new(|cx| TerminalPanel::new(state, cx));
                shell.terminal = Some(panel.clone());
                panel
            }
        };
        tab = Some((
            panel.clone(),
            panel.update(cx, |panel, cx| panel.reserve_tab_for_chat("a".into(), "zsh", cx)),
        ));
    });
    assert!(busy(&shell, cx).terminal_open);

    // The shell exited: the tab stays, but it no longer holds the restart.
    let (panel, key) = tab.unwrap();
    cx.update(|_, cx| panel.update(cx, |panel, cx| panel.fail_reserved_tab("a", key, "gone", cx)));
    assert!(!busy(&shell, cx).terminal_open);
}

#[gpui::test]
fn scrolling_and_pointer_moves_count_as_input(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    // The window in front, as when someone uses it.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    settled(&shell, cx);
    assert!(cx.update(|window, _| window.is_window_active()));
    let last_input = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| shell.read(cx).idle_update.last_input)
    };
    assert_eq!(last_input(cx), None);

    // A wheel scroll with no pointer move, over whatever panel is there.
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(400.0), gpui::px(300.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-40.0))),
        ..Default::default()
    });
    let scrolled = last_input(cx).expect("a scroll counts as input");

    cx.simulate_mouse_move(gpui::point(gpui::px(20.0), gpui::px(20.0)), None, gpui::Modifiers::default());
    assert!(last_input(cx).unwrap() >= scrolled);

    // A window behind others: a pointer passing over it isn't someone working.
    cx.update(|_, cx| shell.update(cx, |shell, _| shell.idle_update.last_input = None));
    cx.deactivate_window();
    cx.simulate_mouse_move(gpui::point(gpui::px(30.0), gpui::px(30.0)), None, gpui::Modifiers::default());
    assert_eq!(last_input(cx), None);
}
