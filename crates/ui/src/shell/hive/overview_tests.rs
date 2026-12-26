//! The Overview's crew rows and file view, driven with real clicks.

use super::crew_menu::{CrewAction, crew_actions};
use super::overview::HomeFileKind::{Own, Playbook, Report};
use super::overview::card_note;
use super::tests::{seed, set_status};
use super::*;
use crate::shell::panel_interaction_tests::{change, settled, setup};
use crate::shell::sidebar_selection_tests::{accept_mutates, fake_engine, press, runtime, toasts};
use gpui::{Modifiers, TestAppContext, VisualTestContext};

#[test]
fn stop_is_offered_only_while_a_crew_session_runs_or_waits() {
    use CrewAction::*;
    for status in [
        ChatIndicator::Idle,
        ChatIndicator::Completed,
        ChatIndicator::Errored,
    ] {
        assert_eq!(
            crew_actions(status),
            [OpenBeside, OpenAlone, Message, Release, Settle],
            "{status:?}"
        );
    }
    for status in [ChatIndicator::Working, ChatIndicator::AwaitingInput] {
        assert_eq!(
            crew_actions(status),
            [OpenBeside, OpenAlone, Message, Stop, Release, Settle],
            "{status:?}"
        );
    }
}

#[test]
fn a_card_says_when_its_file_was_written() {
    let now = Utc::now();
    let ago = |minutes: i64| (now - chrono::Duration::minutes(minutes)).timestamp_millis();
    assert_eq!(card_note(Report, ago(30), now), "report · 30m");
    assert_eq!(card_note(Own, ago(240), now), "4h");
    assert_eq!(card_note(Report, 0, now), "report");
    assert_eq!(card_note(Own, 0, now), "");
    assert_eq!(card_note(Playbook, ago(240), now), "playbook · 4h");
    assert_eq!(card_note(Playbook, 0, now), "playbook");
}

/// H17: a playbook's card is called by its name.
#[test]
fn a_playbook_card_is_called_by_its_name() {
    use super::overview::file_label;
    assert_eq!(file_label("playbooks/release/SKILL.md"), ("release".into(), Playbook));
    // Not a playbook's file: shown as named.
    for name in ["playbooks/Release/SKILL.md", "playbooks/x/other.md", "playbooks/a/b/SKILL.md"] {
        assert_eq!(file_label(name), (name.into(), Own), "{name}");
    }
}

fn listing() -> halterio_proto::hive::HomeFiles {
    let file = |name: &str, preview: &str| halterio_proto::hive::HomeFile {
        name: name.into(),
        bytes: preview.len() as u64,
        modified_ms: Utc::now().timestamp_millis() - 60_000,
        preview: preview.into(),
        tidied: None,
    };
    halterio_proto::hive::HomeFiles {
        home: "/data/hive/b".into(),
        files: vec![
            file("NOTES.md", NOTES),
            file("reports/fix-it.md", "# Fix it\n\nDone."),
        ],
    }
}

const NOTES: &str = "# Notes\n\n- **Cart** totals on the server\n- [Coupon](https://example.com)\n\n```rust\nfn main() {}\n```\n";

/// Bug `b` open with its Overview beside it, crew `b-1` and `b-2`, on an
/// engine that answers nothing until asked.
fn overview<'a>(
    cx: &'a mut TestAppContext,
    engine: Option<crate::state::EngineHandle>,
    open: Option<&str>,
) -> (tempfile::TempDir, Entity<Shell>, &'a mut VisualTestContext) {
    let (dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        seed(shell, cx);
        if let Some(engine) = engine {
            shell
                .state
                .update(cx, |state, _| state.set_test_engine(engine));
        }
        let open = open.map(|name| (name.to_owned(), NOTES.to_owned()));
        shell.fixture_hive_overview("b".into(), listing(), open, cx);
    });
    settled(&shell, cx);
    settled(&shell, cx);
    (dir, shell, cx)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
}

fn right_click(shell: &Entity<Shell>, cx: &mut VisualTestContext, selector: &'static str) {
    redraw(cx);
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    settled(shell, cx);
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    redraw(cx);
    cx.debug_bounds(selector).is_some()
}

/// The crew session open in a side chat tab beside the bug.
fn beside(shell: &Entity<Shell>, cx: &mut VisualTestContext, chat_id: &str) -> bool {
    shell.read_with(cx, |shell, cx| {
        shell.right_tabs.get("b").is_some_and(|tabs| {
            tabs.iter().any(|tab| match tab {
                RightSurface::SideChat(id) => shell.side_chats.get(id).is_some_and(|side| {
                    side.state.read(cx).selected_chat.as_deref() == Some(chat_id)
                }),
                _ => false,
            })
        })
    })
}

