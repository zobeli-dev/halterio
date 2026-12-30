//! A session that went on as a new one on another computer (DAN-130,
//! docs/design/continue-on-another-computer.md §9): what the phones' session
//! screen says about the two. They show the links; they don't start a
//! continuation.
//!
//! - The continuation's header reads `Continued from Mac mini`.
//! - The More menu opens the session at the other end, from both sides,
//!   while this phone has it: `Open “Fix login” on Studio`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use halterio_proto::{Chat, ChatLink, chat_continuation::went_on};

/// One end of a continuation as a session's row stores it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContinuationLink {
    pub chat_id: String,
    /// The computer's name as of the continuation.
    pub device_name: String,
    pub title: String,
    /// When it was continued, in ms since the epoch.
    pub at_ms: i64,
    /// The person dismissed it (the original's link only).
    pub dismissed: bool,
}

/// One session as the app knows it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ContinuationNode {
    pub id: String,
    /// The title the app shows for it.
    pub title: String,
    /// The computer it runs on, as the app names it.
    pub computer: Option<String>,
    pub continued_from: Option<ContinuationLink>,
    pub continued_to: Option<ContinuationLink>,
}

/// A More menu row that opens the session at the other end.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContinuationOpen {
    pub chat_id: String,
    pub label: String,
}

/// What one session says about its continuations.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContinuationLines {
    pub id: String,
    /// `Continued from Mac mini`, for the header.
    pub from: Option<String>,
    /// The original first, then where the work went on. Only sessions this
    /// phone has.
    pub open: Vec<ContinuationOpen>,
}

/// One [`ContinuationLines`] per session that has something to say.
#[uniffi::export]
pub fn continuation_lines(sessions: Vec<ContinuationNode>) -> Vec<ContinuationLines> {
    let by_id: HashMap<&str, &ContinuationNode> = sessions
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let continuations: Vec<Chat> = sessions
        .iter()
        .filter(|node| node.continued_from.is_some())
        .map(chat)
        .collect();
    let open = |chat_id: &str, then: &str| {
        let node = by_id.get(chat_id)?;
        let computer = computer(node.computer.as_deref(), then);
        Some(ContinuationOpen {
            chat_id: node.id.clone(),
            label: format!("Open “{}” on {computer}", title(&node.title)),
        })
    };
    sessions
        .iter()
        .filter_map(|node| {
            let from = node.continued_from.as_ref();
            let to = went_on(&chat(node), &continuations, |_| None);
            let lines = ContinuationLines {
                id: node.id.clone(),
                from: from.map(|link| {
                    let now = by_id
                        .get(link.chat_id.as_str())
                        .and_then(|node| node.computer.as_deref());
                    format!("Continued from {}", computer(now, &link.device_name))
                }),
                open: from
                    .and_then(|link| open(&link.chat_id, &link.device_name))
                    .into_iter()
                    .chain(to.and_then(|link| open(&link.chat_id, &link.device_name)))
                    .collect(),
            };
            (lines.from.is_some() || !lines.open.is_empty()).then_some(lines)
        })
        .collect()
}

/// The computer's name now, else as it was then.
fn computer(now: Option<&str>, then: &str) -> String {
    [now.unwrap_or_default(), then]
        .into_iter()
        .map(|name| clip(name, 40))
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "another computer".into())
}

fn title(title: &str) -> String {
    let title = clip(title, 60);
    if title.is_empty() {
        "New session".into()
    } else {
        title
    }
}

