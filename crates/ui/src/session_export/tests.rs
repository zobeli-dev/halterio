//! The export over a fixture session with every part kind, against a golden
//! file (`golden/fixture-session.md`). Regenerate it after an intended change
//! with `HALTERIO_UPDATE_GOLDEN=1`.

use std::collections::HashMap;
use std::io::Read as _;
use std::time::Instant;

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use halterio_doc::{
    ForkKind, ForkResume, ForkSeam, HandoffBrief, MessagePart, MessageRole, MessageStatus,
    ResultArtifacts, ResultStatus, SessionMessageEntry, ToolDiffStat,
};
use halterio_proto::{TodoItem, TodoStatus, ToolCall, ToolDiff, UserInputQuestion};

use super::*;

const GOLDEN: &str = "src/session_export/golden/fixture-session.md";
const DEVICE: &str = "device-mac";
const T0: i64 = 1_763_120_000_000; // 2025-11-14 11:33:20 UTC

fn entry(id: &str, role: MessageRole, at_min: i64, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: T0 + at_min * 60_000,
        device_id: DEVICE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn tool(id: &str, call: ToolCall, output: Option<&str>) -> MessagePart {
    MessagePart::Tool {
        id: id.into(),
        call,
        is_error: false,
        resolved: true,
        output: output.map(str::to_owned),
        diff: None,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        diff_stats: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
    }
}

fn header() -> ExportHeader {
    ExportHeader {
        title: "Fix the login flow".into(),
        project: Some("halterio".into()),
        branch: Some("feat/login-flow".into()),
        device: Some("Studio".into()),
        agent: Some("Claude Code".into()),
        model: Some("claude-opus-5-5".into()),
        created_at: Utc.timestamp_millis_opt(T0).single(),
        last_activity_at: Utc.timestamp_millis_opt(T0 + 30 * 60_000).single(),
        pull_request: Some(PullRequestInfo {
            number: 246,
            title: "Fix the [login] flow".into(),
            url: "https://github.com/zobeli-dev/halterio/pull/246".into(),
            state: "open".into(),
        }),
        related_sessions: vec!["Check the tests".into(), "Draft release notes".into()],
        exported_at: Utc.timestamp_millis_opt(T0 + 60 * 60_000).single().unwrap(),
        utc_offset: FixedOffset::east_opt(0).unwrap(),
    }
}

/// A session with every part kind the transcript draws.
fn fixture_session() -> Vec<SessionMessageEntry> {
    let long_output: String = (1..=120)
        .map(|n| format!("test case_{n:03} ... ok\n"))
        .collect();
    let mut failed_edit = tool(
        "p-edit",
        ToolCall::EditFile {
            path: "crates/ui/src/login.rs".into(),
            old_string: None,
            new_string: None,
        },
        None,
    );
    if let MessagePart::Tool { diff, is_error, .. } = &mut failed_edit {
        *diff = Some(ToolDiff {
            path: "crates/ui/src/login.rs".into(),
            old_text: Some("fn login() {\n    check();\n}\n".into()),
            new_text: "fn login() {\n    check()?;\n    remember();\n}\n".into(),
        });
        *is_error = false;
    }
    let mut stats_edit = tool(
        "p-patch",
        ToolCall::ApplyPatch {
            path: Some("crates/ui/src/session.rs".into()),
        },
        None,
    );
    if let MessagePart::Tool { diff_stats, .. } = &mut stats_edit {
        *diff_stats = Some(vec![ToolDiffStat {
            path: "crates/ui/src/session.rs".into(),
            additions: 12,
            deletions: 3,
        }]);
    }
    let mut failed_run = tool(
        "p-fail",
        ToolCall::Exec {
            command: "cargo clippy -- -D warnings".into(),
        },
        Some("error: unused variable `token`"),
    );
    if let MessagePart::Tool { is_error, .. } = &mut failed_run {
        *is_error = true;
    }
    vec![
        entry(
            "m1",
            MessageRole::User,
            0,
            vec![text(
                "u1",
                &crate::attachments::with_attachments(
                    "The login page loops after **sign in**. Here’s what I see:",
                    &[
                        "/uploads/ab12cd34-screenshot.png".into(),
                        "/uploads/ef56ab78-server.log".into(),
                    ],
                ),
            )],
        ),
        entry(
            "m2",
            MessageRole::Assistant,
            1,
            vec![
                MessagePart::Reasoning {
                    id: "r1".into(),
                    text: "The redirect probably drops the **session cookie**.\n\nCheck `login.rs` first.".into(),
                },
                text("a1", "Let me look at the login handler."),
                tool(
                    "p-read",
                    ToolCall::ReadFile {
                        path: "crates/ui/src/login.rs".into(),
                    },
                    None,
                ),
                tool(
                    "p-search",
                    ToolCall::Search {
                        pattern: "set_cookie".into(),
                        path: Some("crates".into()),
                    },
                    Some("crates/ui/src/login.rs:42: set_cookie(&token)"),
                ),
                tool(
                    "p-test",
                    ToolCall::Exec {
                        command: "cargo test -p halterio-ui login".into(),
                    },
                    Some(&long_output),
                ),
                failed_run,
                MessagePart::Reasoning {
                    id: "r-empty".into(),
                    text: "   ".into(),
                },
                tool(
                    "p-plan",
                    ToolCall::Unknown {
                        name: "ExitPlanMode".into(),
                        input: Some(serde_json::json!({
                            "plan": "## Plan\n\n1. Keep the cookie across the redirect.\n2. Add a test for the loop."
                        })),
                    },
                    None,
                ),
                tool(
                    "p-todo",
                    ToolCall::Todo {
                        items: vec![
                            TodoItem::new("Keep the cookie", TodoStatus::Completed),
                            TodoItem::new("Add a test", TodoStatus::InProgress),
                            TodoItem::new("Update the docs", TodoStatus::Pending),
                        ],
                    },
                    None,
                ),
                failed_edit,
                stats_edit,
                tool(
                    "p-mcp",
                    ToolCall::Mcp {
                        server: "halterio".into(),
                        tool: "show_html".into(),
                        input: Some(serde_json::json!({ "title": "Login states" })),
                    },
                    Some("shown"),
                ),
                MessagePart::Image {
                    id: "img1".into(),
                    path: "/generated/login-diagram.png".into(),
                    name: "login-diagram.png".into(),
                    mime_type: "image/png".into(),
                },
                MessagePart::HtmlPage {
                    id: "html1".into(),
                    path: "/pages/login.html".into(),
                    title: "Login states".into(),
                },
                MessagePart::Visual {
                    id: "vis1".into(),
                    path: "/visuals/flow.luau".into(),
                    title: "Redirect flow".into(),
                },
                text(
                    "a2",
                    "The cookie was set **after** the redirect. Fixed:\n\n```rust\ncheck()?;\n```\n\n| Case | Before | After |\n| --- | --- | --- |\n| Sign in | loops | works |",
                ),
                MessagePart::Input {
                    id: "q1".into(),
                    request_id: "req-1".into(),
                    questions: vec![UserInputQuestion {
                        id: "q".into(),
                        header: "Keep the old cookie name?".into(),
                        question: "Renaming it signs everyone out once.".into(),
                        options: vec!["Keep it".into(), "Rename it".into()],
                        multi_select: false,
                        prefill: None,
                        multiline: false,
                        option_details: Vec::new(),
                    }],
                    resolved: true,
                },
            ],
        ),
        entry("m3", MessageRole::User, 5, vec![text("u2", "Keep it.")]),
        entry(
            "m4",
            MessageRole::System,
            6,
            vec![MessagePart::Fork {
                id: "f1".into(),
                source_chat_id: "chat-source".into(),
                source_title: "Login flow, first try".into(),
                seam: Some(ForkSeam {
                    kind: ForkKind::At,
                    message_id: Some("m3".into()),
                    resume: ForkResume::Summary,
                    harness: Some("codex".into()),
                    note: None,
                    origin: None,
                }),
            }],
        ),
        entry(
            "m5",
            MessageRole::System,
            7,
            vec![
                MessagePart::Switch {
                    id: "s1".into(),
                    from: "Claude Code".into(),
                    to: "Codex".into(),
                    from_harness: Some("claude-code".into()),
                    to_harness: Some("codex".into()),
                },
                MessagePart::Handoff {
                    id: "h1".into(),
                    from: "Claude Code".into(),
                    to: "Codex".into(),
                    from_harness: Some("claude-code".into()),
                    to_harness: Some("codex".into()),
                    brief: HandoffBrief {
                        goal: "Fix the login loop".into(),
                        summary: Some("The cookie fix is in; the test is half written.".into()),
                        summary_by: Some("claude-code".into()),
                        files: vec!["crates/ui/src/login.rs".into()],
                        more_files: 2,
                        diff_stat: Some(" crates/ui/src/login.rs | 3 ++-\n 1 file changed".into()),
                        last_diff: None,
                        open_questions: vec!["Should the cookie expire sooner?".into()],
                        note: None,
                    },
                },
            ],
        ),
        entry(
            "m6",
            MessageRole::Assistant,
            8,
            vec![
                text("a3", "Finishing the test now."),
                MessagePart::Error {
                    id: "e1".into(),
                    message: "Codex stopped: usage limit reached.\nTry again at 4 PM.".into(),
                },
                MessagePart::Result {
                    id: "res1".into(),
                    status: ResultStatus::Done,
                    summary: "The test covers the redirect.".into(),
                    artifacts: ResultArtifacts {
                        branch: Some("feat/login-flow".into()),
                        files: vec!["crates/ui/src/login_tests.rs".into()],
                        pr_url: Some("https://github.com/zobeli-dev/halterio/pull/246".into()),
                        notes: None,
                    },
                },
            ],
        ),
    ]
}

#[test]
fn markdown_matches_the_golden_file() {
    let entries = fixture_session();
    let markdown = render_markdown(&header(), &entries, &AttachmentLinks::Named);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(GOLDEN);
    if std::env::var_os("HALTERIO_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &markdown).unwrap();
    }
    let golden = std::fs::read_to_string(&path).expect("golden file (HALTERIO_UPDATE_GOLDEN=1)");
    assert_eq!(markdown, golden, "export differs from {GOLDEN}");
}

#[test]
fn the_markdown_cuts_long_output_and_folds_tools_and_thinking() {
    let markdown = render_markdown(&header(), &fixture_session(), &AttachmentLinks::Named);
    assert!(markdown.contains("<summary>Thought process</summary>"));
    assert!(markdown.contains("test case_040 ... ok"));
    assert!(!markdown.contains("test case_041"), "output is cut");
    assert!(markdown.contains("*… 80 more lines*"));
    assert!(markdown.contains(
        "<summary><b>Run</b> <code>cargo clippy -- -D warnings</code> (failed)</summary>"
    ));
    // An empty thought shows nowhere in the transcript, so not here either.
    assert_eq!(markdown.matches("Thought process").count(), 1);
    assert!(
        markdown.contains("## Codex · "),
        "replies after a switch are the new agent’s"
    );
}

fn read_zip(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut files = HashMap::new();
    for ix in 0..archive.len() {
        let mut file = archive.by_index(ix).unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        files.insert(file.name().unwrap().into_owned(), data);
    }
    files
}

#[test]
fn the_zip_holds_the_transcript_the_doc_and_the_attachments() {
    let entries = fixture_session();
    let wanted = collect_attachments(&entries, DEVICE);
    let names: Vec<_> = wanted.iter().map(|a| a.file_name.as_str()).collect();
    assert_eq!(names, ["screenshot.png", "server.log", "login-diagram.png"]);
    // The log couldn't be fetched.
    let (fetched, missing): (Vec<_>, Vec<_>) = wanted
        .into_iter()
        .partition(|a| !a.file_name.ends_with(".log"));
    let fetched: Vec<FetchedAttachment> = fetched
        .into_iter()
        .map(|a| FetchedAttachment {
            path: a.path,
            bytes: format!("bytes of {}", a.file_name).into_bytes(),
            file_name: a.file_name,
        })
        .collect();
    let links: HashMap<String, String> = fetched
        .iter()
        .map(|f| (f.path.clone(), f.file_name.clone()))
        .collect();
    let header = header();
    let transcript = render_markdown(&header, &entries, &AttachmentLinks::Archive(&links));
    let json = session_json(None, &entries, header.exported_at).unwrap();
    let cursor = build_zip(
        std::io::Cursor::new(Vec::new()),
        &transcript,
        &json,
        &fetched,
        &missing,
    )
    .unwrap();
    let files = read_zip(cursor.get_ref());

    let mut paths: Vec<_> = files.keys().cloned().collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            "README.txt",
            "attachments/login-diagram.png",
            "attachments/screenshot.png",
            "session.json",
            "transcript.md",
        ]
    );
    let transcript = String::from_utf8(files["transcript.md"].clone()).unwrap();
    assert!(transcript.contains("![screenshot.png](attachments/screenshot.png)"));
    assert!(transcript.contains("![login-diagram.png](attachments/login-diagram.png)"));
    assert!(transcript.contains("*File: server.log (not included, see README.txt)*"));
    let readme = String::from_utf8(files["README.txt"].clone()).unwrap();
    assert!(readme.contains("server.log (/uploads/ef56ab78-server.log)"));
    assert_eq!(
        files["attachments/login-diagram.png"],
        b"bytes of login-diagram.png"
    );
    // session.json is the doc: every part, tool output uncut.
    let doc: serde_json::Value = serde_json::from_slice(&files["session.json"]).unwrap();
    let messages: Vec<SessionMessageEntry> =
        serde_json::from_value(doc["messages"].clone()).unwrap();
    assert_eq!(messages, entries);
    assert_eq!(doc["format"], "halterio-session-export/1");
}

