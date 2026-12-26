//! The Overview's Done block (H9): which settled crew it lists, what each
//! row says, and five then "Show more", driven with real clicks.

use super::done::done_rows;
use super::tests::seed;
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use chrono::Duration as ChronoDuration;
use gpui::{TestAppContext, VisualTestContext};
use halterio_proto::hive::{HomeFile, HomeFiles};

fn home(files: &[(&str, &str, i64)]) -> HomeFiles {
    HomeFiles {
        home: "/data/hive/b".into(),
        files: files
            .iter()
            .map(|(name, preview, modified_ms)| HomeFile {
                name: (*name).into(),
                bytes: preview.len() as u64,
                modified_ms: *modified_ms,
                preview: (*preview).into(),
                tidied: None,
            })
            .collect(),
    }
}

/// `n` settled crew of bug `b`, `done-0` the newest.
fn settle(state: &mut AppState, n: usize) {
    let now = Utc::now();
    for ix in 0..n {
        let mut chat = state
            .chats
            .iter()
            .find(|chat| chat.id == "b-1")
            .unwrap()
            .clone();
        chat.id = format!("done-{ix}");
        chat.title = Some(format!("Settled {ix}"));
        chat.archived = true;
        chat.last_message_at = Some(now - ChronoDuration::minutes(10 * (ix as i64 + 1)));
        state.chats.push(chat);
    }
}

fn state() -> AppState {
    let mut state = AppState::new();
    state.local_device_id = Some("local".into());
    let chat = |id: &str, parent: Option<&str>, archived: bool, minutes: i64| {
        serde_json::from_value::<halterio_proto::Chat>(serde_json::json!({
            "id": id, "title": id, "deviceId": "local", "archived": archived,
            "parentChatId": parent, "createdAt": Utc::now() - ChronoDuration::days(1),
            "lastMessageAt": Utc::now() - ChronoDuration::minutes(minutes),
        }))
        .unwrap()
    };
    state.chats = vec![
        chat("b", None, false, 1),
        chat("live-1", Some("b"), false, 2),
        chat("0f3a91c2-old", Some("b"), true, 90),
        chat("77aa0000-new", Some("b"), true, 5),
        chat("other-settled", Some("x"), true, 1),
        chat("no-report", Some("b"), true, 30),
    ];
    state
}

#[test]
fn done_lists_only_settled_crew_the_newest_first() {
    let state = state();
    let rows = done_rows(&state, "b", None, Utc::now());
    let ids: Vec<&str> = rows.iter().map(|row| row.chat_id.as_str()).collect();
    assert_eq!(ids, ["77aa0000-new", "no-report", "0f3a91c2-old"]);
    assert!(rows.iter().all(|row| row.line.is_none()), "no listing yet");
    // Unread (asleep, away, not back yet): nothing is said of its report.
    assert_eq!(super::done::report_text(None, false), None);
    assert_eq!(
        super::done::report_text(None, true),
        Some("No report kept")
    );
    assert_eq!(super::done::report_text(Some("Fixed."), false), Some("Fixed."));
}

/// H13: a conversation's crew is the bug's crew, settled too, and a
/// conversation of another bug's stays out.
#[test]
fn done_lists_the_settled_crew_of_the_bug_s_conversations() {
    let mut state = state();
    let chat = |id: &str, parent: Option<&str>, archived: bool, minutes: i64| {
        serde_json::from_value::<halterio_proto::Chat>(serde_json::json!({
            "id": id, "title": id, "deviceId": "local", "archived": archived,
            "parentChatId": parent, "createdAt": Utc::now() - ChronoDuration::days(1),
            "lastMessageAt": Utc::now() - ChronoDuration::minutes(minutes),
        }))
        .unwrap()
    };
    state.chats.extend([
        chat("t1", None, false, 3),
        chat("t1-done", Some("t1"), true, 4),
        chat("t1-live", Some("t1"), false, 4),
        chat("t2", None, true, 50),
        chat("t2-done", Some("t2"), true, 60),
        chat("y", None, false, 3),
        chat("y-done", Some("y"), true, 4),
    ]);
    let thread = |id: &str, bug: &str| halterio_proto::hive::HiveThread {
        session_id: id.into(),
        bug_id: bug.into(),
        created_at: Utc::now() - ChronoDuration::hours(2),
    };
    state.sidebar_preferences.hive_threads =
        vec![thread("t1", "b"), thread("t2", "b"), thread("y", "a")];
    let rows = done_rows(&state, "b", None, Utc::now());
    let ids: Vec<&str> = rows.iter().map(|row| row.chat_id.as_str()).collect();
    assert_eq!(
        ids,
        ["t1-done", "77aa0000-new", "no-report", "t2-done", "0f3a91c2-old"]
    );
}

