//! A user message's Q12 actions, from the main transcript or a side chat's:
//! **Edit and resend** loads the message into that transcript's composer
//! (`crate::composer` sends it through `EditChatMessage`), **Fork from
//! here** asks the chat's host for a fork through that message's turn
//! (`ForkChatAt`) and opens it in the right pane like any side chat. A fork
//! seam's link opens the chat on its other side.

use super::*;

impl Shell {
    pub(super) fn on_message_fork_event(
        &mut self,
        transcript: &Entity<Transcript>,
        event: &TranscriptEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TranscriptEvent::EditMessage {
                chat_id,
                message_id,
                text,
            } => self.edit_message(transcript, chat_id, message_id, text, cx),
            TranscriptEvent::ForkFromMessage {
                chat_id,
                message_id,
                worktree,
            } => self.fork_from_message(transcript, chat_id, message_id, *worktree, cx),
            TranscriptEvent::OpenChat { chat_id } => self.open_fork_relative(chat_id, cx),
            _ => {}
        }
    }

    /// The composer that sends for `transcript`'s chat.
    pub(super) fn composer_for(
        &self,
        transcript: &Entity<Transcript>,
        cx: &App,
    ) -> Entity<Composer> {
        if *transcript == self.transcript {
            return self.composer.clone();
        }
        self.side_chat_composer(transcript, cx)
            .unwrap_or_else(|| self.composer.clone())
    }

    fn chat_row(&self, chat_id: &str, cx: &App) -> Option<halterio_proto::Chat> {
        self.state
            .read(cx)
            .chats
            .iter()
            .find(|c| c.id == chat_id)
            .cloned()
    }

    fn edit_message(
        &mut self,
        transcript: &Entity<Transcript>,
        chat_id: &str,
        message_id: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let composer = self.composer_for(transcript, cx);
        let Some(chat) = self.chat_row(chat_id, cx) else {
            return;
        };
        composer.update(cx, |composer, cx| {
            composer.begin_message_edit(
                chat.id.clone(),
                message_id.to_owned(),
                chat.device_id.clone(),
                text.to_owned(),
                cx,
            )
        });
    }

    fn fork_from_message(
        &mut self,
        transcript: &Entity<Transcript>,
        chat_id: &str,
        message_id: &str,
        worktree: bool,
        cx: &mut Context<Self>,
    ) {
        if self.side_chat_creating {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(source) = self.chat_row(chat_id, cx) else {
            return;
        };
        let composer = self.composer_for(transcript, cx);
        let key = self.panel_key(cx);
        // A side chat's fork lists beside it, like its own fork button's.
        let parent = source
            .parent_chat_id
            .clone()
            .unwrap_or_else(|| source.id.clone());
        let params = serde_json::json!({
            "chatId": uuid::Uuid::new_v4().to_string(),
            "sourceChatId": source.id,
            "messageId": message_id,
            "parentChatId": parent,
            "worktree": worktree,
            "targetDeviceId": source.device_id,
        });
        self.side_chat_creating = true;
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<halterio_proto::Chat>(methods::FORK_CHAT_AT, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.side_chat_creating = false;
                match result {
                    Ok(chat) => this.open_side_chat(chat, key, cx),
                    Err(error) => composer.update(cx, |composer, cx| {
                        composer.show_error(crate::user_error::rpc("fork the session", &error), cx)
                    }),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Fixture hook (`q12-fork-fixture`): show `entry_id`'s hover strip in
    /// the main transcript and, with `edit`, open that text for editing.
    pub fn fixture_q12(&mut self, entry_id: &str, edit: Option<&str>, cx: &mut Context<Self>) {
        let entry: SharedString = entry_id.to_owned().into();
        self.transcript.update(cx, |transcript, cx| {
            transcript.fixture_hover(entry.clone(), cx)
        });
        if let Some(text) = edit {
            let chat = self
                .state
                .read(cx)
                .selected_chat
                .clone()
                .unwrap_or_default();
            let transcript = self.transcript.clone();
            self.edit_message(&transcript, &chat, entry_id, text, cx);
        }
    }

    /// A fork seam's link: a side chat opens in the right pane, a main chat
    /// is selected.
    fn open_fork_relative(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.chat_row(chat_id, cx) else {
            return;
        };
        if chat.parent_chat_id.is_some() {
            self.open_child_chat_tab(chat_id, cx);
        } else {
            self.open_chat(chat.id, cx);
        }
    }
}