#[gpui::test]
fn a_crew_rows_menu_stops_only_what_runs(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, _requests, _replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, Some(engine), None);
    assert!(shown(cx, "hive-overview-crew-b-1"));

    right_click(&shell, cx, "hive-overview-crew-b-1");
    assert!(shown(cx, "hive-crew-menu-open"));
    assert!(shown(cx, "hive-crew-menu-settle"));
    assert!(!shown(cx, "hive-crew-menu-stop"), "b-1 isn’t running");
    change(&shell, cx, |shell, _, cx| {
        shell.close_hive_overlay(cx);
        set_status(shell, "b-1", "working", cx);
    });
    settled(&shell, cx);

    right_click(&shell, cx, "hive-overview-crew-b-1");
    press(&shell, cx, "hive-crew-menu-stop");
    shell.read_with(cx, |shell, cx| {
        assert!(shell.hive.crew_menu.is_none());
        assert!(shell.composer.read(cx).is_interrupting("b-1"));
        assert!(!shell.composer.read(cx).is_interrupting("b-2"));
    });
}

#[gpui::test]
fn the_rows_dots_open_the_menu_and_message_puts_the_keyboard_in_its_composer(
    cx: &mut TestAppContext,
) {
    let (_dir, shell, cx) = overview(cx, None, None);
    redraw(cx);
    // The "…" shows while the pointer is on the row.
    let row = cx.debug_bounds("hive-overview-crew-b-2").unwrap().center();
    cx.simulate_mouse_move(row, None, Modifiers::default());
    settled(&shell, cx);
    press(&shell, cx, "hive-overview-crew-more-b-2");
    assert!(
        shell.read_with(cx, |shell, _| {
            shell
                .hive
                .crew_menu
                .as_ref()
                .map(|menu| menu.chat_id.clone())
        }) == Some("b-2".into())
    );

    press(&shell, cx, "hive-crew-menu-message");
    assert!(beside(&shell, cx, "b-2"));
    let focused = cx.update(|window, cx| {
        let shell = shell.read(cx);
        shell
            .crew_composer("b-2", cx)
            .is_some_and(|composer| composer.focus_handle(cx).is_focused(window))
    });
    assert!(focused, "the keyboard is in b-2’s composer");
    shell.read_with(cx, |shell, cx| {
        assert_eq!(
            shell.state.read(cx).selected_chat.as_deref(),
            Some("b"),
            "the bug stays open"
        );
    });

    // "Open as its own session" opens it in place of the bug.
    change(&shell, cx, |shell, _, cx| shell.open_hive_overview(cx));
    settled(&shell, cx);
    right_click(&shell, cx, "hive-overview-crew-b-1");
    press(&shell, cx, "hive-crew-menu-open-alone");
    shell.read_with(cx, |shell, cx| {
        assert_eq!(shell.state.read(cx).selected_chat.as_deref(), Some("b-1"));
    });
}

#[gpui::test]
fn settling_a_crew_session_goes_through_the_sidebars_settle(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = overview(cx, Some(engine), None);
    right_click(&shell, cx, "hive-overview-crew-b-2");
    press(&shell, cx, "hive-crew-menu-settle");
    let ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    let ops: Vec<_> = ops
        .iter()
        .filter(|op| op["op"] == "setChatArchived")
        .collect();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0]["chatId"], "b-2");
    assert_eq!(ops[0]["archived"], true);
    // The toast with its undo, as the sidebar's settle shows.
    assert_eq!(toasts(cx), ["Session settled"]);
}

#[gpui::test]
fn a_file_is_drawn_as_markdown_with_the_way_back(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = overview(cx, None, Some("NOTES.md"));
    assert!(shown(cx, "hive-overview-file-markdown"));
    press(&shell, cx, "hive-overview-back");
    assert!(!shown(cx, "hive-overview-file-markdown"));
    assert!(shown(cx, "hive-file-NOTES.md"));
}

#[gpui::test]
fn the_folder_opens_only_for_a_bug_on_this_computer(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = overview(cx, None, None);
    assert!(shown(cx, "hive-overview-folder"));
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            let bug = state.chats.iter_mut().find(|chat| chat.id == "b").unwrap();
            bug.device_id = "remote".into();
        });
    });
    settled(&shell, cx);
    assert!(!shown(cx, "hive-overview-folder"));
}

#[gpui::test]
fn the_first_card_says_where_the_bug_lives(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = overview(cx, None, None);
    assert!(shown(cx, "hive-overview-host"));
    let text = shell.read_with(cx, |shell, cx| {
        let state = shell.state.read(cx);
        let bug = state.chats.iter().find(|chat| chat.id == "b").unwrap();
        let crew = crate::shell::session_lanes::child_chat_rows(state, "b", Utc::now());
        super::host_line::host_line(state, bug, &crew)
    });
    assert_eq!(text, "Lives on this computer · crew there too");
}