#[test]
fn an_archive_with_everything_fetched_has_no_readme() {
    let entries = fixture_session();
    let json = session_json(None, &entries, Utc::now()).unwrap();
    let cursor = build_zip(std::io::Cursor::new(Vec::new()), "# t\n", &json, &[], &[]).unwrap();
    let files = read_zip(cursor.get_ref());
    assert!(!files.contains_key("README.txt"));
}

/// A long session (about 2,000 transcript rows) exports in well under a second,
/// Markdown and ZIP alike. The time is printed for the PR.
#[test]
fn a_two_thousand_row_session_exports_quickly() {
    let base = fixture_session();
    let mut entries = Vec::new();
    for round in 0..112 {
        for entry in &base {
            let mut entry = entry.clone();
            entry.id = format!("{}-{round}", entry.id);
            entries.push(entry);
        }
    }
    // Count rows the way the transcript builds them.
    let rows: usize = entries
        .iter()
        .map(|entry| {
            crate::transcript::rows_for_entry(entry, false, false, &mut |_, text| {
                std::sync::Arc::new(crate::markdown::parser::parse_full(text))
            })
            .len()
        })
        .sum();
    assert!(rows >= 2_000, "{rows} rows");

    let header = header();
    let started = Instant::now();
    let markdown = render_markdown(&header, &entries, &AttachmentLinks::Named);
    let markdown_time = started.elapsed();
    let started = Instant::now();
    let json = session_json(None, &entries, header.exported_at).unwrap();
    let transcript = render_markdown(
        &header,
        &entries,
        &AttachmentLinks::Archive(&HashMap::new()),
    );
    let zip = build_zip(
        std::io::Cursor::new(Vec::new()),
        &transcript,
        &json,
        &[],
        &[],
    )
    .unwrap();
    let zip_time = started.elapsed();
    println!(
        "export of {rows} rows ({} entries): markdown {markdown_time:?} ({} KB), zip {zip_time:?} ({} KB)",
        entries.len(),
        markdown.len() / 1024,
        zip.get_ref().len() / 1024,
    );
    // Generous for a loaded debug build; a release build is far faster.
    assert!(markdown_time.as_secs_f32() < 5.0, "{markdown_time:?}");
    assert!(zip_time.as_secs_f32() < 5.0, "{zip_time:?}");
}

