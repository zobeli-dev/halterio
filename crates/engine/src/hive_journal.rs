//! A bug's journal and its breaks, on the bug's host (docs/design/hive.md
//! §5, "Memory").
//!
//! Each turn a lead ends leaves one entry in `JOURNAL.md`: the bug's own
//! (the guide asks for it), or, when it wrote none during the turn, a plain
//! one this host writes from what was asked and how the reply began
//! ([`after_turn`]). The host also remembers when each lead's last turn ended
//! ([`TURN_ENDS_DIR`]): a lead coming back after [`BREAK`] starts a fresh agent
//! session from its notes and journal (`crate::hive_fresh`) instead of the
//! old conversation. The same thing Orca's bots and OpenClaw get from memory
//! files: long-lived state in files, each session short.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use halterio_proto::hive::{
    JOURNAL_FILE, JOURNAL_OLD_FILE, append_journal, append_old_journal, fallback_journal_text,
    journal_entry,
};

/// How long a lead is away before its next turn starts a fresh session: an
/// hour, about when Claude's prompt cache is gone anyway, so resuming then
/// rereads the whole context at full price. A back-and-forth, or a crew
/// report arriving mid-task, stays in the same session.
pub const BREAK: Duration = Duration::from_secs(60 * 60);

/// Where the host keeps each lead's last turn end, one file a session.
const TURN_ENDS_DIR: &str = ".turn-ends";

fn turn_end_path(home: &Path, chat_id: &str) -> Option<PathBuf> {
    halterio_proto::hive::valid_thread_id(chat_id).then(|| home.join(TURN_ENDS_DIR).join(chat_id))
}

fn ms(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// When `chat_id`'s last turn as a lead ended, if this host saw one.
pub fn last_turn_end(home: &Path, chat_id: &str) -> Option<SystemTime> {
    let text = std::fs::read_to_string(turn_end_path(home, chat_id)?).ok()?;
    let at: u64 = text.trim().parse().ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_millis(at))
}

/// Whether `chat_id` comes back to lead after a break: its last turn ended at
/// least [`BREAK`] before `now`. `false` when no turn end is known (a bug
/// from before this rule starts fresh past 100k only, until its next turn).
pub fn after_break(home: &Path, chat_id: &str, now: SystemTime) -> bool {
    last_turn_end(home, chat_id)
        .and_then(|end| now.duration_since(end).ok())
        .is_some_and(|away| away >= BREAK)
}

fn note_turn_end(home: &Path, chat_id: &str, now: SystemTime) {
    let Some(path) = turn_end_path(home, chat_id) else {
        return;
    };
    if let Some(dir) = path.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let _ = std::fs::write(&path, ms(now).to_string());
    }
}

/// When `home`'s journal last changed.
fn journal_changed(home: &Path) -> Option<SystemTime> {
    std::fs::metadata(home.join(JOURNAL_FILE))
        .ok()
        .and_then(|meta| meta.modified().ok())
}

/// A lead's turn ended: unless the journal changed since `started` (the bug
/// wrote its entry, or another of its conversations did), add a plain one,
/// "Asked … Replied …". `asked` is read only then: it may read the
/// transcript. `place` is the conversation's title when the lead isn't the
/// bug's own session. Then remember when the turn ended ([`after_break`]).
pub fn after_turn(
    home: &Path,
    chat_id: &str,
    place: Option<&str>,
    started: SystemTime,
    asked: impl FnOnce() -> String,
    replied: &str,
    now: SystemTime,
) {
    if !home.is_dir() {
        return;
    }
    let wrote = journal_changed(home).is_some_and(|changed| changed >= started);
    if !wrote {
        let at = chrono::DateTime::<chrono::Local>::from(now)
            .format("%Y-%m-%d %H:%M")
            .to_string();
        let entry = journal_entry(&at, place, &fallback_journal_text(&asked(), replied));
        if let Err(error) = append(home, &entry) {
            tracing::warn!(%error, home = %home.display(), "couldn't write the bug's journal");
        }
    }
    note_turn_end(home, chat_id, now);
}

