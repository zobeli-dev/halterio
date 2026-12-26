//! Where the transcript's selection menu sends a quote
//! (`crate::transcript::selection_actions`): this session's composer, a new
//! side chat of the session, or the new-session canvas homed on the
//! session's project. The quote waits in that composer; nothing is sent.

use super::*;
use crate::transcript::QuoteTarget;

impl Shell {
    pub(super) fn quote_selection(
        &mut self,
        transcript: &Entity<Transcript>,
        chat_id: Option<&str>,
        text: &str,
        comment: &str,
        target: QuoteTarget,
        cx: &mut Context<Self>,
    ) {
        match target {
            QuoteTarget::Message => {
                let composer = self.composer_for(transcript, cx);
                composer.update(cx, |composer, cx| composer.add_quote(text, comment, cx));
            }
            QuoteTarget::SideChat => {
                let before: std::collections::HashSet<u64> =
                    self.side_chats.keys().copied().collect();
                self.create_child_chat(chat_id.map(str::to_owned), cx);
                // A refused side chat (no session yet) already said why.
                let Some(composer) = self
                    .side_chats
                    .iter()
                    .find(|(id, _)| !before.contains(id))
                    .map(|(_, tab)| tab.composer.clone())
                else {
                    return;
                };
                composer.update(cx, |composer, cx| composer.add_quote(text, comment, cx));
            }
            QuoteTarget::NewSession => {
                let project = chat_id.and_then(|id| {
                    let state = self.state.read(cx);
                    let chat = state.chats.iter().find(|chat| chat.id == id)?;
                    state.space_for_chat(chat).map(|space| space.id.clone())
                });
                self.open_new_session(project, cx);
                // The canvas's draft (key `""`): the composer loads it when it
                // follows the selection to the canvas.
                self.composer.update(cx, |composer, cx| {
                    composer.add_quote_for("", text, comment, cx)
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn shell_window(dir: &std::path::Path, cx: &mut TestAppContext) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            settings::init(settings::UiSettings::default(), dir, cx);
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            )
        })
    }

    /// What the agent would get from the composer: its cards expanded.
    /// Checks the quote went in as exactly one cite card.
    fn composer_text(composer: &Entity<Composer>, cx: &App) -> String {
        let raw = composer.read(cx).input.read(cx).text().to_string();
        let labels: Vec<String> = crate::composer::paste_card_labels(&raw);
        assert_eq!(labels, ["the backoff never resets"], "{raw}");
        crate::composer::expand_paste_cards(&raw).into_owned()
    }

    #[gpui::test]
    fn each_target_gets_the_quote_and_nothing_is_sent(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = shell_window(dir.path(), cx);
        window
            .update(cx, |shell, _, cx| {
                shell.active_chat = "main".into();
                let main: halterio_proto::Chat = serde_json::from_value(serde_json::json!({
                    "id": "main", "deviceId": "local", "cwd": "/tmp/main",
                    "archived": false, "createdAt": Utc::now(),
                }))
                .unwrap();
                shell.state.update(cx, |state, cx| {
                    state.chats = vec![main];
                    state.selected_chat = Some("main".into());
                    cx.notify();
                });
            })
            .unwrap();
        cx.run_until_parked();
        let quote = "> the backoff never resets\n\nWhy?\n\n";
        let plain = "> the backoff never resets\n\n";
        window
            .update(cx, |shell, _, cx| {
                let transcript = shell.transcript.clone();
                shell.quote_selection(
                    &transcript,
                    Some("main"),
                    "the backoff never resets",
                    "Why?",
                    QuoteTarget::Message,
                    cx,
                );
                assert_eq!(composer_text(&shell.composer, cx), quote);

                shell.quote_selection(
                    &transcript,
                    Some("main"),
                    "the backoff never resets",
                    "",
                    QuoteTarget::SideChat,
                    cx,
                );
                let side = &shell.side_chats[&shell.side_chat_seq];
                assert_eq!(composer_text(&side.composer, cx), plain);
                assert!(side.state.read(cx).side_chat_unsaved(), "not sent");

                shell.quote_selection(
                    &transcript,
                    Some("main"),
                    "the backoff never resets",
                    "",
                    QuoteTarget::NewSession,
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.state.read(cx).selected_chat, None, "on the canvas");
                assert_eq!(composer_text(&shell.composer, cx), plain);
                // The session's own draft kept its quote.
                shell.state.update(cx, |state, cx| {
                    state.selected_chat = Some("main".into());
                    cx.notify();
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(composer_text(&shell.composer, cx), quote);
            })
            .unwrap();
    }
}