#[test]
fn a_row_reads_its_line_and_pull_request_from_its_report() {
    let mut state = state();
    let listing = home(&[
        (
            "reports/old-fix-0f3a91c2.md",
            "# Old fix\n\nIts result: done\nTotals round half up.\nPull request: https://github.com/acme/app/pull/412\n",
            1,
        ),
        (
            "reports/new-77aa0000.md",
            "# New\n\nIts last reply:\nI fixed it.\n",
            2,
        ),
        ("NOTES.md", "# Notes\n", 3),
    ]);
    let rows = done_rows(&state, "b", Some(&listing), Utc::now());
    let row = |id: &str| rows.iter().find(|row| row.chat_id == id).unwrap().clone();
    assert_eq!(
        row("0f3a91c2-old").line.as_deref(),
        Some("Totals round half up.")
    );
    assert_eq!(
        row("0f3a91c2-old").pull_request,
        Some(("https://github.com/acme/app/pull/412".into(), "#412".into()))
    );
    assert_eq!(row("77aa0000-new").line.as_deref(), Some("I fixed it."));
    assert_eq!(row("77aa0000-new").pull_request, None);
    assert_eq!(row("no-report").line, None);

    // The session's own pull request, with its state, wins over the report.
    state.sidebar_preferences.pull_requests = vec![
        serde_json::from_value(serde_json::json!({
            "sessionId": "0f3a91c2-old", "url": "https://github.com/acme/app/pull/415",
            "source": "agent", "linkedAtMs": 1,
            "summary": {
                "provider": "github", "number": 415, "title": "Fix", "state": "merged",
                "url": "https://github.com/acme/app/pull/415", "baseRef": "main", "headRef": "fix",
            },
        }))
        .unwrap(),
    ];
    let rows = done_rows(&state, "b", Some(&listing), Utc::now());
    let old = rows
        .iter()
        .find(|row| row.chat_id == "0f3a91c2-old")
        .unwrap();
    assert_eq!(
        old.pull_request,
        Some((
            "https://github.com/acme/app/pull/415".into(),
            "#415 · merged".into()
        ))
    );
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
}

const ROWS: [&str; 7] = [
    "hive-overview-done-done-0",
    "hive-overview-done-done-1",
    "hive-overview-done-done-2",
    "hive-overview-done-done-3",
    "hive-overview-done-done-4",
    "hive-overview-done-done-5",
    "hive-overview-done-done-6",
];

/// How many of the first `n` settled rows are drawn.
fn drawn(cx: &mut VisualTestContext, n: usize) -> usize {
    redraw(cx);
    ROWS[..n]
        .iter()
        .filter(|selector| cx.debug_bounds(selector).is_some())
        .count()
}

#[gpui::test]
fn five_settled_crew_show_then_all_and_a_row_opens_beside_the_bug(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell.state.update(cx, |state, _| settle(state, 7));
        shell.fixture_hive_overview("b".into(), home(&[]), None, cx);
    });
    settled(&shell, cx);
    settled(&shell, cx);
    assert_eq!(drawn(cx, 7), 5);
    redraw(cx);
    let more = cx.debug_bounds("hive-overview-done-more").unwrap().center();
    cx.simulate_click(more, gpui::Modifiers::default());
    settled(&shell, cx);
    assert_eq!(drawn(cx, 7), 7);

    redraw(cx);
    let row = cx
        .debug_bounds("hive-overview-done-done-6")
        .unwrap()
        .center();
    cx.simulate_click(row, gpui::Modifiers::default());
    settled(&shell, cx);
    let opened = shell.read_with(cx, |shell, cx| {
        shell.right_tabs.get("b").is_some_and(|tabs| {
            tabs.iter().any(|tab| match tab {
                RightSurface::SideChat(id) => shell.side_chats.get(id).is_some_and(|side| {
                    side.state.read(cx).selected_chat.as_deref() == Some("done-6")
                }),
                _ => false,
            })
        })
    });
    assert!(opened, "the settled session opens beside the bug");
}

#[gpui::test]
fn nothing_settled_draws_no_block(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        shell.fixture_hive_overview("b".into(), home(&[]), None, cx);
    });
    settled(&shell, cx);
    settled(&shell, cx);
    redraw(cx);
    assert!(cx.debug_bounds("hive-overview").is_some());
    assert!(cx.debug_bounds("hive-overview-done-more").is_none());
    assert_eq!(drawn(cx, 1), 0);
}
