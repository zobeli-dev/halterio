//! What a bug is for (H6, docs/design/hive.md §2, §5): one line, set when the
//! bug is made or by its lead, kept in the bug's row (`purpose`) and written
//! into its guide before every run, so every device shows it under the name
//! and the lead starts each turn from it.

use super::{KICKOFF_MARK, kickoff_prompt};

/// How long a purpose may be. It shows under a name on a phone, and the row
/// is an index entry, never a document.
pub const PURPOSE_CHARS: usize = 200;

/// How the guide (`LEAD.md`) states the purpose: the engine writes this line
/// and the bug's Halterio server reads it back ([`purpose_from_guide`]).
pub const PURPOSE_LINE: &str = "What you are for: ";

/// What the guide's purpose line says while there is none yet.
pub const PURPOSE_UNSAVED: &str = "not saved yet";

/// `text` as a row keeps it: one line (whitespace and newlines collapsed),
/// trimmed, without one pair of wrapping quotes, at most [`PURPOSE_CHARS`]
/// characters. `None` when nothing is left.
pub fn clean_purpose(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut line = line.as_str();
    for (open, close) in [('"', '"'), ('“', '”')] {
        // A pair, not a line that starts and ends with quoted words.
        if let Some(inner) = line
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
            .filter(|inner| !inner.contains([open, close]))
        {
            line = inner.trim();
            break;
        }
    }
    if line.is_empty() {
        return None;
    }
    Some(if line.chars().count() > PURPOSE_CHARS {
        let mut cut: String = line.chars().take(PURPOSE_CHARS - 1).collect();
        cut.truncate(cut.trim_end().len());
        cut.push('…');
        cut
    } else {
        line.to_owned()
    })
}

/// The first message a new bug gets. Without a purpose it is
/// [`kickoff_prompt`]: the bug asks what it is for and what to start on.
/// With one, it says what the person gave and asks only what to start on.
/// Either way it starts with [`KICKOFF_MARK`], so every view hides it.
pub fn kickoff_prompt_for(name: &str, purpose: Option<&str>) -> String {
    let Some(purpose) = purpose.and_then(clean_purpose) else {
        return kickoff_prompt(name);
    };
    format!(
        "{KICKOFF_MARK}, {name}, a lead in the Hive. Nobody typed this.]\n\n\
The person said what you are for: “{purpose}”. Say hello in two or three sentences: who you \
are, that you plan the work, keep the notes and run a crew of sessions that do the building, \
reviewing and research, and that the person steers. Say in one sentence what you take your \
purpose to mean, then ask what to start on first. Start nothing yet, and don't mention this \
message."
    )
}

/// The purpose a guide states: the rest of its first line that starts with
/// [`PURPOSE_LINE`]. `None` when there is no such line or it says there is
/// none yet.
pub fn purpose_from_guide(guide: &str) -> Option<String> {
    let rest = guide
        .lines()
        .find_map(|line| line.trim_start().strip_prefix(PURPOSE_LINE.trim_end()))?
        .trim();
    if rest.starts_with(PURPOSE_UNSAVED) {
        return None;
    }
    clean_purpose(rest)
}

#[cfg(test)]
mod tests {
    use super::super::is_kickoff;
    use super::*;

    #[test]
    fn a_purpose_is_one_short_line() {
        assert_eq!(
            clean_purpose("  Keep\n the  checkout green ").as_deref(),
            Some("Keep the checkout green")
        );
        for blank in ["", "   ", "\n\t", "“ ”", "\"\""] {
            assert_eq!(clean_purpose(blank), None, "{blank:?}");
        }
        assert_eq!(
            clean_purpose("“Ship refunds”").as_deref(),
            Some("Ship refunds")
        );
        assert_eq!(
            clean_purpose("\"Ship refunds\"").as_deref(),
            Some("Ship refunds")
        );
        // Only a pair that wraps the whole line goes.
        assert_eq!(
            clean_purpose("The “new” checkout").as_deref(),
            Some("The “new” checkout")
        );
        for quoted in ["\"Checkout\" and \"billing\"", "“Cart” and “payment”"] {
            assert_eq!(clean_purpose(quoted).as_deref(), Some(quoted), "{quoted:?}");
        }
        let long = clean_purpose(&"x".repeat(500)).unwrap();
        assert_eq!(long.chars().count(), PURPOSE_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_kickoff_with_a_purpose_asks_only_what_to_start_on() {
        assert_eq!(
            kickoff_prompt_for("Checkout", None),
            kickoff_prompt("Checkout")
        );
        assert_eq!(
            kickoff_prompt_for("Checkout", Some("  ")),
            kickoff_prompt("Checkout"),
            "a blank purpose is none"
        );
        let kickoff = kickoff_prompt_for("Checkout", Some("Keep the\ncheckout green"));
        assert!(is_kickoff(&kickoff));
        assert!(kickoff.contains("Checkout, a lead in the Hive"));
        assert!(kickoff.contains("what you are for: “Keep the checkout green”"));
        assert!(kickoff.contains("ask what to start on first"));
        assert!(!kickoff.contains("what you are for (which project"));
    }

    #[test]
    fn the_guide_states_the_purpose_on_one_line() {
        let guide = format!(
            "# How Checkout leads\n\n## What you are for\n\n{PURPOSE_LINE}Keep it green\n\nMore.\n"
        );
        assert_eq!(purpose_from_guide(&guide).as_deref(), Some("Keep it green"));
        let unsaved = format!(
            "{PURPOSE_LINE}{PURPOSE_UNSAVED}. As soon as the person has told you, save it.\n"
        );
        assert_eq!(purpose_from_guide(&unsaved), None);
        assert_eq!(purpose_from_guide("# How Checkout leads\n"), None);
    }
}
