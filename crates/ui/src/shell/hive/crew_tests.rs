//! H4: moving a session into a bug's crew and out again (`crew.rs`).

use super::tests::{SidebarHost, boot, bug_row, seed, set_status, shell};
use super::*;
use gpui::TestAppContext;

fn choices(shell: &Shell, id: &str, cx: &App) -> Vec<String> {
    shell
        .crew_choices(id, cx)
        .into_iter()
        .map(|choice| choice.chat_id)
        .collect()
}

fn set_parent(shell: &Shell, id: &str, parent: Option<&str>, cx: &mut Context<Shell>) {
    shell.state.update(cx, |state, _| {
        let chat = state.chats.iter_mut().find(|chat| chat.id == id).unwrap();
        chat.parent_chat_id = parent.map(str::to_owned);
    });
}

#[gpui::test]
fn a_session_menu_offers_the_bugs_it_could_join(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive =
                    vec![bug_row("c", Species::Ant, 9), bug_row("b", Species::Bee, 0)];
            });
            // The oldest bug first, with its name and face.
            assert_eq!(choices(shell, "a", cx), ["c", "b"]);
            let first = &shell.crew_choices("a", cx)[0];
            assert_eq!((first.name.as_ref(), first.face.species), ("c", Species::Ant));
            // Only a top-level session that isn’t a bug can join.
            assert!(choices(shell, "b", cx).is_empty(), "a bug");
            assert!(choices(shell, "b-1", cx).is_empty(), "a side chat");
            shell.state.update(cx, |state, _| {
                state
                    .chats
                    .iter_mut()
                    .find(|c| c.id == "a")
                    .unwrap()
                    .archived = true;
            });
            assert!(choices(shell, "a", cx).is_empty(), "settled");
            // No bug, no row.
            shell
                .state
                .update(cx, |state, _| state.sidebar_preferences.hive.clear());
            assert!(choices(shell, "c", cx).is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn an_adopted_session_joins_the_crew_and_a_released_one_comes_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            assert_eq!(shell.sidebar_list_order(cx), ["a", "c"]);
            assert_eq!(shell.crew_lead_of("b-1", cx).as_deref(), Some("b"));
            assert_eq!(shell.crew_lead_of("a", cx), None);

            // The engine set its parent: it leaves the list for the crew,
            // and its need rolls up to the bug.
            set_parent(shell, "a", Some("b"), cx);
            set_status(shell, "a", "awaitingInput", cx);
            assert_eq!(shell.sidebar_list_order(cx), ["c"]);
            let rows = shell.hive_rows(cx);
            assert_eq!(rows[0].crew[0].chat_id, "a");
            assert_eq!(rows[0].status, ChatIndicator::AwaitingInput);
            assert_eq!(shell.crew_lead_of("a", cx).as_deref(), Some("b"));

            // Released: back in the Sessions list, out of the crew.
            set_parent(shell, "a", None, cx);
            assert_eq!(shell.sidebar_list_order(cx), ["a", "c"]);
            assert!(
                shell.hive_rows(cx)[0]
                    .crew
                    .iter()
                    .all(|row| row.chat_id != "a")
            );
        })
        .unwrap();
}

#[gpui::test]
fn a_side_chat_of_a_plain_session_is_no_crew(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            // A side chat of a session that isn't a bug isn't crew.
            set_parent(shell, "c", Some("a"), cx);
            assert_eq!(shell.crew_lead_of("c", cx), None);
            // Taken out of the Hive, its side chats are no crew either.
            shell
                .state
                .update(cx, |state, _| state.sidebar_preferences.hive.clear());
            assert_eq!(shell.crew_lead_of("b-1", cx), None);
        })
        .unwrap();
}

#[gpui::test]
fn a_session_row_dropped_on_a_bug_joins_its_crew(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        halterio_editor::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        );
    });
    let data_dir = dir.path().to_path_buf();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        SidebarHost(cx.new(|cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(state, boot(data_dir), cx);
            seed(&mut shell, cx);
            shell
        }))
    });
    let shell = host.read_with(cx, |host, _| host.0.clone());
    cx.run_until_parked();

    let from = cx.debug_bounds("session-slot-a").unwrap().center();
    let to = cx.debug_bounds("hive-bug-b").unwrap().center();
    cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::default());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), gpui::Modifiers::default());
    cx.update(|window, cx| {
        assert!(cx.has_active_drag(), "a session row drags");
        window.draw(cx).clear();
    });
    cx.simulate_mouse_move(to, Some(MouseButton::Left), gpui::Modifiers::default());
    cx.update(|window, cx| window.draw(cx).clear());
    cx.simulate_mouse_up(to, MouseButton::Left, gpui::Modifiers::default());
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| {
        assert_eq!(
            shell.hive.crew_requests,
            [serde_json::json!({ "op": "adoptIntoCrew", "chatId": "a", "bugChatId": "b" })]
        );
        assert!(
            shell.sidebar_session_transfer.is_none(),
            "the row isn't sent back"
        );
    });
}

#[gpui::test]
fn the_menus_ask_the_engine_to_move_and_release(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, window, cx| {
            shell.fixture_open_hive_move("a".into(), cx);
            assert!(matches!(
                shell.chat_menu.get().map(|menu| menu.page),
                Some(ChatMenuPage::Hive)
            ));
            shell.adopt_into_crew("a".into(), "b".into(), cx);
            // A crew row's menu, in the sidebar or the Overview.
            shell.open_crew_menu("b-1".into(), gpui::point(px(10.0), px(10.0)), cx);
            shell.run_crew_action("b-1", super::crew_menu::CrewAction::Release, window, cx);
            assert!(shell.hive.crew_menu.is_none());
            assert_eq!(
                shell.hive.crew_requests,
                [
                    serde_json::json!({ "op": "adoptIntoCrew", "chatId": "a", "bugChatId": "b" }),
                    serde_json::json!({ "op": "releaseFromCrew", "chatId": "b-1" }),
                ]
            );
        })
        .unwrap();
}
