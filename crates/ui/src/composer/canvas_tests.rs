//! The new-session composer's identity pieces (identity §8): the resting
//! placeholder and the send plate's paint decision, driven through a real
//! composer window.

use super::tests::composer_focus_window;
use super::*;
use halterio_proto::HarnessId;

const AGENTS: [(HarnessId, &str, &str); 3] = [
    (HarnessId::ClaudeCode, "Claude Code", "sonnet"),
    (HarnessId::Codex, "Codex", "gpt-5.4"),
    (HarnessId::Cursor, "Cursor", "composer-2"),
];

fn draw(handle: gpui::WindowHandle<Composer>, cx: &mut gpui::TestAppContext) {
    cx.update_window(handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear();
    })
    .unwrap();
}

fn canvas_with_agents(
    width: f32,
    cx: &mut gpui::TestAppContext,
) -> (tempfile::TempDir, gpui::WindowHandle<Composer>) {
    let (dir, handle) = composer_focus_window(cx);
    handle
        .update(cx, |composer, window, cx| {
            composer.set_available_width(width, cx);
            composer
                .pickers
                .update(cx, |pickers, cx| pickers.fixture_agent_catalog(&AGENTS, cx));
            window.focus(&composer.input.focus_handle(cx), cx);
        })
        .unwrap();
    draw(handle, cx);
    (dir, handle)
}

#[gpui::test]
fn the_placeholder_follows_the_canvas_the_session_and_a_question(cx: &mut gpui::TestAppContext) {
    let (_dir, handle) = canvas_with_agents(760.0, cx);
    let placeholder = |cx: &mut gpui::TestAppContext| {
        handle
            .read_with(cx, |composer, cx| {
                composer.input.read(cx).placeholder.to_string()
            })
            .unwrap()
    };
    assert_eq!(placeholder(cx), "Describe a task for your agent…");

    let chat = |harness: &str| -> halterio_proto::Chat {
        serde_json::from_value(serde_json::json!({
            "id": "chat", "title": "chat", "deviceId": "local", "archived": false,
            "createdAt": chrono::Utc::now(),
            "config": {"harness": harness, "model": null, "reasoning": null, "sandbox": "workspace-write"},
        }))
        .unwrap()
    };
    for (harness, expected) in [
        ("claude-code", "Reply to Claude Code…"),
        ("codex", "Reply to Codex…"),
        // The mock agent has no name anywhere: the plain wording.
        ("mock", "Reply to your agent…"),
    ] {
        handle
            .update(cx, |composer, _, cx| {
                composer.state.update(cx, |state, _| {
                    state.chats = vec![chat(harness)];
                    state.selected_chat = Some("chat".into());
                });
                composer.on_state_changed(cx);
            })
            .unwrap();
        draw(handle, cx);
        assert_eq!(placeholder(cx), expected, "{harness}");
    }

    // A question borrows the input with its own placeholder and keeps it.
    handle
        .update(cx, |composer, _, cx| {
            composer.wizard = Some(Wizard::new("request".into(), Vec::new()));
            composer.input.update(cx, |input, cx| {
                input.set_placeholder("Type your own answer, or pick an option above", cx)
            });
        })
        .unwrap();
    draw(handle, cx);
    assert_eq!(
        placeholder(cx),
        "Type your own answer, or pick an option above"
    );

    // Back on the canvas.
    handle
        .update(cx, |composer, _, cx| {
            composer.wizard = None;
            composer
                .state
                .update(cx, |state, _| state.selected_chat = None);
            composer.on_state_changed(cx);
        })
        .unwrap();
    draw(handle, cx);
    assert_eq!(placeholder(cx), "Describe a task for your agent…");
}

#[gpui::test]
fn the_send_plate_lights_only_with_something_to_send(cx: &mut gpui::TestAppContext) {
    let (_dir, handle) = canvas_with_agents(760.0, cx);
    let paint = |cx: &mut gpui::TestAppContext| {
        handle
            .read_with(cx, |composer, cx| {
                send_plate::send_paint(
                    composer.button_mode(cx),
                    composer.send_blocked(cx),
                    composer.send_acts(cx),
                )
            })
            .unwrap()
    };
    assert_eq!(paint(cx), send_plate::SendPaint::Inactive);
    handle
        .update(cx, |composer, _, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text("Fix the login test", cx));
        })
        .unwrap();
    assert_eq!(paint(cx), send_plate::SendPaint::Ready);
    // Whitespace alone is nothing to send.
    handle
        .update(cx, |composer, _, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text("   ", cx));
        })
        .unwrap();
    assert_eq!(paint(cx), send_plate::SendPaint::Inactive);
    // Editing a queued message: Send finishes the edit, and with the text
    // cleared a click removes the queued message, so it never looks inert.
    handle
        .update(cx, |composer, _, cx| {
            composer.editing_queued = Some("queued-row".into());
            composer.input.update(cx, |input, cx| input.set_text("", cx));
        })
        .unwrap();
    assert_eq!(paint(cx), send_plate::SendPaint::Ready);
}