#[test]
fn the_default_file_name_is_the_safe_title_and_the_date() {
    let date: DateTime<FixedOffset> = FixedOffset::east_opt(3600)
        .unwrap()
        .with_ymd_and_hms(2026, 11, 14, 9, 30, 0)
        .unwrap();
    assert_eq!(
        default_file_name(
            "Fix: the login/redirect loop?",
            date,
            ExportFormat::Markdown
        ),
        "Fix the login redirect loop 2026-11-14.md"
    );
    assert_eq!(
        default_file_name("  ..  ", date, ExportFormat::Zip),
        "Session 2026-11-14.zip"
    );
    let long = "word ".repeat(40);
    let name = default_file_name(&long, date, ExportFormat::Markdown);
    assert!(
        name.chars().count() <= 80 + " 2026-11-14.md".len(),
        "{name}"
    );
}

#[test]
fn repeated_attachment_names_stay_apart() {
    let mut taken = HashMap::new();
    assert_eq!(unique_file_name("shot.png", &mut taken), "shot.png");
    assert_eq!(unique_file_name("Shot.png", &mut taken), "Shot (2).png");
    assert_eq!(unique_file_name("a/b:c", &mut taken), "a b c");
    assert_eq!(unique_file_name("", &mut taken), "attachment");
}

