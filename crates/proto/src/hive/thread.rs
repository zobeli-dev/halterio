//! A bug's other conversations (H13, docs/design/hive.md §9).
//!
//! A bug is its own session, its home conversation, and may have more:
//! top-level sessions that lead from the same home. Each is a
//! `preferences` row `hive-thread:<chatId>` naming the bug (`bugId`) and
//! when it began (`createdAt`). The prefix doesn't start with `hive:`, so a
//! build before H13 reads none of them and shows such a session as a plain
//! one.
//!
//! Each conversation keeps its own digest (the home's `DIGEST.md` for the
//! bug, `threads/<chatId>.md` for another one); the bug's host merges their
//! "Needs you" lines into the bug's row ([`merge_needs`]), with which
//! conversation listed each (`HiveNeeds::from`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{HiveBug, HiveNeeds, MAX_NEEDS, bug, clean_needs};

/// Prefix of a conversation's `preferences` row (`hive-thread:<chatId>`).
pub const HIVE_THREAD_PREFIX: &str = "hive-thread:";

/// Where a conversation's own digest is, inside its bug's home.
pub const THREADS_DIR: &str = "threads";

/// The home's lock: every write into a bug's home holds it (the lead's
/// `hive_file` from any of its conversations, and a hand edit), so two
/// writers never lose each other's lines.
pub const HOME_LOCK_FILE: &str = ".lock";

/// The word people read for one, in a menu and a heading.
pub const NEW_CONVERSATION: &str = "New conversation";

/// One of a bug's other conversations, as the sidebar preferences publish
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HiveThread {
    /// The conversation's own session.
    pub session_id: String,
    /// The bug it belongs to: the bug's session id.
    pub bug_id: String,
    /// When it began: a bug lists its conversations the oldest first.
    pub created_at: DateTime<Utc>,
}

/// Whether `thread_id` may be a conversation: it names its digest's file in
/// the bug's home, so it is held to a bug's own (a home's folder name):
/// letters, digits, `-` and `_`, at most 128. Every client mints UUIDs.
pub fn valid_thread_id(thread_id: &str) -> bool {
    !thread_id.is_empty()
        && thread_id.len() <= 128
        && thread_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `thread_id`'s digest, inside its bug's home. Only for an id
/// [`valid_thread_id`] takes.
pub fn thread_digest_file(thread_id: &str) -> String {
    format!("{THREADS_DIR}/{thread_id}.md")
}

/// The bug `chat_id` is a conversation of, when that bug is in the Hive.
pub fn bug_of<'a>(threads: &'a [HiveThread], bugs: &[HiveBug], chat_id: &str) -> Option<&'a str> {
    threads
        .iter()
        .find(|thread| thread.session_id == chat_id)
        .map(|thread| thread.bug_id.as_str())
        .filter(|bug_id| bug(bugs, bug_id).is_some())
}

/// `bug_id`'s conversations besides its own session, the oldest first. Not
/// checked against the sessions: a view leaves out the ones it doesn't know
/// or that are settled.
pub fn threads_of<'a>(threads: &'a [HiveThread], bug_id: &str) -> Vec<&'a HiveThread> {
    threads
        .iter()
        .filter(|thread| thread.bug_id == bug_id)
        .collect()
}

/// Which conversation listed `needs.items[ix]`: the conversation's session
/// id, the bug's own when the row doesn't say.
pub fn need_from(needs: &HiveNeeds, ix: usize) -> &str {
    needs
        .from
        .get(ix)
        .filter(|_| needs.from.len() == needs.items.len())
        .map_or(needs.session_id.as_str(), String::as_str)
}

/// The "Needs you" lines of several conversations as one row keeps them:
/// each list cleaned as [`clean_needs`] does, in order (the bug's own
/// first), a line listed twice kept once (the first conversation's), at
/// most [`MAX_NEEDS`]. Returns the lines and, for each, the conversation
/// that listed it.
pub fn merge_needs(lists: &[(&str, Vec<String>)]) -> (Vec<String>, Vec<String>) {
    let mut items: Vec<String> = Vec::new();
    let mut from: Vec<String> = Vec::new();
    'lists: for (chat_id, list) in lists {
        for line in clean_needs(list) {
            if items.iter().any(|seen| seen.eq_ignore_ascii_case(&line)) {
                continue;
            }
            items.push(line);
            from.push((*chat_id).to_owned());
            if items.len() == MAX_NEEDS {
                break 'lists;
            }
        }
    }
    (items, from)
}

/// `items` with who listed each, as a row keeps them: cleaned line by line
/// as [`clean_needs`] does, so `from` stays beside its line. A `from` of
/// another length than `items` counts as all `own`'s.
pub fn clean_needs_from(items: &[String], from: &[String], own: &str) -> (Vec<String>, Vec<String>) {
    let aligned = from.len() == items.len();
    let mut clean: Vec<String> = Vec::new();
    let mut by: Vec<String> = Vec::new();
    for (ix, item) in items.iter().enumerate() {
        let Some(line) = clean_needs(std::slice::from_ref(item)).pop() else {
            continue;
        };
        if clean.iter().any(|seen| seen.eq_ignore_ascii_case(&line)) {
            continue;
        }
        clean.push(line);
        by.push(if aligned { from[ix].clone() } else { own.to_owned() });
        if clean.len() == MAX_NEEDS {
            break;
        }
    }
    (clean, by)
}

