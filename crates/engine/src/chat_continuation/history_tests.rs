//! What of a conversation goes along, and how much of it.

use halterio_doc::fork::ContinuedOrigin;
use halterio_doc::{ForkKind, ForkResume, ForkSeam, MessageStatus};
use halterio_proto::ToolCall;

use super::*;

fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: 1,
        device_id: "source".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn text(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    entry(
        id,
        role,
        vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: text.into(),
        }],
    )
}

fn ids(history: &History) -> Vec<&str> {
    history.entries.iter().map(|e| e.id.as_str()).collect()
}

fn waiting(id: &str) -> MessagePart {
    MessagePart::Waiting {
        id: id.into(),
        on: "CI".into(),
        needs_you: false,
        link: None,
        ended: false,
    }
}

#[test]
fn what_acts_on_the_source_or_names_its_blobs_stays() {
    let tool = entry(
        "a",
        MessageRole::Assistant,
        vec![
            MessagePart::Tool {
                id: "t".into(),
                call: ToolCall::Exec {
                    command: "type C:\\work\\app\\README.md".into(),
                },
                is_error: false,
                resolved: true,
                output: Some("hello".into()),
                diff: None,
                output_ref: Some("chat/t".into()),
                output_bytes: Some(12_000),
                diff_ref: Some("chat/t.diff".into()),
                diff_stats: None,
                subagent_ref: Some("chat/sub".into()),
                subagent_status: Some(SubagentStatus::Running),
                subagent_tail: Some("looking".into()),
            },
            MessagePart::Input {
                id: "q".into(),
                request_id: "q".into(),
                questions: Vec::new(),
                resolved: false,
            },
        ],
    );
    let streaming = SessionMessageEntry {
        status: Some(MessageStatus::Streaming),
        ..tool
    };
    let sent = portable(streaming).unwrap();
    assert_eq!(sent.status, Some(MessageStatus::Complete));
    let MessagePart::Tool {
        call,
        output,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        subagent_ref: None,
        subagent_status: Some(SubagentStatus::Done),
        ..
    } = &sent.parts[0]
    else {
        panic!("{:?}", sent.parts[0]);
    };
    assert_eq!(output.as_deref(), Some("hello"), "the preview stays");
    assert_eq!(
        call,
        &ToolCall::Exec {
            command: "type C:\\work\\app\\README.md".into()
        }
    );
    assert!(matches!(
        sent.parts[1],
        MessagePart::Input { resolved: true, .. }
    ));

    // Entries that are only about the source go; one that also says
    // something else keeps that.
    assert_eq!(
        portable(entry("w", MessageRole::System, vec![waiting("w")])),
        None
    );
    let proposal = MessagePart::HiveProposal {
        id: "p".into(),
        name: "Checkout".into(),
        purpose: None,
        species: None,
        space_ids: Vec::new(),
        github_repos: Vec::new(),
    };
    assert_eq!(
        portable(entry("p", MessageRole::System, vec![proposal])),
        None
    );
    let done = MessagePart::DialogDone {
        id: "d2".into(),
        dialog_id: "d".into(),
        outcome: halterio_proto::dialogs::DialogOutcome::Skipped,
        response: None,
    };
    let mixed = entry(
        "d",
        MessageRole::System,
        vec![
            done,
            MessagePart::Text {
                id: "x".into(),
                text: "kept".into(),
            },
        ],
    );
    assert_eq!(portable(mixed).unwrap().parts.len(), 1);
}

/// A session that was a fork, or came from a third computer: its seams are
/// part of the conversation.
#[test]
fn an_earlier_seam_goes_along() {
    let seam = entry(
        "fork:x",
        MessageRole::System,
        vec![MessagePart::Fork {
            id: "fork:x".into(),
            source_chat_id: "before".into(),
            source_title: "Before".into(),
            seam: Some(ForkSeam {
                kind: ForkKind::Continued,
                message_id: None,
                resume: ForkResume::Summary,
                harness: None,
                origin: Some(ContinuedOrigin {
                    device_id: "laptop".into(),
                    device_name: "Laptop".into(),
                    root: "C:\\work\\app".into(),
                    cwd: "C:\\work\\app\\web".into(),
                    branch: Some("main".into()),
                    commit: "a".repeat(40),
                    omitted: 3,
                }),
                note: None,
            }),
        }],
    );
    assert_eq!(portable(seam.clone()), Some(seam));
}

