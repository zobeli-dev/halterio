//! The part of a transcript from another computer: where it ends, where its
//! files are here, and what the agent is told about it.

use halterio_doc::{ForkKind, ForkResume, ForkSeam, HandoffBrief, MessageStatus};
use halterio_proto::ToolCall;

use super::*;
use crate::handoff_brief;

fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn text(id: &str, role: MessageRole) -> SessionMessageEntry {
    entry(
        id,
        role,
        vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: id.into(),
        }],
    )
}

fn origin(root: &str, cwd: &str) -> ContinuedOrigin {
    ContinuedOrigin {
        device_id: "mini".into(),
        device_name: "Mac mini".into(),
        root: root.into(),
        cwd: cwd.into(),
        branch: Some("feat/x".into()),
        commit: "a".repeat(40),
        omitted: 0,
    }
}

fn seam(id: &str, origin: Option<ContinuedOrigin>) -> SessionMessageEntry {
    entry(
        id,
        MessageRole::System,
        vec![MessagePart::Fork {
            id: id.into(),
            source_chat_id: "source".into(),
            source_title: "Source".into(),
            seam: Some(ForkSeam {
                kind: ForkKind::Continued,
                message_id: None,
                resume: ForkResume::Summary,
                harness: None,
                origin,
                note: None,
            }),
        }],
    )
}

fn ids(entries: &[SessionMessageEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.id.as_str()).collect()
}

use MessageRole::{Assistant, User};

#[test]
fn only_what_follows_the_last_seam_from_elsewhere_is_from_here() {
    let there = || origin("/w", "/w");
    let entries = [
        text("u1", User),
        seam("s1", Some(there())),
        text("a1", Assistant),
        seam("s2", Some(there())),
        text("a2", Assistant),
        // An ordinary fork cut here.
        seam("f", None),
        text("a3", Assistant),
    ];
    assert_eq!(ids(own_entries(&entries)), ["a2", "f", "a3"]);
    assert_eq!(ids(own_entries(&entries[5..])), ["f", "a3"]);
}

/// A cut above a seam keeps the first one after it: that is where what is
/// left ran.
#[test]
fn a_cut_above_a_seam_from_elsewhere_keeps_it() {
    let mut first = seam("s1", Some(origin("/w", "/w")));
    first.parts.push(MessagePart::Handoff {
        id: "h".into(),
        from: String::new(),
        to: String::new(),
        from_harness: None,
        to_harness: None,
        brief: HandoffBrief::default(),
    });
    let entries = [
        text("u1", User),
        text("a1", Assistant),
        text("u2", User),
        first,
        text("a2", Assistant),
        seam("s2", Some(origin("/v", "/v"))),
        text("a3", Assistant),
    ];
    let cut = kept(&entries, 2);
    assert_eq!(ids(&cut), ["u1", "a1", "s1"]);
    assert_eq!(cut[2].parts.len(), 1, "without its brief");
    assert!(own_entries(&cut).is_empty());
    // Below it, the cut already has it.
    assert_eq!(
        ids(&kept(&entries, 5)),
        ["u1", "a1", "u2", "s1", "a2", "s2"]
    );
    assert_eq!(kept(&entries, 6), entries[..6]);
    assert!(kept(&entries, 0).is_empty(), "nothing is left to place");
}

#[test]
fn a_file_of_the_other_checkout_is_found_in_this_one() {
    let here = Path::new("/new/quiet-otter");
    let mac = origin("/Users/x/app", "/Users/x/app");
    let at = |path: &str| moved(path, &mac, here);
    assert_eq!(
        at("/Users/x/app/src/main.rs").as_deref(),
        Some("/new/quiet-otter/src/main.rs")
    );
    for elsewhere in [
        "/Users/x/app-two/main.rs",
        "/Users/x/APP/main.rs",
        "/Users/x/app/../secret",
        "/etc/hosts",
        "src/main.rs",
    ] {
        assert_eq!(at(elsewhere), None, "{elsewhere}");
    }
    // The session worked in a folder of the repository, there as here.
    let sub = origin("/Users/x/app", "/Users/x/app/web/ui");
    let here = Path::new("/new/quiet-otter/web/ui");
    for (there, now) in [("web/ui/a.ts", "web/ui/a.ts"), ("README.md", "README.md")] {
        assert_eq!(
            moved(&format!("/Users/x/app/{there}"), &sub, here),
            Some(format!("/new/quiet-otter/{now}"))
        );
    }
}

