//! The Hive's small sentences on the phones, from the same rules the
//! desktop uses (`halterio_proto::hive`, `hive_handoff`):
//!
//! - [`hive_answer_message`]: what a tap on an answer under a "Needs you"
//!   line sends the bug (H10).
//! - [`hive_in_conversation`]: "· in “Morning check”" after a crew row or a
//!   line from one of a bug's other conversations (H13).
//! - [`handoff_display`], [`handoff_preview`]: a message the person handed
//!   to a bug from another session (H16), as its transcript and a row show
//!   it.
//! - [`hive_paused_line`]: "Paused · 3 waiting" (H11).
//! - [`hive_action_error`]: what a failed Pause, Resume, answer or timer
//!   switch says, in the desktop's `user_error` words.

use halterio_proto::{hive, hive_handoff};

/// What a tap on `choice` under the "Needs you" line `text` sends the bug:
/// the line quoted, then the answer (`halterio_proto::hive::answer_message`).
/// It goes as `QueueMessage {chatId: bug, text, holdForTurnEnd: true}`.
#[uniffi::export]
pub fn hive_answer_message(text: String, choice: String) -> String {
    hive::answer_message(&text, &choice)
}

/// What a paused bug says (H11): "Paused", or "Paused · 3 waiting" when
/// things wait for it on its computer. Its Overview's card leads with it.
#[uniffi::export]
pub fn hive_paused_line(held: u32) -> String {
    hive::paused_line(held)
}

/// "· in “Morning check”": what a crew row or a "Needs you" line from one
/// of a bug's other conversations says after its text.
#[uniffi::export]
pub fn hive_in_conversation(title: String) -> String {
    hive::in_conversation(&title)
}

/// A user message that hands something to a bug from another session
/// (H16): what its transcript shows, "From <title>" over the body. `None`
/// for any other message.
#[uniffi::export]
pub fn handoff_display(text: String) -> Option<String> {
    hive_handoff::display(&text)
}

/// A hand-off as a one-line preview ("From <title>: …"), for a queued row
/// or a bug's row. `None` for any other text, and for a preview a host
/// already stored in that form.
#[uniffi::export]
pub fn handoff_preview(text: String) -> Option<String> {
    hive_handoff::preview(&text)
}

/// The words a failed Hive action shows: "Couldn’t pause the bug. …".
/// `action` is the verb phrase ("pause the bug", "send your answer");
/// `raw` the host's error. A host too old for the op (an unknown op or
/// method) says it needs an update, as the desktop's `user_error` does.
#[uniffi::export]
pub fn hive_action_error(action: String, raw: String) -> String {
    let text = raw.trim();
    let text = text
        .strip_prefix("failed: ")
        .or_else(|| text.strip_prefix("Failed: "))
        .unwrap_or(text)
        .trim();
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("unknown method")
        || lower.contains("unknown variant")
        || lower.contains("host does not support")
        || lower.contains("is not available to paired devices")
    {
        return format!("Couldn’t {action}. Halterio on that computer needs an update.");
    }
    if text.is_empty() || lower.starts_with("bad params") {
        return format!("Couldn’t {action}.");
    }
    let mut message = text.to_owned();
    if !message.ends_with(['.', '!', '?']) {
        message.push('.');
    }
    format!("Couldn’t {action}. {message}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_quotes_the_line_then_gives_the_choice() {
        assert_eq!(
            hive_answer_message("Ship it  behind a flag?".into(), " To everyone ".into()),
            "> Ship it behind a flag?\n\nTo everyone"
        );
    }

    #[test]
    fn a_paused_bug_counts_what_waits() {
        assert_eq!(hive_paused_line(0), "Paused");
        assert_eq!(hive_paused_line(3), "Paused · 3 waiting");
    }

    #[test]
    fn a_conversation_is_named_after_a_line() {
        assert_eq!(
            hive_in_conversation(" Morning check ".into()),
            "· in \u{201c}Morning check\u{201d}"
        );
    }

    #[test]
    fn a_handoff_shows_where_it_came_from() {
        let text = hive_handoff::handoff_message(
            "Look at the flaky test",
            Some(("Fix login", "0123456789abcdef")),
        );
        let shown = handoff_display(text.clone()).expect("a hand-off");
        assert!(shown.starts_with("From Fix login"), "{shown}");
        assert!(shown.ends_with("Look at the flaky test"), "{shown}");
        let preview = handoff_preview(text).expect("a preview");
        assert!(preview.starts_with("From Fix login"), "{preview}");
        assert_eq!(handoff_display("Hello".into()), None);
        assert_eq!(handoff_preview("Hello".into()), None);
    }

    #[test]
    fn an_old_host_needs_an_update_and_other_errors_keep_their_words() {
        assert_eq!(
            hive_action_error(
                "pause the bug".into(),
                "bad params: unknown variant `setHivePaused`, expected one of `createChat`".into()
            ),
            "Couldn’t pause the bug. Halterio on that computer needs an update."
        );
        assert_eq!(
            hive_action_error("pause the bug".into(), "failed: Studio can’t be reached".into()),
            "Couldn’t pause the bug. Studio can’t be reached."
        );
        assert_eq!(
            hive_action_error("send your answer".into(), "  ".into()),
            "Couldn’t send your answer."
        );
    }
}
