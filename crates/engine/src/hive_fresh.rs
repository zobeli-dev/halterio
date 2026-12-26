//! A lead starts over in a fresh provider session instead of compacting, and
//! after a break.
//!
//! A bug's session never ends: every crew report, pull request update and
//! automation wakes it in the same provider session, so on a 200k window it
//! reaches Claude Code's auto-compact again and again, and once it is past
//! 100k tokens an idle wake also costs a full uncached read (IM1). A lead
//! keeps what it knows in its home (`LEAD.md`, `NOTES.md`, `JOURNAL.md`,
//! `DIGEST.md`, `reports/`), so it doesn't need its whole context: past
//! [`due`], or back after a break (`crate::hive_journal::after_break`), the
//! engine drops the stored resume id for the lead's next turn
//! (`Sessions::dispatch`), and that turn's prompt opens with [`brief`]: why,
//! its notes and the newest entries of its journal, where its other files
//! are, and the end of the conversation. The transcript the person sees stays
//! one chat; only the provider session underneath is new.
//!
//! This is what OpenClaw does with its daily and idle resets and what Capy's
//! Captains get from their Drive: long-lived state lives in files, not in one
//! ever-growing context.

use std::path::Path;

use halterio_doc::{MessagePart, MessageRole, SessionMessageEntry};
use halterio_proto::ContextUsage;

/// From this many tokens of measured context a lead's next turn starts a
/// fresh session: below Claude Code's auto-compact on a 200k window (it
/// compacts at roughly 83%) and at IM1's "ask before resuming" threshold, so
/// neither shows for a lead that keeps working.
pub const FRESH_AT_TOKENS: u64 = 100_000;

/// On a smaller window, the share of it that starts a fresh session.
const FRESH_AT_SHARE: f64 = 0.5;

/// The end of the conversation the fresh session is handed, in characters.
const TAIL_CHARS: usize = 24_000;
/// After a break: less of it, since the journal says what happened.
const BREAK_TAIL_CHARS: usize = 12_000;
/// The lead's notes, inlined from their start.
const NOTES_CHARS: usize = 8_000;
/// The newest journal entries inlined.
const JOURNAL_CHARS: usize = 6_000;

/// Why a lead's turn starts a fresh session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Its context got long ([`due`]).
    Long,
    /// It was away this long (`crate::hive_journal::BREAK`).
    Break(std::time::Duration),
}