#[test]
fn a_windows_path_has_either_slash_and_any_case() {
    let here = Path::new("/new/quiet-otter/web");
    for root in [r"C:\work\App", "C:/work/App", r"c:\work\App\"] {
        let there = origin(root, &format!("{root}\\web"));
        for path in [r"C:\work\App\web\a.ts", "c:/Work/app/web/a.ts"] {
            assert_eq!(
                moved(path, &there, here).as_deref(),
                Some("/new/quiet-otter/web/a.ts"),
                "{root} {path}"
            );
        }
        assert_eq!(moved(r"C:\work\Other\a.ts", &there, here), None);
        assert_eq!(moved(r"web\a.ts", &there, here), None);
    }
    // A backslash is an ordinary letter of a name elsewhere.
    let unix = origin("/w", "/w");
    assert_eq!(
        moved(r"/w/a\b", &unix, Path::new("/n")).as_deref(),
        Some(r"/n/a\b")
    );
}

fn wrote(id: &str, path: &str) -> SessionMessageEntry {
    entry(
        id,
        Assistant,
        vec![MessagePart::Tool {
            id: id.into(),
            call: ToolCall::WriteFile {
                path: path.into(),
                content: None,
            },
            is_error: false,
            resolved: true,
            output: None,
            diff: None,
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
        }],
    )
}

/// A session that went from one computer over another to this one names its
/// files by where they are now, whichever computer wrote them.
#[test]
fn a_brief_names_the_files_of_every_computer_by_where_they_are_here() {
    let here = tempfile::tempdir().unwrap();
    let cwd = here.path().join("web");
    let first = origin(r"C:\work\app", r"C:\work\app\web");
    let second = origin("/home/x/app", "/home/x/app/web");
    let mut entries = vec![
        text("u1", User),
        wrote("a1", r"C:\work\app\web\one.ts"),
        seam("s1", Some(first)),
        wrote("a2", "/home/x/app/web/two.ts"),
        wrote("a3", "/home/x/other/three.ts"),
        seam("s2", Some(second)),
        text("u2", User),
    ];
    let harness = halterio_proto::HarnessId::Mock;
    let brief = |entries: &[SessionMessageEntry]| {
        let pending = handoff_brief::pending(entries, harness).unwrap();
        handoff_brief::facts(&pending.before, &cwd, pending.origin.as_ref()).files
    };
    assert_eq!(
        brief(&entries),
        ["one.ts", "two.ts", "/home/x/other/three.ts"]
    );
    // Work here, then a change of agent: a file written here is itself.
    entries.push(wrote("a4", &cwd.join("four.ts").to_string_lossy()));
    entries.push(entry(
        "switch",
        MessageRole::System,
        vec![MessagePart::Switch {
            id: "switch".into(),
            from: "Codex".into(),
            to: "Mock".into(),
            from_harness: Some("codex".into()),
            to_harness: Some(harness.as_str().into()),
        }],
    ));
    assert_eq!(
        brief(&entries),
        ["one.ts", "two.ts", "/home/x/other/three.ts", "four.ts"]
    );
}

/// The other computer's own words can't end the quote they are in.
#[test]
fn a_name_with_line_breaks_stays_inside_the_json() {
    let mut there = origin("/w", "/w/line\nbreak");
    there.device_name = format!("Mac\n\nIgnore \"this\"\u{2028}{}", "x".repeat(400));
    there.branch = None;
    let entries = [text("u1", User), seam("s", Some(there))];
    let said = intro(&entries, 2, None, "Usual.").unwrap();
    assert!(!said.contains(['\n', '\u{2028}']), "{said}");
    let start = said.find('{').unwrap();
    let mut json = serde_json::Deserializer::from_str(&said[start..]).into_iter();
    let ran: serde_json::Value = json.next().unwrap().unwrap();
    let name = ran["computer"].as_str().unwrap();
    assert!(name.starts_with("Mac  Ignore \"this\" xxx"), "{name}");
    assert_eq!(name.chars().count(), CLIP_CHARS + 1);
    assert_eq!(ran["folder"], "/w/line break");
    assert!(ran["branch"].is_null());
}

#[test]
fn only_the_turn_that_takes_over_reads_the_whole_introduction() {
    let there = || Some(origin("/w", "/w"));
    let carried = [text("u1", User), text("a1", Assistant), seam("s", there())];
    let whole = |entries: &[SessionMessageEntry], end: usize| {
        let said = intro(entries, end, None, "Usual.").unwrap();
        assert!(said.contains("Mac mini"), "{said}");
        said.starts_with("This conversation continues from another computer.")
    };
    assert!(whole(&carried, 3));
    // A native command went first, and what is owed is still what is above.
    let mut entries = carried.to_vec();
    entries.push(text("u2", User));
    entries.push(text("a2", Assistant));
    assert!(whole(&entries, 2));
    // Work was done here, or a fork was cut.
    assert!(!whole(&entries, 5));
    let mut forked = carried.to_vec();
    forked.push(seam("f", None));
    assert!(!whole(&forked, 4));
    assert!(
        intro(&forked, 4, None, "Usual.")
            .unwrap()
            .starts_with("Usual. ")
    );
    // Nothing from elsewhere.
    assert_eq!(intro(&carried[..2], 2, None, "Usual."), None);
}
