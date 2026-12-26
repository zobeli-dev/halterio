//! Prompt recall: ↑ in an empty composer brings back the chat's last sent
//! message, and repeated ↑/↓ step through older and newer ones, the way a
//! shell's history does. Editing a recalled prompt ends the walk; from then
//! on the arrows move the caret again ([`ComposerInput::wants_recall`]).
//!
//! The history is the selected chat's own user messages (unconfirmed echoes
//! included), read when a key is pressed, so nothing new is stored. A
//! recalled prompt brings back its attachments too
//! ([`super::recall_attachments`]) and its paste cards
//! ([`super::paste_card::SentCards`]).

use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};

use super::*;

/// Where a recall walk stands: the chat it belongs to and the index of the
/// prompt on screen (0 = newest). `None` = not recalling.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct PromptRecall {
    chat: String,
    index: Option<usize>,
    /// Bumped on every step, so attachments read back for an earlier step
    /// don't land on a later one.
    pub(super) generation: u64,
    /// The attachments the current recall staged, by id.
    pub(super) attachment_ids: Vec<String>,
}

impl PromptRecall {
    /// Move one step through `prompts` (newest first). Returns the text the
    /// input should show: a prompt, `""` when stepping down past the newest
    /// one, or `None` when there is nowhere to go.
    fn step<T: AsRef<str>>(&mut self, chat: &str, prompts: &[T], older: bool) -> Option<String> {
        if self.chat != chat {
            self.chat = chat.to_string();
            self.index = None;
        }
        if older {
            let next = self.index.map_or(0, |ix| ix + 1);
            let prompt = prompts.get(next)?;
            self.index = Some(next);
            Some(prompt.as_ref().to_string())
        } else {
            match self.index? {
                0 => {
                    self.index = None;
                    Some(String::new())
                }
                ix => {
                    let prompt = prompts.get(ix - 1)?;
                    self.index = Some(ix - 1);
                    Some(prompt.as_ref().to_string())
                }
            }
        }
    }
}

/// One sent prompt: its text and the uploads that went with it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SentPrompt {
    text: String,
    /// Upload paths, in the order they went out.
    attachments: Vec<String>,
}

impl AsRef<str> for SentPrompt {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// A chat's sent prompts, newest first: the text of each user message
/// without its attachment references, skipping empty ones and repeats of
/// the prompt right after it (sending the same thing twice recalls once).
fn sent_prompts<'a>(
    entries: impl DoubleEndedIterator<Item = &'a SessionMessageEntry>,
) -> Vec<SentPrompt> {
    let mut prompts: Vec<SentPrompt> = Vec::new();
    for entry in entries.rev() {
        if entry.role != MessageRole::User {
            continue;
        }
        let raw = entry
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let parsed = crate::attachments::parse_user_message_images(&raw);
        // A debug-mode message is recalled as the person's own words.
        let text = halterio_proto::debug_mode::strip(parsed.text.trim()).trim();
        if text.is_empty() || prompts.last().is_some_and(|last| last.text == text) {
            continue;
        }
        prompts.push(SentPrompt {
            text: text.to_string(),
            attachments: parsed
                .attachments
                .into_iter()
                .map(|att| att.path)
                .collect(),
        });
    }
    prompts
}