/// Another computer's text on one line, cut to `max` characters.
fn clip(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The row [`went_on`] reads: only what the rule looks at is filled.
fn chat(node: &ContinuationNode) -> Chat {
    Chat {
        id: node.id.clone(),
        device_id: String::new(),
        title: Some(node.title.clone()),
        archived: false,
        cwd: None,
        branch: None,
        checkout_id: None,
        source_context: None,
        config: None,
        last_message_preview: None,
        last_message_at: None,
        created_at: DateTime::<Utc>::UNIX_EPOCH,
        harness_session_id: None,
        harness_session_cwd: None,
        harness_session_harness: None,
        space_id: None,
        last_seen_at: None,
        room_gen: None,
        parent_chat_id: None,
        continued_from: node.continued_from.as_ref().map(link),
        continued_to: node.continued_to.as_ref().map(link),
    }
}

fn link(link: &ContinuationLink) -> ChatLink {
    let at = DateTime::from_timestamp_millis(link.at_ms).unwrap_or_default();
    ChatLink {
        chat_id: link.chat_id.clone(),
        device_id: String::new(),
        device_name: link.device_name.clone(),
        title: link.title.clone(),
        at,
        dismissed_at: link.dismissed.then_some(at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, computer: &str) -> ContinuationNode {
        ContinuationNode {
            id: id.into(),
            title: format!("Title of {id}"),
            computer: Some(computer.into()),
            continued_from: None,
            continued_to: None,
        }
    }

    fn to(chat_id: &str, at_ms: i64) -> ContinuationLink {
        ContinuationLink {
            chat_id: chat_id.into(),
            device_name: "Named then".into(),
            title: "Titled then".into(),
            at_ms,
            dismissed: false,
        }
    }

    fn pair() -> Vec<ContinuationNode> {
        let mut old = node("old", "Mac mini");
        old.continued_to = Some(to("new", 5));
        let mut new = node("new", "Studio");
        new.continued_from = Some(to("old", 5));
        vec![old, new, node("other", "Studio")]
    }

    fn labels(lines: &[ContinuationLines], id: &str) -> Vec<String> {
        lines
            .iter()
            .filter(|line| line.id == id)
            .flat_map(|line| line.open.iter().map(|open| open.label.clone()))
            .collect()
    }

    #[test]
    fn both_ends_open_the_other_and_only_the_new_one_says_from_where() {
        let lines = continuation_lines(pair());
        assert_eq!(lines.len(), 2, "a session with no links says nothing");
        assert_eq!(lines[0].from, None);
        assert_eq!(labels(&lines, "old"), ["Open “Title of new” on Studio"]);
        assert_eq!(lines[0].open[0].chat_id, "new");
        assert_eq!(lines[1].from.as_deref(), Some("Continued from Mac mini"));
        assert_eq!(labels(&lines, "new"), ["Open “Title of old” on Mac mini"]);
    }

    #[test]
    fn a_session_this_phone_does_not_have_is_named_but_not_opened() {
        let mut chats = pair();
        chats.remove(0);
        let lines = continuation_lines(chats);
        assert_eq!(lines[0].from.as_deref(), Some("Continued from Named then"));
        assert!(lines[0].open.is_empty());
        // The original without its continuation has nothing left to say.
        let mut chats = pair();
        chats.remove(1);
        assert!(continuation_lines(chats).is_empty());
    }

    #[test]
    fn an_unmarked_original_finds_its_newest_continuation_and_a_dismissed_one_none() {
        let mut chats = pair();
        chats[0].continued_to = None;
        chats[2].continued_from = Some(to("old", 9));
        let lines = continuation_lines(chats.clone());
        assert_eq!(labels(&lines, "old"), ["Open “Title of other” on Studio"]);
        chats[0].continued_to = Some(ContinuationLink {
            dismissed: true,
            ..to("new", 5)
        });
        let lines = continuation_lines(chats);
        assert!(lines.iter().all(|line| line.id != "old"), "{lines:?}");
    }

    #[test]
    fn a_session_in_the_middle_opens_the_original_first() {
        let mut chats = pair();
        chats[1].continued_to = Some(to("other", 8));
        chats[2].continued_from = Some(to("new", 8));
        assert_eq!(
            labels(&continuation_lines(chats), "new"),
            [
                "Open “Title of old” on Mac mini",
                "Open “Title of other” on Studio"
            ]
        );
    }

    #[test]
    fn another_computers_text_is_one_line_and_cut() {
        assert_eq!(clip("a\n b", 40), "a b");
        assert_eq!(clip(&"é".repeat(41), 40).chars().count(), 40);
        assert_eq!(computer(None, " "), "another computer");
        assert_eq!(computer(Some(""), "Mac mini"), "Mac mini");
        assert_eq!(title(""), "New session");
    }
}
