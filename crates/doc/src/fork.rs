//! Forks from any message, and edit and resend (plan Q12,
//! docs/design/quality-of-life.md "Q12").
//!
//! A fork's seam ([`crate::MessagePart::Fork`]) says where the copied
//! history ends and how the chat's harness got it: natively (the harness
//! forked its own session at that point) or from a summary (a fresh
//! session, handed a [`crate::HandoffBrief`] and the replayed transcript).
//! Seams written before Q12 carry no [`ForkSeam`]: they are side chats cut
//! at the latest reply, whose history is replayed.

use serde::{Deserialize, Serialize};

/// What a fork seam records beyond its source chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkSeam {
    pub kind: ForkKind,
    /// The user message the cut is made at: the fork keeps its turn
    /// ([`ForkKind::At`]), the edited chat drops it ([`ForkKind::Edited`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub resume: ForkResume,
    /// Slug of the harness the chat continues on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// What changed around the agent at the seam, told to it with the
    /// brief ([`ForkKind::Moved`]: the folder, what didn't come along).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Where the conversation above ran ([`ForkKind::Continued`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<ContinuedOrigin>,
}

/// The checkout on another computer a continued session comes from
/// (DAN-130): that computer's own text, for display and as quoted data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuedOrigin {
    pub device_id: String,
    pub device_name: String,
    /// The checkout's top folder there.
    pub root: String,
    /// The session's folder there: `root` or below it.
    pub cwd: String,
    /// `None` when HEAD was detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub commit: String,
    /// Earlier messages that didn't fit in the copy.
    #[serde(default)]
    pub omitted: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForkKind {
    /// "Fork from here": a new chat with the history through a message's
    /// turn. `source_chat_id` is the chat it was cut from.
    At,
    /// The chat whose message was edited and resent: the history above
    /// stays, the turns from the edited message on moved to
    /// `source_chat_id`.
    Edited,
    /// The copy an edit keeps of the turns it dropped: the whole chat as it
    /// was before the edit, `source_chat_id` being the edited chat.
    Kept,
    /// The session was handed off to another computer here. It is the same
    /// session: `source_chat_id` is empty, and the title names both computers.
    Moved,
    /// "Continue on another computer" (DAN-130): the history came from a
    /// session on another computer, `source_chat_id`; see
    /// [`ForkSeam::origin`].
    Continued,
    /// Written by a newer build.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForkResume {
    /// The harness's own session holds the history up to the seam.
    Native,
    /// A fresh harness session: it gets a handoff brief (written on the
    /// first run after the seam) ahead of the replayed transcript.
    Summary,
    /// Nothing to carry: the cut keeps no conversation.
    Empty,
    #[serde(other)]
    Unknown,
}

impl ForkSeam {
    /// Whether the chat's own harness session holds the turns above.
    pub fn native(&self) -> bool {
        matches!(self.resume, ForkResume::Native | ForkResume::Empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_values_from_newer_writers_still_read() {
        let seam: ForkSeam = serde_json::from_value(serde_json::json!({
            "kind": "merged",
            "resume": "somehow",
            "messageId": "u1",
        }))
        .unwrap();
        assert_eq!(seam.kind, ForkKind::Unknown);
        assert_eq!(seam.resume, ForkResume::Unknown);
        assert_eq!(seam.message_id.as_deref(), Some("u1"));
    }

    fn continued() -> ForkSeam {
        ForkSeam {
            kind: ForkKind::Continued,
            message_id: None,
            resume: ForkResume::Summary,
            harness: Some("codex".into()),
            origin: Some(ContinuedOrigin {
                device_id: "dev-a".into(),
                device_name: "Mac mini".into(),
                root: "/work/app".into(),
                cwd: "/work/app/web".into(),
                branch: Some("feat/x".into()),
                commit: "a".repeat(40),
                omitted: 3,
            }),
            note: None,
        }
    }

    #[test]
    fn a_continued_seam_round_trips() {
        let seam = continued();
        let json = serde_json::to_value(&seam).unwrap();
        assert_eq!(json["kind"], "continued");
        assert_eq!(json["origin"]["deviceName"], "Mac mini");
        assert_eq!(serde_json::from_value::<ForkSeam>(json).unwrap(), seam);
        assert!(!seam.native(), "its session starts without the history");
        // Detached, nothing left out, and a seam from before `origin`.
        let mut detached = continued();
        let origin = detached.origin.as_mut().unwrap();
        origin.branch = None;
        let json = serde_json::to_value(&detached).unwrap();
        assert!(json["origin"].get("branch").is_none());
        assert_eq!(serde_json::from_value::<ForkSeam>(json).unwrap(), detached);
        let old: ForkSeam =
            serde_json::from_value(serde_json::json!({ "kind": "at", "resume": "native" }))
                .unwrap();
        assert_eq!(old.origin, None);
    }

    /// What a build from before DAN-130 makes of the seam: its `ForkSeam`
    /// has no `origin` and its `ForkKind` no `continued`.
    #[test]
    fn an_older_build_reads_a_continued_seam_as_unknown() {
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum OlderKind {
            At,
            Edited,
            Kept,
            #[serde(other)]
            Unknown,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct OlderSeam {
            kind: OlderKind,
            #[serde(default)]
            message_id: Option<String>,
            resume: ForkResume,
            #[serde(default)]
            harness: Option<String>,
        }
        let older: OlderSeam =
            serde_json::from_value(serde_json::to_value(continued()).unwrap()).unwrap();
        assert_eq!(older.kind, OlderKind::Unknown);
        assert_eq!(older.resume, ForkResume::Summary);
        assert_eq!(older.message_id, None);
        assert_eq!(older.harness.as_deref(), Some("codex"));
    }
}
