//! A suggested next prompt (docs/design/prompt-suggestions.md): what the
//! provider thinks the person will say next, offered in the empty composer
//! once a turn completed.
//!
//! Claude Code predicts it by itself when asked to in its `initialize`
//! request; Codex samples one ([`INSTRUCTION`]) beside the thread. The host
//! keeps the latest in the session's doc, tied to the reply it follows, so
//! one that is out of date is never offered.

use serde::{Deserialize, Serialize};

/// The `preferences` row with the account's switch.
pub const PROMPT_SUGGESTION_PREFERENCES_ID: &str = "promptSuggestions";

/// Set in [`crate::RunRequest::env`] by the HOST engine on a run whose
/// harness should predict the next prompt. Host-only like every `env` entry,
/// and never handed to the agent.
pub const PROMPT_SUGGESTIONS_ENV: &str = "HALTERIO_PROMPT_SUGGESTIONS";

/// What a provider without predictions of its own is asked, beside the thread.
pub const INSTRUCTION: &str = "Predict the human user's next message in their own words, \
    under 20 words. Never mimic automatic notifications. If there's no clear follow-up, \
    reply with nothing. Output only the message. Do not use tools.";

/// Longer than this isn't a short follow-up: the model wrote something else.
const MAX_CHARS: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSuggestion {
    /// The transcript entry of the reply it follows. Once anything comes
    /// after that reply, the suggestion is over.
    pub after: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptSuggestionPreferences {
    /// "Suggest the next prompt". On by default.
    pub on: bool,
}

impl Default for PromptSuggestionPreferences {
    fn default() -> Self {
        Self { on: true }
    }
}

/// `raw` as one line to offer, or `None` when it isn't worth offering: no
/// words (asked to "reply with nothing", models send a dash or an ellipsis),
/// too long, or an imitation of the messages Halterio itself sends
/// (`[Halterio watcher …`).
pub fn offerable(raw: &str) -> Option<String> {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let worth = text.chars().any(char::is_alphanumeric)
        && text.chars().count() <= MAX_CHARS
        && !text.chars().any(char::is_control)
        && !text.starts_with("[Halterio")
        && !text.starts_with('<');
    worth.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_short_message_a_person_could_send_is_offered() {
        assert_eq!(
            offerable("  yes,\n go ahead ").as_deref(),
            Some("yes, go ahead")
        );
        assert_eq!(offerable("sí, hazlo").as_deref(), Some("sí, hazlo"));
        for nothing in ["", "  ", "—", "…", "...", "\u{1b}[0mok"] {
            assert_eq!(offerable(nothing), None, "{nothing:?}");
        }
        assert_eq!(offerable("[Halterio watcher \"CI\" fired: push."), None);
        assert_eq!(offerable("<automation-event>x</automation-event>"), None);
        assert_eq!(offerable(&"word ".repeat(80)), None);
    }

    #[test]
    fn the_switch_is_on_until_someone_turns_it_off() {
        let read: PromptSuggestionPreferences = serde_json::from_str("{}").unwrap();
        assert!(read.on);
    }
}