#[test]
fn a_long_conversation_keeps_its_first_message_and_the_newest() {
    let mut entries = vec![text("s", MessageRole::System, "before anything")];
    for n in 0..200 {
        let role = if n % 2 == 0 {
            MessageRole::User
        } else {
            MessageRole::Assistant
        };
        entries.push(text(&format!("m{n}"), role, &"é\"\n".repeat(2_500)));
    }
    let all = json_len(&entries);
    assert!(all > 2 * MAX_HISTORY_BYTES);
    let history = bounded(entries.clone());
    let bytes = json_len(&history.entries);
    assert!(bytes <= MAX_HISTORY_BYTES, "{bytes}");
    assert!(
        bytes + json_len(&entries[1]) + 1 > MAX_HISTORY_BYTES,
        "another one wouldn’t fit: {bytes}"
    );
    let kept = ids(&history);
    assert_eq!(kept[0], "m0");
    assert_eq!(*kept.last().unwrap(), "m199");
    // The rest without a gap, and every message is either here or counted.
    let from = 200 - (kept.len() - 1);
    assert_eq!(kept[1], format!("m{from}"));
    assert_eq!(history.omitted as usize + kept.len(), 200);

    let short = bounded(entries[..4].to_vec());
    assert_eq!(
        (ids(&short), short.omitted),
        (vec!["s", "m0", "m1", "m2"], 0)
    );
    assert_eq!(bounded(Vec::new()).entries, []);
}

#[test]
fn a_reply_whose_start_was_left_out_begins_where_it_is() {
    let mut second = text("a2", MessageRole::Assistant, "second half");
    second.continuation_of = Some("a1".into());
    let entries = vec![
        text("u", MessageRole::User, "go"),
        text("a1", MessageRole::Assistant, &"x".repeat(5_000)),
        second,
    ];
    let history = bounded_to(entries.clone(), 2_000, 100_000);
    assert_eq!(ids(&history), ["u", "a2"]);
    assert_eq!(history.entries[1].continuation_of, None);
    assert_eq!(history.omitted, 1);
    let whole = bounded_to(entries, 100_000, 100_000);
    assert_eq!(whole.entries[2].continuation_of.as_deref(), Some("a1"));
}

#[test]
fn one_entry_over_its_limit_is_cut_with_a_marker() {
    // One long text.
    let entries = vec![
        text("u", MessageRole::User, "read it"),
        text("a", MessageRole::Assistant, &"line\n".repeat(100_000)),
    ];
    let history = bounded(entries);
    assert_eq!(history.omitted, 0);
    assert!(json_len(&history.entries[1]) <= MAX_ENTRY_BYTES);
    let MessagePart::Text { text: cut, .. } = &history.entries[1].parts[0] else {
        panic!();
    };
    assert!(cut.starts_with("line\n"));
    assert!(cut.ends_with("more characters are only in the original session.]"));

    // Many small ones: the oldest go.
    let many: Vec<MessagePart> = (0..2_000)
        .map(|n| MessagePart::Text {
            id: format!("p{n}"),
            text: "y".repeat(200),
        })
        .collect();
    let entries = vec![
        text("u", MessageRole::User, "go"),
        entry("a", MessageRole::Assistant, many),
    ];
    let history = bounded(entries);
    let long = &history.entries[1];
    assert!(json_len(long) <= MAX_ENTRY_BYTES);
    assert!(
        json_len(long) > MAX_ENTRY_BYTES - 1_000,
        "no more than needed"
    );
    assert_eq!(long.parts[0].id(), "a-cut");
    assert_eq!(long.parts.last().unwrap().id(), "p1999");
}
