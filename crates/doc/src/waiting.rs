//! What an agent is waiting on (`waiting_on`, docs/design/waiting.md).
//!
//! The agent says what it waits for (CI on a pull request, a build, the
//! person turning something on) with the MCP `waiting_on` tool. The chat's
//! host stores it as a system entry holding one [`MessagePart::Waiting`],
//! the way a side chat's result is stored, so every device reads the same
//! wait from the transcript. [`current_wait`] says which wait, if any, is
//! still on. The limits live here so the engine and the MCP server agree.

use crate::MessagePart;
use crate::parts::MessageStatus;
use crate::schema::{MessageRole, SessionMessageEntry};

/// Characters a wait's `on` keeps: it's one line under "Waiting on".
pub const WAITING_ON_MAX_CHARS: usize = 160;
/// Bytes a wait's link keeps.
pub const WAITING_LINK_MAX: usize = 2048;

/// A wait as the agent sent it, checked by [`WaitingReport::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingReport {
    pub on: String,
    pub needs_you: bool,
    pub link: Option<String>,
}

impl WaitingReport {
    /// Trim the fields and refuse what doesn't fit, with a message the agent
    /// can act on. Refused, not truncated: a cut line would read as whole.
    pub fn validate(on: &str, needs_you: bool, link: Option<&str>) -> Result<Self, String> {
        let on = single_line(on);
        if on.is_empty() {
            return Err("`on` is empty: say what you're waiting on, e.g. \"CI on PR #314\"".into());
        }
        let chars = on.chars().count();
        if chars > WAITING_ON_MAX_CHARS {
            return Err(format!(
                "`on` is {chars} characters; keep it under {WAITING_ON_MAX_CHARS}: it's one line the user reads"
            ));
        }
        let link = link.map(str::trim).filter(|l| !l.is_empty());
        if let Some(link) = link {
            check_link(link)?;
        }
        Ok(Self {
            on,
            needs_you,
            link: link.map(str::to_owned),
        })
    }

    /// The system entry the chat's host appends.
    pub fn entry(&self, id: &str, created_at: i64, device_id: &str) -> SessionMessageEntry {
        waiting_entry(
            MessagePart::Waiting {
                id: id.to_owned(),
                on: self.on.clone(),
                needs_you: self.needs_you,
                link: self.link.clone(),
                ended: false,
            },
            created_at,
            device_id,
        )
    }
}

/// The system entry that ends the wait before it.
pub fn waiting_ended_entry(id: &str, created_at: i64, device_id: &str) -> SessionMessageEntry {
    waiting_entry(
        MessagePart::Waiting {
            id: id.to_owned(),
            on: String::new(),
            needs_you: false,
            link: None,
            ended: true,
        },
        created_at,
        device_id,
    )
}

fn waiting_entry(part: MessagePart, created_at: i64, device_id: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: part.id().to_owned(),
        role: MessageRole::System,
        parts: vec![part],
        created_at,
        device_id: device_id.to_owned(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

/// An http(s) URL, or a Halterio place (`halterio://…`), with no spaces.
pub fn check_link(link: &str) -> Result<(), String> {
    if link.len() > WAITING_LINK_MAX {
        return Err(format!("link is over {WAITING_LINK_MAX} bytes"));
    }
    let scheme_ok = ["https://", "http://", "halterio://"]
        .iter()
        .any(|scheme| link.len() > scheme.len() && link.starts_with(scheme));
    if !scheme_ok || link.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "link {link:?} isn't an http(s) URL or a halterio:// place"
        ));
    }
    Ok(())
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A wait that is still on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentWait<'a> {
    pub entry_id: &'a str,
    /// Epoch millis.
    pub since: i64,
    pub on: &'a str,
    pub needs_you: bool,
    pub link: Option<&'a str>,
}

