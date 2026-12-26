//! Answer an agent's question two ways (IM40), the shell's half. The
//! composer's question panel forks the session and answers it
//! (`crate::composer::question_fork`); the shell opens the fork beside the
//! session, like any side chat, and sends it its first message from its own
//! composer.

use super::*;

impl Shell {
    pub(super) fn on_question_fork_event(&mut self, event: &ComposerEvent, cx: &mut Context<Self>) {
        if let ComposerEvent::QuestionForked {
            source_chat_id,
            chat,
            prompt,
        } = event
        {
            self.open_question_fork(source_chat_id, chat.clone(), prompt.clone(), cx);
        }
    }

    /// The fork opens in its session's pane (the one on screen, or that
    /// session's own if the person moved on) and gets the second answer.
    fn open_question_fork(
        &mut self,
        source_chat_id: &str,
        chat: halterio_proto::Chat,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let fork_id = chat.id.clone();
        self.open_side_chat(chat, source_chat_id.to_owned(), cx);
        let Some(composer) = self
            .side_chats
            .values()
            .find(|tab| tab.state.read(cx).selected_chat.as_deref() == Some(fork_id.as_str()))
            .map(|tab| tab.composer.clone())
        else {
            tracing::warn!(chat = %fork_id, "question fork: its side chat didn't open");
            return;
        };
        composer.update(cx, |composer, cx| {
            composer.send_question_fork_prompt(prompt, cx)
        });
    }
}
