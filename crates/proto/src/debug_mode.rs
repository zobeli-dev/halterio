//! Debug mode: a per-message switch in the desktop composer that asks the
//! agent to work a problem as a debugging task. It is Halterio's own, not a
//! harness option: the send puts one fixed block in front of the prompt
//! ([`wrap`]), so it works with every agent and needs nothing new on the wire.
//! The desktop transcript lifts the block back out ([`unwrap`]) and shows a
//! "Debug" chip; the web app and the phones show the message as sent.

/// The instruction a debug-mode message starts with. Fixed: [`unwrap`]
/// recognizes a message by it, so changing a word leaves earlier messages
/// showing the block as text.
pub const BLOCK: &str = "[Debug mode] Treat this as a bug to track down. \
Work through these steps in order and say what you found at each one:\n\
1. Observe: read the error, the logs and the code involved. Change nothing yet.\n\
2. Reproduce: make the failure happen on demand, with a failing test, a command or a script.\n\
3. Investigate: find the root cause, not only the symptom.\n\
4. Fix: make the smallest change that removes the cause.\n\
5. Verify: run the reproduction and the related tests again and show that they pass.";

/// Between the block and the person's message.
const SEPARATOR: &str = "\n\n";

/// `text` as a debug-mode message: [`BLOCK`], a blank line, then `text`.
/// Empty `text` (a message of attachments only) is the block alone.
pub fn wrap(text: &str) -> String {
    if text.is_empty() {
        BLOCK.to_string()
    } else {
        format!("{BLOCK}{SEPARATOR}{text}")
    }
}

/// The person's own message when `text` is a debug-mode one, `None` when it
/// isn't. Only the exact block at the very start counts, so a message that
/// quotes it further down is left alone.
pub fn unwrap(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(BLOCK)?;
    if rest.is_empty() {
        return Some("");
    }
    rest.strip_prefix(SEPARATOR)
}

/// `text` without the debug-mode block, or `text` itself when it has none.
pub fn strip(text: &str) -> &str {
    unwrap(text).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrapped_message_starts_with_the_block_and_unwraps_to_itself() {
        let sent = wrap("the build fails on Linux");
        assert!(sent.starts_with(BLOCK));
        assert!(sent.ends_with("\n\nthe build fails on Linux"));
        assert_eq!(unwrap(&sent), Some("the build fails on Linux"));
    }

    #[test]
    fn the_block_names_all_five_steps_in_order() {
        let steps = ["Observe", "Reproduce", "Investigate", "Fix", "Verify"];
        let at: Vec<usize> = steps.iter().map(|s| BLOCK.find(s).unwrap()).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
    }

    #[test]
    fn a_multiline_message_keeps_its_lines() {
        let text = "first line\n\nsecond paragraph\n> quoted";
        assert_eq!(unwrap(&wrap(text)), Some(text));
    }

    #[test]
    fn an_attachments_only_message_is_the_block_alone() {
        assert_eq!(wrap(""), BLOCK);
        assert_eq!(unwrap(BLOCK), Some(""));
    }

    #[test]
    fn a_plain_message_is_not_a_debug_one() {
        assert_eq!(unwrap("fix the build"), None);
        assert_eq!(strip("fix the build"), "fix the build");
    }

    #[test]
    fn the_block_counts_only_at_the_start() {
        let quoted = format!("look at this:\n\n{}", wrap("x"));
        assert_eq!(unwrap(&quoted), None);
        // Glued to the text without the blank line: not something wrap made.
        assert_eq!(unwrap(&format!("{BLOCK}more")), None);
    }

    #[test]
    fn strip_removes_the_block() {
        assert_eq!(strip(&wrap("why does it hang")), "why does it hang");
    }
}
