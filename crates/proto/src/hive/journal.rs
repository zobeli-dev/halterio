//! A bug's journal (docs/design/hive.md §5, "Memory"): `JOURNAL.md` in its
//! home, one entry a turn, the newest last.
//!
//! A bug is a long-lived teammate, not one long context: after a break its
//! next turn starts a fresh agent session (`halterio_engine::hive_fresh`),
//! and that session begins from the bug's notes and the newest entries here
//! instead of the old conversation. The bug writes its own entry at the end of
//! each turn (the `hive_file` tool, file `journal`); when it doesn't, its host
//! writes a plain one ("Asked … Replied …"), so no turn goes unrecorded. Like
//! Orca's memory, the file stays small: past [`JOURNAL_KEEP_BYTES`] the oldest
//! entries move to [`JOURNAL_OLD_FILE`].
//!
//! Pure text functions, shared by the engine (its fallback entry) and the
//! Halterio MCP server (the bug's own).

/// The journal, in the bug's home. Shared by all of its conversations (H13).
pub const JOURNAL_FILE: &str = "JOURNAL.md";
/// Older entries, moved out of [`JOURNAL_FILE`]. Read only for the bug.
pub const JOURNAL_OLD_FILE: &str = "JOURNAL.old.md";
/// What [`JOURNAL_FILE`] keeps before its oldest entries move out.
pub const JOURNAL_KEEP_BYTES: usize = 48 * 1024;
/// What [`JOURNAL_OLD_FILE`] keeps; past it the oldest entries go.
pub const JOURNAL_OLD_KEEP_BYTES: usize = 256 * 1024;
/// One entry's text is cut past this many characters.
pub const JOURNAL_ENTRY_CHARS: usize = 600;

const HEADER: &str = "# Journal\n\nOne entry a turn, the newest last. A new session starts from \
the newest entries and your notes, not from the old conversation.\n\n";
const OLD_HEADER: &str = "# Journal, older entries\n\n";

/// Whether a line starts an entry.
fn is_entry(line: &str) -> bool {
    line.starts_with("- ")
}

/// `text` on one line, its whitespace collapsed, cut to `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match joined.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", joined[..cut].trim_end()),
        None => joined,
    }
}

/// One entry: `- 2026-12-21 14:05 · in “Morning check” · text`. `at` is the
/// local time as the host writes it; `place` is the conversation's title
/// when it isn't the bug's own session.
pub fn journal_entry(at: &str, place: Option<&str>, text: &str) -> String {
    let place = place
        .map(|place| one_line(place, 60))
        .filter(|place| !place.is_empty())
        .map(|place| format!(" · in “{place}”"))
        .unwrap_or_default();
    format!("- {at}{place} · {}", one_line(text, JOURNAL_ENTRY_CHARS))
}

/// The entry a host writes for a turn the bug didn't record itself.
pub fn fallback_journal_text(asked: &str, replied: &str) -> String {
    let asked = one_line(asked, 160);
    let replied = one_line(replied, 280);
    let mut text = String::new();
    if !asked.is_empty() {
        text.push_str(&format!("Asked: “{asked}”"));
    }
    if !replied.is_empty() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&format!("Replied: “{replied}”"));
    }
    if text.is_empty() {
        text.push_str("A turn with no text.");
    }
    text.push_str(" (written by Halterio)");
    text
}

/// What appending one entry gives: the new journal, and the entries moved
/// out of it (oldest first, empty when none).
#[derive(Debug, PartialEq, Eq)]
pub struct JournalAppend {
    pub journal: String,
    pub moved: String,
}

/// `current` with `entry` added at the end. Past [`JOURNAL_KEEP_BYTES`] the
/// oldest entries move out, never the newest. Text before the first entry
/// (the header, or the bug's own preface) stays.
pub fn append_journal(current: &str, entry: &str) -> JournalAppend {
    let mut head = String::new();
    let mut entries: Vec<String> = Vec::new();
    for line in current.lines() {
        if is_entry(line) {
            entries.push(line.to_owned());
        } else if let Some(last) = entries.last_mut() {
            // A line that continues an entry (written by hand) stays with it.
            last.push('\n');
            last.push_str(line);
        } else {
            head.push_str(line);
            head.push('\n');
        }
    }
    if head.trim().is_empty() {
        head = HEADER.to_owned();
    } else if !head.ends_with("\n\n") {
        head.push('\n');
    }
    entries.push(entry.trim_end().to_owned());
    let size = |entries: &[String]| head.len() + entries.iter().map(|e| e.len() + 1).sum::<usize>();
    let mut moved: Vec<String> = Vec::new();
    while entries.len() > 1 && size(&entries) > JOURNAL_KEEP_BYTES {
        moved.push(entries.remove(0));
    }
    let mut journal = head;
    for entry in &entries {
        journal.push_str(entry);
        journal.push('\n');
    }
    let moved = moved.iter().map(|e| format!("{e}\n")).collect();
    JournalAppend { journal, moved }
}