/// A `request_secret` answer reaches the agent as a one-use reference; the
/// value itself never goes through the session doc
/// (docs/design/secret-requests.md), and the export reads only the doc. Run a
/// real request, put what the agent's tool call holds into a session, and
/// check that no export of it contains the value.
#[test]
fn an_export_never_contains_a_requested_secret() {
    use halterio_engine::secret_requests::{Answer, Ask, ChatTurns, Outcome, SecretRequests};
    use halterio_proto::{Session, SessionStatus};
    use std::sync::Arc;

    const VALUE: &str = "ghp_exportTestS3cretValue";

    struct Turns(tokio::sync::watch::Sender<Vec<Session>>);
    impl ChatTurns for Turns {
        fn sessions(&self) -> tokio::sync::watch::Receiver<Vec<Session>> {
            self.0.subscribe()
        }
        fn set_awaiting_user(&self, _: &str, _: bool) {}
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let turns = Arc::new(Turns(
        tokio::sync::watch::channel(vec![Session {
            chat_id: "chat-1".into(),
            device_id: DEVICE.into(),
            status: SessionStatus::Working,
            started_at: None,
            updated_at: Utc::now(),
            last_completed_turn: None,
            last_turn_outcome: None,
            terminal_activity: None,
            running_subagents: 0,
            open_dialogs: Vec::new(),
        }])
        .0,
    ));
    let requests = SecretRequests::open(dir.path(), turns);
    let outcome = runtime.block_on(async {
        let waiting = tokio::spawn({
            let requests = requests.clone();
            async move {
                requests
                    .request(Ask {
                        chat_id: "chat-1".into(),
                        label: "GitHub token".into(),
                        reason: "To open the pull request".into(),
                        placeholder: None,
                        delivery: Default::default(),
                        timeout: std::time::Duration::from_secs(60),
                    })
                    .await
            }
        });
        let mut watch = requests.watch();
        let card = loop {
            if let Some(card) = watch.borrow_and_update().first().cloned() {
                break card;
            }
            watch.changed().await.unwrap();
        };
        requests
            .answer(
                "chat-1",
                &card.id,
                Answer::Save(zeroize::Zeroizing::new(VALUE.to_owned())),
            )
            .unwrap();
        waiting.await.unwrap().unwrap()
    });
    assert!(matches!(outcome, Outcome::Ref(_)));
    let reply = outcome.to_json().to_string();
    assert!(!reply.contains(VALUE));

    // The session as its doc holds it: the call's label and reason, and the
    // tool's reply to the agent.
    let mut entries = fixture_session();
    entries.push(entry(
        "m-secret",
        MessageRole::Assistant,
        20,
        vec![
            tool(
                "p-secret",
                ToolCall::Mcp {
                    server: "halterio".into(),
                    tool: "request_secret".into(),
                    input: Some(serde_json::json!({
                        "label": "GitHub token",
                        "reason": "To open the pull request",
                    })),
                },
                Some(&reply),
            ),
            text(
                "a-secret",
                "Got a reference to the token; opening the pull request.",
            ),
        ],
    ));
    let header = header();
    let markdown = render_markdown(&header, &entries, &AttachmentLinks::Named);
    assert!(markdown.contains("request_secret"));
    assert!(markdown.contains("secret-ref:"));
    let json = session_json(None, &entries, header.exported_at).unwrap();
    let cursor = build_zip(std::io::Cursor::new(Vec::new()), &markdown, &json, &[], &[]).unwrap();
    for (name, bytes) in read_zip(cursor.get_ref()) {
        assert!(
            !String::from_utf8_lossy(&bytes).contains(VALUE),
            "{name} holds the secret"
        );
    }
    assert!(!markdown.contains(VALUE));
}

#[test]
fn a_bugs_proposal_exports_as_one_line_and_its_purpose() {
    let proposal = halterio_doc::hive_proposal::Proposal::validate(
        "Release *notes*",
        Some("Writes the release notes every Friday"),
        Some("moth"),
        &["space-1".into()],
        &[],
    )
    .unwrap();
    let mut entries = fixture_session();
    entries.push(proposal.entry("hive-proposal:1", T0 + 9 * 60_000, DEVICE));
    let markdown = render_markdown(&header(), &entries, &AttachmentLinks::Named);
    assert!(
        markdown.contains(
            "*Proposed a new bug: Release \\*notes\\**\n\nWrites the release notes every Friday\n"
        ),
        "{markdown}"
    );
}