/// What a crew row or a need from another conversation says after its text:
/// "· in “Morning check”".
pub fn in_conversation(title: &str) -> String {
    format!("· in \u{201c}{}\u{201d}", title.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::Species;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    fn member(id: &str) -> HiveBug {
        HiveBug {
            session_id: id.into(),
            species: Species::Ant,
            space_ids: vec![],
            github_repos: vec![],
            created_at: at(0),
            pull_request_news: true,
            purpose: None,
            paused: false,
            held: 0,
            tidy_notes: false,
            hue: None,
            template: None,
        }
    }

    #[test]
    fn merged_needs_keep_the_home_first_say_each_once_and_who_asked() {
        let (items, from) = merge_needs(&[
            ("bug", strings(&["- Pick Stripe or Adyen", "Nothing"])),
            (
                "t1",
                strings(&["- pick stripe or adyen", "Approve #412", "Approve #412"]),
            ),
            ("t2", strings(&["Name the release"])),
        ]);
        assert_eq!(items, ["Pick Stripe or Adyen", "Approve #412", "Name the release"]);
        assert_eq!(from, ["bug", "t1", "t2"]);

        let many: Vec<String> = (0..6).map(|n| format!("Home {n}")).collect();
        let more: Vec<String> = (0..6).map(|n| format!("Thread {n}")).collect();
        let (items, from) = merge_needs(&[("bug", many), ("t1", more)]);
        assert_eq!(items.len(), MAX_NEEDS);
        assert_eq!(from.iter().filter(|id| *id == "bug").count(), 6, "the home's first");
        assert_eq!(items[7], "Thread 1");
        assert_eq!(merge_needs(&[]), (vec![], vec![]));
    }

    #[test]
    fn cleaning_with_who_asked_keeps_each_beside_its_line() {
        let (items, from) = clean_needs_from(
            &strings(&["- A", "none", "B", "a"]),
            &strings(&["bug", "t1", "t2", "t3"]),
            "bug",
        );
        assert_eq!(items, ["A", "B"]);
        assert_eq!(from, ["bug", "t2"]);
        let (_, from) = clean_needs_from(&strings(&["A", "B"]), &strings(&["t1"]), "bug");
        assert_eq!(from, ["bug", "bug"], "a list of another length is the bug's own");
    }

    #[test]
    fn a_need_without_from_is_the_bug_s_own() {
        let needs: HiveNeeds = serde_json::from_value(serde_json::json!({
            "sessionId": "bug", "items": ["A", "B"], "updatedAt": "2026-11-24T00:00:00Z",
        }))
        .unwrap();
        assert!(needs.from.is_empty());
        assert_eq!(need_from(&needs, 1), "bug");
        assert!(!serde_json::to_string(&needs).unwrap().contains("from"));
        let with = HiveNeeds {
            from: strings(&["bug", "t1"]),
            ..needs.clone()
        };
        assert_eq!(need_from(&with, 1), "t1");
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["from"][1], "t1");
        assert_eq!(serde_json::from_value::<HiveNeeds>(json).unwrap(), with);
        let short = HiveNeeds {
            from: strings(&["t1"]),
            ..needs
        };
        assert_eq!(need_from(&short, 0), "bug", "a list of another length is ignored");
    }

    #[test]
    fn a_conversation_round_trips_and_belongs_only_to_a_bug_in_the_hive() {
        let thread = HiveThread {
            session_id: "t1".into(),
            bug_id: "bug".into(),
            created_at: at(5),
        };
        let json = serde_json::to_value(&thread).unwrap();
        assert_eq!(json["bugId"], "bug");
        assert_eq!(json["sessionId"], "t1");
        assert_eq!(serde_json::from_value::<HiveThread>(json).unwrap(), thread);

        let threads = vec![
            thread,
            HiveThread {
                session_id: "t2".into(),
                bug_id: "gone".into(),
                created_at: at(6),
            },
        ];
        let bugs = [member("bug")];
        assert_eq!(bug_of(&threads, &bugs, "t1"), Some("bug"));
        assert_eq!(bug_of(&threads, &bugs, "t2"), None, "its bug left the Hive");
        assert_eq!(bug_of(&threads, &bugs, "bug"), None);
        assert_eq!(threads_of(&threads, "bug").len(), 1);
        assert_eq!(thread_digest_file("t1"), "threads/t1.md");
        assert_eq!(in_conversation(" Morning check "), "· in “Morning check”");
    }

    #[test]
    fn a_conversation_s_id_is_a_plain_file_name() {
        assert!(valid_thread_id("0b9f6c1e-4d2a-4f7b-9c3e-1a2b3c4d5e6f"));
        assert!(valid_thread_id("t_1"));
        for bad in ["", "../../bug/RULES", "a/b", "a.b", "a b", &"x".repeat(129)] {
            assert!(!valid_thread_id(bad), "{bad:?}");
        }
    }
}
