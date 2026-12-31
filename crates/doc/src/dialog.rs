//! Agent dialogs in a chat's doc (docs/design/agent-dialogs.md).
//!
//! The agent's `ask_with_dialog` makes one system entry holding a
//! [`MessagePart::Dialog`], as a wait or a proposal does, so every device
//! draws the same dialog from the transcript and it stays there as a record.
//! How it ended is a second entry, a [`MessagePart::DialogDone`]. Only the
//! chat's host writes either. Whether one can still be answered is the
//! host's list (`Session::open_dialogs`), not the transcript: a fork copies
//! the entries, and nobody there waits for an answer.

use halterio_proto::dialogs::{Dialog, DialogOutcome, Response};

use crate::MessagePart;
use crate::parts::MessageStatus;
use crate::schema::{MessageRole, SessionMessageEntry};

/// The parts' kinds, in the doc and on the wire.
pub const KIND: &str = "dialog";
pub const DONE_KIND: &str = "dialogDone";

/// The entry of a dialog the agent just made; the dialog's id is the part's.
pub fn dialog_entry(
    id: &str,
    dialog: Dialog,
    created_at: i64,
    device_id: &str,
) -> SessionMessageEntry {
    let part = MessagePart::Dialog {
        id: id.to_owned(),
        dialog: Box::new(dialog),
    };
    entry(id.to_owned(), part, created_at, device_id)
}

/// The entry that says how dialog `id` ended.
pub fn done_entry(
    id: &str,
    outcome: DialogOutcome,
    response: Option<Response>,
    created_at: i64,
    device_id: &str,
) -> SessionMessageEntry {
    let entry_id = format!("{id}:done");
    let part = MessagePart::DialogDone {
        id: entry_id.clone(),
        dialog_id: id.to_owned(),
        outcome,
        response: response.map(Box::new),
    };
    entry(entry_id, part, created_at, device_id)
}

fn entry(id: String, part: MessagePart, created_at: i64, device_id: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id,
        role: MessageRole::System,
        parts: vec![part],
        created_at,
        device_id: device_id.to_owned(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

/// Dialog `id` in the transcript.
pub fn find_dialog<'a>(entries: &'a [SessionMessageEntry], id: &str) -> Option<&'a Dialog> {
    entries
        .iter()
        .rev()
        .flat_map(|entry| &entry.parts)
        .find_map(|part| match part {
            MessagePart::Dialog { id: found, dialog } if found == id => Some(dialog.as_ref()),
            _ => None,
        })
}

/// How dialog `id` ended, if it did.
pub fn find_done<'a>(
    entries: &'a [SessionMessageEntry],
    id: &str,
) -> Option<(DialogOutcome, Option<&'a Response>)> {
    entries
        .iter()
        .rev()
        .flat_map(|entry| &entry.parts)
        .find_map(|part| match part {
            MessagePart::DialogDone {
                dialog_id,
                outcome,
                response,
                ..
            } if dialog_id == id => Some((*outcome, response.as_deref())),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::SessionDoc;
    use halterio_proto::dialogs::{Answer, Block};

    fn dialog() -> Dialog {
        Dialog {
            title: "Which name?".into(),
            blocks: vec![Block::Input {
                id: String::new(),
                label: "Name".into(),
                placeholder: None,
                value: None,
                multiline: false,
                optional: false,
            }],
            approval: false,
        }
        .validate()
        .unwrap()
    }

    #[test]
    fn a_dialog_and_its_end_round_trip_through_the_doc() {
        let response = Response {
            answers: vec![Answer {
                id: "q1".into(),
                picks: vec![],
                text: "Beetle".into(),
            }],
            ..Default::default()
        };
        let doc = SessionDoc::init("c").unwrap();
        doc.push_message(&dialog_entry("d1", dialog(), 5, "dev"))
            .unwrap();
        assert_eq!(find_done(&doc.read_entries().unwrap(), "d1"), None);
        doc.push_message(&done_entry(
            "d1",
            DialogOutcome::Answered,
            Some(response.clone()),
            6,
            "dev",
        ))
        .unwrap();
        let entries = doc.read_entries().unwrap();
        assert_eq!(find_dialog(&entries, "d1"), Some(&dialog()));
        assert_eq!(find_dialog(&entries, "d2"), None);
        assert_eq!(
            find_done(&entries, "d1"),
            Some((DialogOutcome::Answered, Some(&response)))
        );
        // A build that doesn't know the kinds shows the dialog as a line of
        // text, and its end as nothing.
        let text = crate::schema::doc_part_text(&entries[0].parts[0]).unwrap();
        assert!(text.contains("“Which name?”"), "{text}");
        assert_eq!(crate::schema::doc_part_text(&entries[1].parts[0]), None);
    }
}