/// The older entries' file with `moved` added at its end, its oldest entries
/// dropped past [`JOURNAL_OLD_KEEP_BYTES`].
pub fn append_old_journal(current: &str, moved: &str) -> String {
    let mut text = if current.trim().is_empty() {
        OLD_HEADER.to_owned()
    } else {
        current.to_owned()
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(moved);
    while text.len() > JOURNAL_OLD_KEEP_BYTES {
        // Drop the first entry after the header.
        let Some(start) = text.find("\n- ").map(|at| at + 1) else {
            break;
        };
        let end = text[start + 2..]
            .find("\n- ")
            .map_or(text.len(), |at| start + 2 + at + 1);
        if end >= text.len() {
            break;
        }
        text.replace_range(start..end, "");
    }
    text
}

/// The newest entries of `journal` that fit in `max_chars`, oldest first.
pub fn newest_journal_entries(journal: &str, max_chars: usize) -> String {
    let mut entries: Vec<String> = Vec::new();
    for line in journal.lines() {
        if is_entry(line) {
            entries.push(line.to_owned());
        } else if let Some(last) = entries.last_mut() {
            last.push('\n');
            last.push_str(line);
        }
    }
    let mut budget = max_chars;
    let mut kept: Vec<&str> = Vec::new();
    for entry in entries.iter().rev() {
        let cost = entry.chars().count() + 1;
        if cost > budget {
            break;
        }
        budget -= cost;
        kept.push(entry);
    }
    kept.reverse();
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_one_line_with_its_time_and_place() {
        assert_eq!(
            journal_entry("2026-12-21 14:05", None, "Shipped the\n  coupon fix."),
            "- 2026-12-21 14:05 · Shipped the coupon fix."
        );
        assert_eq!(
            journal_entry("2026-12-21 14:05", Some("Morning check"), "All green."),
            "- 2026-12-21 14:05 · in “Morning check” · All green."
        );
        let long = journal_entry("t", None, &"x".repeat(JOURNAL_ENTRY_CHARS + 10));
        assert!(long.ends_with('…'));
        assert!(long.chars().count() < JOURNAL_ENTRY_CHARS + 10);
    }

    #[test]
    fn a_fallback_says_what_was_asked_and_answered() {
        assert_eq!(
            fallback_journal_text("Fix the\ncart", "Done: PR #12."),
            "Asked: “Fix the cart” Replied: “Done: PR #12.” (written by Halterio)"
        );
        assert_eq!(
            fallback_journal_text("", ""),
            "A turn with no text. (written by Halterio)"
        );
    }

    #[test]
    fn appending_starts_the_file_and_keeps_the_newest_last() {
        let first = append_journal("", "- a · one");
        assert!(first.journal.starts_with("# Journal\n\n"));
        assert!(first.journal.ends_with("- a · one\n"));
        assert!(first.moved.is_empty());
        let second = append_journal(&first.journal, "- b · two");
        assert!(second.journal.ends_with("- a · one\n- b · two\n"));
        assert_eq!(
            newest_journal_entries(&second.journal, 1000),
            "- a · one\n- b · two"
        );
        assert_eq!(newest_journal_entries(&second.journal, 12), "- b · two");
    }

    #[test]
    fn past_its_size_the_oldest_entries_move_out() {
        let mut journal = String::new();
        let mut moved = String::new();
        for n in 0..400 {
            let entry = format!("- {n:03} · {}", "y".repeat(200));
            let out = append_journal(&journal, &entry);
            journal = out.journal;
            moved.push_str(&out.moved);
        }
        assert!(journal.len() <= JOURNAL_KEEP_BYTES);
        assert!(journal.contains("- 399 ·"), "the newest stays");
        assert!(!journal.contains("- 000 ·"));
        assert!(
            moved.starts_with("- 000 ·"),
            "the oldest moved, oldest first"
        );
        let old = append_old_journal("", &moved);
        assert!(old.starts_with("# Journal, older entries\n\n- 000 ·"));
    }

    #[test]
    fn the_old_file_drops_its_oldest_entries_past_its_size() {
        let mut old = String::new();
        for n in 0..2000 {
            old = append_old_journal(&old, &format!("- {n:04} · {}\n", "z".repeat(200)));
        }
        assert!(old.len() <= JOURNAL_OLD_KEEP_BYTES);
        assert!(old.starts_with("# Journal, older entries\n\n- "));
        assert!(old.contains("- 1999 ·"));
        assert!(!old.contains("- 0000 ·"));
    }
}