impl Composer {
    /// ↑/↓ from the input ([`ComposerInputEvent::Recall`]).
    pub(super) fn recall_prompt(&mut self, older: bool, cx: &mut Context<Self>) {
        // A side chat's composer and a queued-message edit write somewhere
        // other than the selected chat's transcript.
        if self.side_chat || self.queue_edit_chat_id.is_some() {
            return;
        }
        let state = self.state.read(cx);
        let Some(chat) = state.selected_chat.clone().filter(|id| !id.is_empty()) else {
            return;
        };
        let prompts = sent_prompts(state.transcript.iter().chain(state.pending_echoes()));
        if !older && self.input.read(cx).text().is_empty() {
            // Nothing recalled is on screen (the user cleared it): start over.
            self.prompt_recall = PromptRecall::default();
            return;
        }
        if older && self.input.read(cx).text().is_empty() {
            self.prompt_recall = PromptRecall::default();
        }
        if let Some(text) = self.prompt_recall.step(&chat, &prompts, older) {
            // The last step's attachments leave with its text.
            self.forget_recalled_attachments(cx);
            let index = self.prompt_recall.index;
            // A prompt sent with paste cards comes back with them.
            let text = self
                .sent_cards
                .raw_for(&text)
                .map_or(text, str::to_owned);
            let paths = index
                .and_then(|ix| prompts.get(ix))
                .map(|prompt| prompt.attachments.as_slice())
                .unwrap_or_default();
            let (text, plan) = self.plan_recalled_attachments(&text, paths);
            self.input
                .update(cx, |input, cx| input.load_recalled(text, cx));
            self.load_recalled_attachments(plan, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: MessageRole, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: text.to_string(),
            role,
            parts: vec![MessagePart::Text {
                id: "text".into(),
                text: text.to_string(),
            }],
            created_at: 0,
            device_id: "local".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn prompts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    #[test]
    fn sent_prompts_are_user_text_newest_first_without_repeats() {
        let entries = [
            message(MessageRole::User, "first"),
            message(MessageRole::Assistant, "answer"),
            message(MessageRole::User, "  second  "),
            message(MessageRole::User, "second"),
            message(MessageRole::User, "   "),
            message(MessageRole::User, "third"),
        ];
        assert_eq!(
            sent_prompts(entries.iter())
                .into_iter()
                .map(|prompt| prompt.text)
                .collect::<Vec<_>>(),
            prompts(&["third", "second", "first"])
        );
    }

    #[test]
    fn a_debug_mode_message_is_recalled_without_its_block() {
        let sent = halterio_proto::debug_mode::wrap("the build hangs");
        let entries = [message(MessageRole::User, &sent)];
        assert_eq!(
            sent_prompts(entries.iter())
                .into_iter()
                .map(|prompt| prompt.text)
                .collect::<Vec<_>>(),
            prompts(&["the build hangs"])
        );
    }

    #[test]
    fn up_walks_older_and_stops_at_the_oldest() {
        let history = prompts(&["c", "b", "a"]);
        let mut recall = PromptRecall::default();
        assert_eq!(recall.step("chat", &history, true).as_deref(), Some("c"));
        assert_eq!(recall.step("chat", &history, true).as_deref(), Some("b"));
        assert_eq!(recall.step("chat", &history, true).as_deref(), Some("a"));
        assert_eq!(recall.step("chat", &history, true), None);
        assert_eq!(recall.index, Some(2));
    }

    #[test]
    fn down_walks_newer_then_clears() {
        let history = prompts(&["c", "b", "a"]);
        let mut recall = PromptRecall::default();
        recall.step("chat", &history, true);
        recall.step("chat", &history, true);
        assert_eq!(recall.step("chat", &history, false).as_deref(), Some("c"));
        assert_eq!(recall.step("chat", &history, false).as_deref(), Some(""));
        assert_eq!(recall.step("chat", &history, false), None);
    }

    #[test]
    fn switching_chats_starts_from_the_newest() {
        let mut recall = PromptRecall::default();
        recall.step("one", &prompts(&["x", "y"]), true);
        recall.step("one", &prompts(&["x", "y"]), true);
        assert_eq!(
            recall.step("two", &prompts(&["z"]), true).as_deref(),
            Some("z")
        );
    }

    #[gpui::test]
    fn arrows_in_the_composer_walk_sent_prompts_until_edited(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        cx.update(|cx| super::super::init(cx, ComposerSendBehavior::default()));
        handle
            .update(cx, |composer, window, cx| {
                composer.state.update(cx, |state, _| {
                    state.selected_chat = Some("chat".into());
                    state.transcript = vec![
                        message(MessageRole::User, "first"),
                        message(MessageRole::Assistant, "answer"),
                        message(MessageRole::User, "second"),
                    ];
                });
                let focus = composer.input.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
            })
            .unwrap();
        let text = |cx: &mut gpui::TestAppContext| {
            handle
                .read_with(cx, |composer, cx| composer.input.read(cx).text().to_owned())
                .unwrap()
        };
        let press = |keys: &str, cx: &mut gpui::TestAppContext| {
            cx.simulate_keystrokes(handle.into(), keys);
            cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear())
                .unwrap();
        };
        press("up", cx);
        assert_eq!(text(cx), "second");
        press("up", cx);
        assert_eq!(text(cx), "first");
        press("up", cx);
        assert_eq!(text(cx), "first", "stops at the oldest");
        press("down", cx);
        assert_eq!(text(cx), "second");
        press("down", cx);
        assert_eq!(text(cx), "", "past the newest clears the input");
        press("up", cx);
        assert_eq!(text(cx), "second");
        // Editing ends the walk: the arrows move the caret again.
        press("x", cx);
        assert_eq!(text(cx), "secondx");
        press("up", cx);
        assert_eq!(text(cx), "secondx");
    }

    #[test]
    fn sent_prompts_keep_their_uploads() {
        let chip = halterio_proto::attachment_mentions::attachment_mention_link(1, None);
        let entries = [message(
            MessageRole::User,
            &format!(
                "look at {chip}\n\nAttached images (local files):\n- /u/ab12cd34-Image_1.png\n- /u/ffffffff-notes.md"
            ),
        )];
        let prompts = sent_prompts(entries.iter());
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].text, format!("look at {chip}"));
        assert_eq!(
            prompts[0].attachments,
            ["/u/ab12cd34-Image_1.png", "/u/ffffffff-notes.md"]
        );
    }

    #[gpui::test]
    fn recall_brings_paste_cards_back(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        cx.update(|cx| super::super::init(cx, ComposerSendBehavior::default()));
        let pasted = "line\n".repeat(60);
        let raw = format!("fix this {}", super::super::paste_card::card_link(&pasted));
        let sent = super::super::paste_card::expand(&raw).into_owned();
        handle
            .update(cx, |composer, window, cx| {
                composer.sent_cards.remember(&sent, &raw);
                composer.state.update(cx, |state, _| {
                    state.selected_chat = Some("chat".into());
                    state.transcript = vec![message(MessageRole::User, &sent)];
                });
                let focus = composer.input.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
            })
            .unwrap();
        cx.simulate_keystrokes(handle.into(), "up");
        let text = handle
            .read_with(cx, |composer, cx| composer.input.read(cx).text().to_owned())
            .unwrap();
        assert_eq!(text, raw);
    }

    #[test]
    fn no_history_recalls_nothing() {
        let mut recall = PromptRecall::default();
        let none: &[String] = &[];
        assert_eq!(recall.step("chat", none, true), None);
        assert_eq!(recall.step("chat", none, false), None);
    }
}