/// "3 hours", "2 days", "45 minutes".
fn away(duration: std::time::Duration) -> String {
    let minutes = duration.as_secs() / 60;
    let (n, unit) = if minutes >= 48 * 60 {
        (minutes / (24 * 60), "day")
    } else if minutes >= 60 {
        (minutes / 60, "hour")
    } else {
        (minutes.max(1), "minute")
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}
/// One message of that tail is cut past this.
const MESSAGE_CHARS: usize = 4_000;
/// A tool call in the tail is named with this much of its input.
const TOOL_CHARS: usize = 200;

/// Whether a lead whose session measured `usage` should start its next turn
/// in a fresh one.
pub fn due(usage: Option<ContextUsage>) -> bool {
    let Some(tokens) = usage.and_then(|usage| usage.tokens) else {
        return false;
    };
    let share = usage
        .and_then(|usage| usage.window)
        .filter(|window| *window > 0)
        .map_or(u64::MAX, |window| (window as f64 * FRESH_AT_SHARE) as u64);
    tokens >= FRESH_AT_TOKENS.min(share)
}

/// How [`brief`] starts.
const OPENING: &str = "[Halterio: you are ";

/// Whether `prompt` already opens with a fresh session's [`brief`] (a start
/// retry sends the prompt it was first given).
pub fn is_brief(prompt: &str) -> bool {
    prompt.starts_with(OPENING)
        && prompt
            .lines()
            .next()
            .is_some_and(|line| line.contains(", and this is a fresh session."))
}

/// What the first turn of a lead's fresh session opens with: that it is
/// one and why, its notes and the newest entries of its journal, where the
/// rest of what it knew is kept, and the end of the conversation so far
/// (`current`, the message this turn sends, left out: it follows).
pub fn brief(
    name: &str,
    home: &Path,
    entries: &[SessionMessageEntry],
    current: Option<&str>,
    why: Why,
) -> String {
    let reason = match why {
        Why::Long => "The last one got long, so Halterio started a new one instead of \
compacting it."
            .to_owned(),
        Why::Break(duration) => format!(
            "You were away for {}, so Halterio started a new one from your memory instead of \
resuming the old conversation.",
            away(duration)
        ),
    };
    let notes = crate::hive::read(home, crate::hive::NOTES_FILE)
        .map(|file| file.content)
        .unwrap_or_default();
    let journal = crate::hive::read(home, halterio_proto::hive::JOURNAL_FILE)
        .map(|file| halterio_proto::hive::newest_journal_entries(&file.content, JOURNAL_CHARS))
        .unwrap_or_default();
    let home = home.display();
    let mut out = format!(
        "{OPENING}{name}, and this is a fresh session. {reason} What you knew is kept in your \
home, {home}: your notes and the newest entries of your journal are below; read {guide} and \
{digest} there before you act. Your crew's reports are in {home}/{reports}/. The end of the \
conversation so far follows; the message after it is the one to answer. At the end of this turn, \
add your journal entry as your guide says. Nobody typed this.]",
        guide = crate::hive::GUIDE_FILE,
        digest = crate::hive::DIGEST_FILE,
        reports = crate::hive::REPORTS_DIR,
    );
    let notes = notes.trim();
    if !notes.is_empty() {
        out.push_str("\n\n<notes>\n");
        out.push_str(&clip(notes, NOTES_CHARS));
        if notes.chars().count() > NOTES_CHARS {
            out.push_str(&format!(
                "\n(cut here: the rest is in {}, `hive_file` file `notes`)",
                crate::hive::NOTES_FILE
            ));
        }
        out.push_str("\n</notes>");
    }
    if !journal.is_empty() {
        out.push_str("\n\n<journal>\n");
        out.push_str(&journal);
        out.push_str("\n</journal>");
    }
    let budget = match why {
        Why::Long => TAIL_CHARS,
        Why::Break(_) => BREAK_TAIL_CHARS,
    };
    let tail = tail(entries, current, budget);
    if !tail.is_empty() {
        out.push_str("\n\n<recent_conversation>\n");
        out.push_str(&tail);
        out.push_str("\n</recent_conversation>");
    }
    out
}

/// The newest messages of `entries` that fit `budget` characters, oldest
/// first.
fn tail(entries: &[SessionMessageEntry], current: Option<&str>, mut budget: usize) -> String {
    let mut kept: Vec<String> = Vec::new();
    for entry in entries.iter().rev() {
        if Some(entry.id.as_str()) == current {
            continue;
        }
        let who = match entry.role {
            MessageRole::User => "Message",
            MessageRole::Assistant => "You",
            MessageRole::System => continue,
        };
        let text = message_text(&entry.parts);
        if text.is_empty() {
            continue;
        }
        let block = format!("{who}:\n{}", clip(&text, MESSAGE_CHARS));
        let cost = block.chars().count() + 2;
        if cost > budget {
            break;
        }
        budget -= cost;
        kept.push(block);
    }
    kept.reverse();
    kept.join("\n\n")
}

/// An entry's words and the tools it called (named, not their output: the
/// lead reads again what it needs).
fn message_text(parts: &[MessagePart]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => {
                let text = text.trim();
                (!text.is_empty()).then(|| text.to_owned())
            }
            MessagePart::Tool { call, .. } => Some(format!(
                "(tool: {})",
                clip(&serde_json::to_string(call).unwrap_or_default(), TOOL_CHARS)
            )),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(tokens: u64, window: Option<u64>) -> Option<ContextUsage> {
        Some(ContextUsage {
            tokens: Some(tokens),
            window,
        })
    }

    fn entry(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: format!("{id}:text"),
                text: text.into(),
            }],
            created_at: 0,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[test]
    fn due_from_the_threshold_or_half_a_small_window() {
        assert!(!due(None));
        assert!(!due(Some(ContextUsage::default())));
        assert!(!due(usage(FRESH_AT_TOKENS - 1, Some(200_000))));
        assert!(due(usage(FRESH_AT_TOKENS, Some(200_000))));
        // A 1M window still starts over at the threshold: a lead's state is
        // in its files, and every wake rereads the whole context.
        assert!(due(usage(FRESH_AT_TOKENS, Some(1_000_000))));
        assert!(due(usage(FRESH_AT_TOKENS, None)));
        // A 128k window starts over at half of it.
        assert!(due(usage(64_000, Some(128_000))));
        assert!(!due(usage(63_999, Some(128_000))));
    }

    #[test]
    fn brief_points_at_the_home_and_keeps_the_newest_messages() {
        let home = Path::new("/data/hive/bug-1");
        // The oldest message, then more than the budget holds (each one is
        // cut to MESSAGE_CHARS first), then the newest.
        let mut entries = vec![entry("first", MessageRole::User, "FIRST")];
        for ix in 0..TAIL_CHARS / MESSAGE_CHARS + 1 {
            entries.push(entry(
                &format!("filler{ix}"),
                MessageRole::Assistant,
                &"x".repeat(TAIL_CHARS),
            ));
        }
        entries.extend([
            entry("a", MessageRole::User, "Ship the login fix"),
            entry(
                "b",
                MessageRole::Assistant,
                "Started Fix login in the crew.",
            ),
            entry("now", MessageRole::User, "Any news?"),
        ]);
        let text = brief("Ant", home, &entries, Some("now"), Why::Long);
        assert!(text.starts_with("[Halterio: you are Ant, and this is a fresh session."));
        assert!(text.contains("The last one got long"));
        assert!(text.contains("/data/hive/bug-1: your notes and the newest entries"));
        assert!(text.contains("Message:\nShip the login fix\n\nYou:\nStarted Fix login"));
        // The message this turn sends follows the brief, not inside it; a
        // message past the budget is dropped with all before it.
        assert!(!text.contains("Any news?"));
        assert!(!text.contains("FIRST"));
        assert!(text.contains(&format!("{}…", "x".repeat(MESSAGE_CHARS))));
        assert!(text.chars().count() < TAIL_CHARS + 1_000);
        assert!(text.ends_with("</recent_conversation>"));
        assert!(is_brief(&format!("{text}\n\nAny news?")));
        assert!(!is_brief("Any news?"));
        // A lead's own line starts the same way, but isn't a brief.
        assert!(!is_brief("[Halterio: you are Ant, a lead in the Hive."));
    }

    #[test]
    fn brief_without_history_has_no_conversation_block() {
        let text = brief("Ant", Path::new("/h"), &[], None, Why::Long);
        assert!(!text.contains("recent_conversation"));
        assert!(!text.contains("<notes>") && !text.contains("<journal>"));
    }

    #[test]
    fn after_a_break_the_brief_carries_the_notes_and_the_newest_journal() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(
            home.join(crate::hive::NOTES_FILE),
            "# Notes\n- Ship refunds by Friday.\n",
        )
        .unwrap();
        crate::hive_journal::append(home, "- 2026-12-20 09:00 · Opened PR #12 for refunds.")
            .unwrap();
        crate::hive_journal::append(home, "- 2026-12-20 17:30 · PR #12 merged; next: emails.")
            .unwrap();
        let entries = [entry("a", MessageRole::User, "Morning")];
        let text = brief(
            "Ant",
            home,
            &entries,
            None,
            Why::Break(std::time::Duration::from_secs(3 * 60 * 60 + 50)),
        );
        assert!(text.contains("You were away for 3 hours"), "{text}");
        assert!(is_brief(&text));
        assert!(text.contains("<notes>\n# Notes\n- Ship refunds by Friday.\n</notes>"));
        assert!(text.contains(
            "<journal>\n- 2026-12-20 09:00 · Opened PR #12 for refunds.\n- 2026-12-20 17:30 · PR #12 merged; next: emails.\n</journal>"
        ));
        assert!(text.ends_with("Message:\nMorning\n</recent_conversation>"));
    }

    #[test]
    fn away_reads_in_plain_units() {
        let secs = std::time::Duration::from_secs;
        assert_eq!(away(secs(30)), "1 minute");
        assert_eq!(away(secs(45 * 60)), "45 minutes");
        assert_eq!(away(secs(60 * 60)), "1 hour");
        assert_eq!(away(secs(47 * 60 * 60)), "47 hours");
        assert_eq!(away(secs(3 * 24 * 60 * 60)), "3 days");
    }

    #[test]
    fn tools_are_named_without_their_output() {
        let tool = serde_json::to_value(halterio_proto::ToolCall::Exec {
            command: "gh pr view 12".into(),
        })
        .unwrap();
        let parts: Vec<MessagePart> = serde_json::from_value(serde_json::json!([{
            "kind": "tool",
            "id": "t",
            "call": tool,
            "resolved": true,
            "output": "a very long output",
        }]))
        .unwrap();
        let text = message_text(&parts);
        assert!(text.contains("gh pr view 12"), "{text}");
        assert!(!text.contains("very long output"));
    }
}
