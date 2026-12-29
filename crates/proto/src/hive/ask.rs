//! A bug asks another bug (H22, docs/design/hive.md §5): the message the
//! asked bug gets, and the header the asker's answer comes under.
//!
//! The header starts as every message from another session does
//! (`[Message from Halterio chat …`), so what reads that prefix treats an ask
//! as such a message: not the person's words, not a rule.

/// How long a question may be, in characters.
pub const ASK_CHARS: usize = 8_000;

/// How many questions one bug may have waiting for an answer.
pub const MAX_OPEN_ASKS: usize = 3;

const ASK_START: &str = "[Message from Halterio chat ";
/// After the asker's label. What tells an ask from another message.
const ASK_MIDDLE: &str = ", another bug in the Hive. Answer it in your final reply: Halterio hands that reply to it. Its chat is ";
const ASK_END: &str = ".]\n\n";

/// The first line of the message an asker gets when only answers are in it.
pub const ANSWER_HEADER: &str = "[Answer from another bug in the Hive. Nobody typed this.]";

/// The message a bug gets when another asks it: `name` and `chat_id` are the
/// asker's.
pub fn ask_message(name: &str, chat_id: &str, text: &str) -> String {
    let short = chat_id.get(..8).unwrap_or(chat_id);
    let name = super::one_line(name, 60);
    let label = if name.is_empty() {
        short.to_owned()
    } else {
        format!("{name} ({short})")
    };
    format!("{ASK_START}{label}{ASK_MIDDLE}{chat_id}{ASK_END}{}", text.trim())
}

/// Whether `prompt` is another bug's question ([`ask_message`]).
pub fn is_ask(prompt: &str) -> bool {
    ask_parts(prompt).is_some()
}

/// Whether `prompt` brings an asker nothing but answers.
pub fn is_answer(prompt: &str) -> bool {
    prompt.lines().next() == Some(ANSWER_HEADER)
}

/// An ask's asker, as a person reads it, and the question: for a view that
/// shows "Message from Shop" over the text.
pub fn ask_parts(prompt: &str) -> Option<(&str, &str)> {
    let (header, body) = prompt.strip_prefix(ASK_START)?.split_once(ASK_END)?;
    let (label, _) = header.split_once(ASK_MIDDLE)?;
    let name = label.rsplit_once(" (").map_or(label, |(name, _)| name);
    Some((name, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ask_says_who_asks_and_how_to_answer() {
        let ask = ask_message(" Shop\nkeeper ", "0f3a91c2-full", " Is the API frozen? ");
        let first = ask.lines().next().unwrap();
        assert!(first.starts_with("[Message from Halterio chat Shop keeper (0f3a91c2), another bug in the Hive."));
        assert!(first.contains("in your final reply"));
        assert!(first.ends_with("0f3a91c2-full.]"));
        assert!(is_ask(&ask) && !is_answer(&ask));
        assert_eq!(ask_parts(&ask), Some(("Shop keeper", "Is the API frozen?")));
        assert_eq!(ask_parts(&ask_message(" ", "abc", "Hi")), Some(("abc", "Hi")));
        // An ordinary message from another session is not an ask.
        let plain = "[Message from Halterio chat Shop (0f3a91c2). Reply to it with the Halterio `send_message` tool, chat 0f3a91c2.]\n\nHi";
        assert!(!is_ask(plain));
        assert!(!is_ask("Is the API frozen?"));
        assert!(is_answer(&format!("{ANSWER_HEADER}\n\nYes.")));
    }
}