/// What the person (or a report, a timer) last asked in `entries`: the
/// newest message that isn't the lead's.
pub fn asked_in(entries: &[halterio_doc::SessionMessageEntry]) -> String {
    entries
        .iter()
        .rev()
        .find(|entry| entry.role == halterio_doc::MessageRole::User)
        .map(|entry| {
            entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    halterio_doc::MessagePart::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// Add `entry` to `home`'s journal under the home's lock, moving the oldest
/// entries out past its size. A link or a folder in its place is left alone.
pub fn append(home: &Path, entry: &str) -> std::io::Result<()> {
    let _lock = crate::hive_edit::lock_home(home)?;
    let path = home.join(JOURNAL_FILE);
    let current = read_plain(&path)?;
    let out = append_journal(&current, entry);
    if !out.moved.is_empty() {
        let old_path = home.join(JOURNAL_OLD_FILE);
        let old = read_plain(&old_path)?;
        write_whole(&old_path, &append_old_journal(&old, &out.moved))?;
    }
    write_whole(&path, &out.journal)
}

/// `path`'s text, empty when it isn't there; an error for a link or folder.
fn read_plain(path: &Path) -> std::io::Result<String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(std::io::Error::other(format!(
            "{} isn’t a plain file",
            path.display()
        ))),
        Ok(_) => std::fs::read_to_string(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// Whole or not at all: views and the agent read the file meanwhile.
fn write_whole(path: &Path, content: &str) -> std::io::Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let partial = path.with_file_name(format!(".{name}.partial"));
    std::fs::write(&partial, content)?;
    std::fs::rename(&partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_the_bug_recorded_gets_no_second_entry() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let started = SystemTime::now() - Duration::from_secs(5);
        append(home, "- 2026-12-21 14:05 · Shipped the coupon fix.").unwrap();
        let mut asked_read = false;
        after_turn(
            home,
            "bug",
            None,
            started,
            || {
                asked_read = true;
                "Ship it".into()
            },
            "Shipped.",
            SystemTime::now(),
        );
        assert!(!asked_read, "the transcript isn't read for a recorded turn");
        let journal = std::fs::read_to_string(home.join(JOURNAL_FILE)).unwrap();
        assert_eq!(journal.matches("\n- ").count(), 1, "{journal}");
    }

    #[test]
    fn a_turn_the_bug_didnt_record_gets_a_plain_entry() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // The journal last changed before this turn started.
        append(home, "- 2026-12-20 09:00 · Older.").unwrap();
        let started = SystemTime::now() + Duration::from_secs(2);
        after_turn(
            home,
            "conv-1",
            Some("Morning check"),
            started,
            || "Is CI green?".into(),
            "All green, nothing to do.",
            started,
        );
        let journal = std::fs::read_to_string(home.join(JOURNAL_FILE)).unwrap();
        let last = journal.lines().last().unwrap();
        assert!(
            last.contains(" · in “Morning check” · Asked: “Is CI green?” Replied: “All green, nothing to do.” (written by Halterio)"),
            "{last}"
        );
    }

    #[test]
    fn a_lead_comes_back_after_a_break() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let now = SystemTime::now();
        assert!(!after_break(home, "bug", now), "no turn end known yet");
        after_turn(home, "bug", None, now, String::new, "Hi.", now);
        assert!(!after_break(
            home,
            "bug",
            now + Duration::from_secs(59 * 60)
        ));
        assert!(after_break(home, "bug", now + BREAK));
        // Each conversation has its own.
        assert!(!after_break(home, "conv-1", now + BREAK));
        // An id that can't name a file is never one.
        assert!(!after_break(home, "../x", now + BREAK));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_journals_place_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let secret = dir.path().join("secret");
        std::fs::write(&secret, "keep").unwrap();
        std::os::unix::fs::symlink(&secret, home.join(JOURNAL_FILE)).unwrap();
        assert!(append(&home, "- x · y").is_err());
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "keep");
    }
}
