//! The session card's rows for a session that went on on another computer
//! (DAN-130): "Continued from Mac mini" on the new one, "Continued on
//! Studio" on the original. Each opens the other session when this app has
//! it. The original keeps its row after its line above the composer was
//! dismissed.

use super::session_info::{info_row, row_glyph};
use super::*;
use crate::continued::{self, OtherSession};

/// Both rows of `chat`, as (label, the other session).
fn links(state: &AppState, chat: &halterio_proto::Chat) -> Vec<(String, OtherSession)> {
    let from = chat.continued_from.as_ref().map(|link| {
        let other = continued::linked_session(state, link);
        (format!("Continued from {}", other.computer), other)
    });
    let to = continued::kept_link(state, chat).map(|link| {
        let other = continued::linked_session(state, &link);
        (format!("Continued on {}", other.computer), other)
    });
    from.into_iter().chain(to).collect()
}

impl Shell {
    pub(super) fn session_info_continued_rows(
        &self,
        chat: &halterio_proto::Chat,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        links(self.state.read(cx), chat)
            .into_iter()
            .enumerate()
            .map(|(ix, (label, other))| {
                let id = format!("session-info-continued-{ix}");
                let row = info_row(theme, row_glyph(icons::ARROW_RIGHT, theme), label.into())
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone());
                if !other.known {
                    return row
                        .tooltip(crate::settings::widgets::text_tooltip(
                            continued::UNKNOWN_SESSION,
                        ))
                        .into_any_element();
                }
                row.rounded(px(popover::MENU_ITEM_RADIUS))
                    .cursor_pointer()
                    .hover(|style| style.bg(crate::theme::ink(0.08)))
                    .tooltip(crate::settings::widgets::text_tooltip(format!(
                        "Open “{}”",
                        other.title
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.open_chat(other.chat_id.clone(), cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::continue_chat::tests::{chat, drawn};
    use super::super::copy_project::tests::shell;
    use super::*;

    fn link(chat_id: &str, device: &str, title: &str) -> serde_json::Value {
        serde_json::json!({
            "chatId": chat_id, "deviceId": device, "deviceName": device,
            "title": title, "at": "2026-12-02T00:00:00Z",
        })
    }

    #[test]
    fn the_card_names_both_ends() {
        let mut state = AppState::default();
        let both = chat(serde_json::json!({
            "continuedFrom": link("before", "Mac mini", "Fix login"),
            "continuedTo": link("after", "Studio", "Fix login (continued)"),
        }));
        state.chats = vec![chat(serde_json::json!({ "id": "after" }))];
        let rows = links(&state, &both);
        assert_eq!(rows[0].0, "Continued from Mac mini");
        assert!(!rows[0].1.known, "this app doesn't have it");
        assert_eq!(rows[1].0, "Continued on Studio");
        assert!(rows[1].1.known);
        assert!(links(&state, &chat(serde_json::json!({}))).is_empty());
    }

    /// The original's line, clicked in a real window: a link when the other
    /// session is known, and Dismiss is written on the session's own computer
    /// with the whole link, as one found through the other session has no
    /// row of its own to change.
    #[gpui::test]
    fn the_line_opens_the_other_session_and_dismisses(cx: &mut gpui::TestAppContext) {
        let (window, _dir, mut engine) = shell(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    state.chats = vec![
                        chat(serde_json::json!({ "deviceId": "studio" })),
                        chat(serde_json::json!({
                            "id": "there", "title": "Fix login (continued)",
                            "continuedFrom": link("main", "studio", "Fix login"),
                        })),
                    ];
                    state.select_chat(Some("main".into()), cx);
                });
            })
            .unwrap();
        let mut cx = drawn(window, cx);
        let dismiss = cx.debug_bounds("continued-line-dismiss").unwrap();
        cx.simulate_click(dismiss.center(), gpui::Modifiers::default());
        let sent = engine.take(methods::MUTATE, &mut cx);
        let sent: Vec<_> = (sent.iter())
            .filter(|request| request["params"]["op"] == "setChatContinuedTo")
            .collect();
        assert_eq!(sent.len(), 1);
        let params = &sent[0]["params"];
        assert_eq!(params["chatId"], "main");
        assert_eq!(params["targetDeviceId"], "studio");
        assert_eq!(params["to"]["chatId"], "there");
        assert!(params["to"]["dismissedAt"].is_string());

        // The row comes back dismissed, with the continuation still listed.
        window
            .update(&mut cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    let mut chats = state.chats.clone();
                    chats[0].continued_to =
                        Some(serde_json::from_value(params["to"].clone()).unwrap());
                    state.apply_chats(chats);
                    cx.notify();
                });
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("continued-line").is_none());

        window
            .update(&mut cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    let mut chats = state.chats.clone();
                    chats[0].continued_to = None;
                    state.apply_chats(chats);
                    cx.notify();
                });
            })
            .unwrap();
        cx.run_until_parked();
        let what = cx.debug_bounds("continued-line-what").unwrap();
        cx.simulate_click(what.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        window
            .update(&mut cx, |shell, _, cx| {
                assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("there"))
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_line_without_its_session_is_no_link(cx: &mut gpui::TestAppContext) {
        let (window, _dir, _engine) = shell(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    state.chats = vec![chat(serde_json::json!({
                        "continuedTo": link("there", "Studio", "Fix login (continued)"),
                    }))];
                    state.select_chat(Some("main".into()), cx);
                });
            })
            .unwrap();
        let mut cx = drawn(window, cx);
        let what = cx.debug_bounds("continued-line-what").unwrap();
        cx.simulate_click(what.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        window
            .update(&mut cx, |shell, _, cx| {
                assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("main"))
            })
            .unwrap();
        assert!(cx.debug_bounds("continued-line-dismiss").is_some());
    }
}
