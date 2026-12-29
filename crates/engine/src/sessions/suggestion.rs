//! Suggested next prompts in the run loop (docs/design/prompt-suggestions.md):
//! which runs ask for them, and what becomes of one that arrives.

use halterio_proto::prompt_suggestion::{PromptSuggestion, offerable};

use super::Inner;

impl Inner {
    /// Whether `chat_id`'s run should predict the next prompt: the switch is
    /// on, and a person writes in the chat. Each prediction is one more
    /// request on their plan, so a side chat, a bug's crew and an automation,
    /// which mostly run with nobody there, go without.
    pub(super) fn suggests_prompts(&self, chat_id: &str) -> bool {
        let Some(workspace) = self.workspace() else {
            return false;
        };
        workspace.prompt_suggestions_on()
            && !crate::automations::is_automation_chat(chat_id)
            && workspace
                .chat(chat_id)
                .ok()
                .flatten()
                .is_some_and(|chat| chat.is_top_level())
    }

    /// Keep `text` as what may come after the reply `after`. The switch may
    /// have gone off since the run started, and a goal writes the next
    /// message itself.
    pub(super) fn keep_suggestion(
        &self,
        chat_id: &str,
        doc: &halterio_doc::SessionDoc,
        after: &str,
        text: &str,
    ) {
        let Some(text) = offerable(text) else {
            return;
        };
        let goal = self
            .workspace()
            .and_then(|workspace| workspace.goal(chat_id))
            .is_some_and(|goal| goal.is_active());
        if goal || !self.suggests_prompts(chat_id) {
            return;
        }
        let suggestion = PromptSuggestion {
            after: after.to_owned(),
            text,
        };
        if let Err(err) = doc.set_prompt_suggestion(&suggestion) {
            tracing::warn!(chat = %chat_id, error = %err, "prompt suggestion write failed");
        }
    }
}