/// The chat's wait, if one is on: the newest waiting entry, unless it ends
/// a wait, or the person (or anything that starts a turn) wrote a message
/// after it.
pub fn current_wait(entries: &[SessionMessageEntry]) -> Option<CurrentWait<'_>> {
    for entry in entries.iter().rev() {
        // A fork starts a chat of its own: a wait copied from its source
        // isn't this chat's.
        if entry.role == MessageRole::User
            || entry
                .parts
                .iter()
                .any(|part| matches!(part, MessagePart::Fork { .. }))
        {
            return None;
        }
        let wait = entry.parts.iter().rev().find_map(|part| match part {
            MessagePart::Waiting {
                on,
                needs_you,
                link,
                ended,
                ..
            } => Some((on, *needs_you, link, *ended)),
            _ => None,
        });
        if let Some((on, needs_you, link, ended)) = wait {
            return (!ended).then_some(CurrentWait {
                entry_id: &entry.id,
                since: entry.created_at,
                on,
                needs_you,
                link: link.as_deref(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "hi".into(),
            }],
            created_at: 1,
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn assistant(id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            role: MessageRole::Assistant,
            ..user(id)
        }
    }

    fn wait(id: &str, on: &str) -> SessionMessageEntry {
        WaitingReport::validate(on, false, None)
            .unwrap()
            .entry(id, 5, "d")
    }

    #[test]
    fn the_newest_wait_is_current_until_a_message_or_an_end() {
        let mut entries = vec![user("u1"), assistant("a1"), wait("w1", "CI on PR #3")];
        assert_eq!(current_wait(&entries).unwrap().on, "CI on PR #3");
        // The rest of the agent's reply doesn't end it.
        entries.push(assistant("a2"));
        assert_eq!(current_wait(&entries).unwrap().entry_id, "w1");
        // A newer wait replaces it.
        entries.push(wait("w2", "the build"));
        assert_eq!(current_wait(&entries).unwrap().on, "the build");
        // An end ends it.
        entries.push(waiting_ended_entry("w3", 6, "d"));
        assert_eq!(current_wait(&entries), None);
        // So does a message.
        entries.push(wait("w4", "you"));
        assert!(current_wait(&entries).is_some());
        entries.push(user("u2"));
        assert_eq!(current_wait(&entries), None);
    }

    #[test]
    fn a_wait_before_the_last_message_is_over() {
        let entries = vec![wait("w1", "CI"), user("u1"), assistant("a1")];
        assert_eq!(current_wait(&entries), None);
        assert_eq!(current_wait(&[]), None);
    }

    #[test]
    fn a_fork_leaves_its_source_s_wait_behind() {
        let mut seam = assistant("f1");
        seam.role = MessageRole::System;
        seam.parts = vec![MessagePart::Fork {
            id: "f1".into(),
            source_chat_id: "src".into(),
            source_title: "Source".into(),
            seam: None,
        }];
        let entries = vec![user("u1"), wait("w1", "CI"), seam];
        assert_eq!(current_wait(&entries), None);
    }

    #[test]
    fn validate_keeps_one_short_line_and_a_safe_link() {
        let report = WaitingReport::validate(
            "  you to turn on\nComputer Use ",
            true,
            Some(" halterio://settings/computer-use "),
        )
        .unwrap();
        assert_eq!(report.on, "you to turn on Computer Use");
        assert_eq!(
            report.link.as_deref(),
            Some("halterio://settings/computer-use")
        );
        assert!(report.needs_you);

        assert!(WaitingReport::validate(" ", false, None).is_err());
        assert!(WaitingReport::validate(&"x".repeat(161), false, None).is_err());
        assert!(WaitingReport::validate("CI", false, Some("javascript:alert(1)")).is_err());
        assert!(WaitingReport::validate("CI", false, Some("file:///etc/passwd")).is_err());
        assert!(WaitingReport::validate("CI", false, Some("https://")).is_err());
        assert!(WaitingReport::validate("CI", false, Some("https://a b")).is_err());
        assert_eq!(
            WaitingReport::validate("CI", false, Some("")).unwrap().link,
            None
        );
    }

    #[test]
    fn a_wait_survives_the_doc() {
        let doc = crate::SessionDoc::init("chat-1").unwrap();
        doc.push_message(&user("u1")).unwrap();
        let report = WaitingReport::validate(
            "CI on PR #314",
            false,
            Some("https://github.com/o/r/pull/314/checks"),
        )
        .unwrap();
        doc.push_message(&report.entry("w1", 9, "dev")).unwrap();
        let entries = doc.read_entries().unwrap();
        let current = current_wait(&entries).unwrap();
        assert_eq!(current.on, "CI on PR #314");
        assert_eq!(current.link, Some("https://github.com/o/r/pull/314/checks"));
        assert!(!current.needs_you);
        assert_eq!(current.since, 9);

        doc.push_message(&waiting_ended_entry("w2", 10, "dev"))
            .unwrap();
        assert_eq!(current_wait(&doc.read_entries().unwrap()), None);
    }
}
