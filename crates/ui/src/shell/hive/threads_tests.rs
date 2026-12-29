//! H13: a bug's other conversations in the sidebar, its rollup and crew,
//! its Overview's needs, and "New conversation".

use super::tests::{seed, set_status, shell};
use super::*;
use chrono::Duration as ChronoDuration;
use gpui::TestAppContext;

/// The seed's bug "b" with conversations "t1".."t4" (oldest first), "t1"
/// with a crew session "t1-c"; and "x", a conversation of a session that
/// isn't a bug.
fn with_threads(shell: &mut Shell, cx: &mut Context<Shell>) {
    seed(shell, cx);
    shell.state.update(cx, |state, _| {
        let chat = |id: &str, parent: Option<&str>, minutes: i64| -> halterio_proto::Chat {
            serde_json::from_value(serde_json::json!({
                "id": id, "title": format!("Thread {id}"), "deviceId": "local", "spaceId": "web",
                "archived": false, "parentChatId": parent,
                "createdAt": Utc::now() - ChronoDuration::minutes(minutes),
            }))
            .unwrap()
        };
        for (id, parent) in [
            ("t1", None),
            ("t2", None),
            ("t3", None),
            ("t4", None),
            ("t1-c", Some("t1")),
            ("x", None),
        ] {
            state.chats.push(chat(id, parent, 10));
        }
        let thread = |id: &str, bug: &str, minutes: i64| halterio_proto::hive::HiveThread {
            session_id: id.into(),
            bug_id: bug.into(),
            created_at: Utc::now() - ChronoDuration::minutes(minutes),
        };
        state.sidebar_preferences.hive_threads = vec![
            thread("t1", "b", 40),
            thread("t2", "b", 30),
            thread("t3", "b", 20),
            thread("t4", "b", 10),
            thread("x", "a", 5),
        ];
    });
}

#[gpui::test]
fn a_bug_s_conversations_sit_under_it_and_leave_the_sessions_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            with_threads(shell, cx);
            let ids = shell.hive_ids(cx);
            for id in ["b", "t1", "t2", "t3", "t4"] {
                assert!(ids.contains(id), "{id}");
            }
            assert!(!ids.contains("x"), "a conversation of a session that isn't a bug");
            assert!(!ids.contains("t1-c"));
            let order = shell.sidebar_list_order(cx);
            assert!(order.contains(&"x".to_owned()) && !order.contains(&"t1".to_owned()), "{order:?}");

            let row = shell.hive_rows(cx).remove(0);
            let threads: Vec<&str> = row.threads.iter().map(|t| t.chat_id.as_str()).collect();
            assert_eq!(threads, ["t1", "t2", "t3"], "the oldest first, three of them");
            assert_eq!(row.threads[0].title.as_ref(), "Thread t1");
            let crew: Vec<&str> = row.crew.iter().map(|c| c.chat_id.as_str()).collect();
            assert_eq!(crew.len(), 3);
            assert!(crew.contains(&"t1-c"), "a conversation's crew is the bug's");
            assert_eq!(row.more, 1, "the fourth conversation");
            // The keyboard reaches them as drawn: the bug, then its three.
            let order = shell.sidebar_visible_order(cx);
            let at = order.iter().position(|id| id == "b").unwrap();
            assert_eq!(order[at..at + 4], ["b", "t1", "t2", "t3"], "{order:?}");
            assert!(!order.contains(&"t4".to_owned()), "not drawn, not reached");
            // Four conversations and three crew sessions.
            assert_eq!(row.line, BugLine { attention: None, quiet: Some("7 in the crew".into()) });

            // One waits on an answer: the bug's row says so.
            set_status(shell, "t2", "awaitingInput", cx);
            let row = shell.hive_rows(cx).remove(0);
            assert_eq!(row.status, ChatIndicator::AwaitingInput);
            assert_eq!(row.line.attention.as_deref(), Some("1 needs you"));
            assert_eq!(row.threads[1].status, ChatIndicator::AwaitingInput);

            // Settled: it leaves the row; its bug out of the Hive: they are
            // sessions again.
            shell.state.update(cx, |state, _| {
                state.chats.iter_mut().find(|c| c.id == "t4").unwrap().archived = true;
            });
            assert_eq!(shell.hive_rows(cx)[0].more, 0);
            shell
                .state
                .update(cx, |state, _| state.sidebar_preferences.hive.clear());
            assert!(shell.sidebar_list_order(cx).contains(&"t1".to_owned()));
        })
        .unwrap();
}

/// A bug without a row (settled, snoozed) or deleted: its live
/// conversations are listed with the sessions, not hidden under nothing.
#[gpui::test]
fn a_settled_or_deleted_bug_s_conversations_stay_in_the_sessions_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            with_threads(shell, cx);
            shell.state.update(cx, |state, _| {
                state.chats.iter_mut().find(|c| c.id == "b").unwrap().archived = true;
            });
            assert!(shell.hive_rows(cx).iter().all(|row| row.chat_id != "b"));
            let ids = shell.hive_ids(cx);
            assert!(!ids.contains("t1"), "{ids:?}");
            let order = shell.sidebar_list_order(cx);
            assert!(order.contains(&"t1".to_owned()), "{order:?}");
            // Still its conversation: it can't join a crew meanwhile.
            assert!(threads::is_thread(shell.state.read(cx), "t1"));

            // Deleted: a plain session, which may join a crew or become a bug.
            shell
                .state
                .update(cx, |state, _| state.chats.retain(|c| c.id != "b"));
            let state = shell.state.read(cx);
            assert!(!threads::is_thread(state, "t1"));
            assert_eq!(threads::thread_bug(state, "t1"), None);
            assert!(!shell.hive_ids(cx).contains("t1"));
            assert!(shell.sidebar_list_order(cx).contains(&"t1".to_owned()));
            shell
                .state
                .update(cx, |state, _| state.selected_chat = Some("t1".into()));
            assert_eq!(shell.hive_candidate(cx).as_deref(), Some("t1"));
        })
        .unwrap();
}

#[gpui::test]
fn a_conversation_can_t_join_a_crew_or_become_a_bug(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            with_threads(shell, cx);
            assert!(shell.crew_choices("t1", cx).is_empty());
            assert!(!shell.crew_choices("c", cx).is_empty(), "a plain session can");
            shell
                .state
                .update(cx, |state, _| state.selected_chat = Some("t1".into()));
            assert_eq!(shell.hive_candidate(cx), None);
            // Its crew session is released through the bug.
            assert_eq!(shell.crew_lead_of("t1-c", cx).as_deref(), Some("b"));
            assert_eq!(
                crew_menu::thread_actions(ChatIndicator::Working),
                [
                    crew_menu::CrewAction::Open,
                    crew_menu::CrewAction::Stop,
                    crew_menu::CrewAction::Settle
                ]
            );
        })
        .unwrap();
}

#[gpui::test]
fn a_line_a_conversation_listed_opens_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    window
        .update(cx, |shell, _, cx| {
            with_threads(shell, cx);
            shell.state.update(cx, |state, _| {
                state.sidebar_preferences.hive_needs = vec![halterio_proto::hive::HiveNeeds {
                    session_id: "b".into(),
                    items: vec!["Pick a provider".into(), "Approve the 0.9 notes".into()],
                    updated_at: Utc::now(),
                    from: vec!["b".into(), "t2".into()],
                    snoozed: Vec::new(),
                }];
            });
            let state = shell.state.read(cx);
            assert_eq!(threads::needs_from(state, "b"), [None, Some("t2".to_owned())]);
            assert_eq!(threads::crew_conversation(state, "t1-c").as_deref(), Some("Thread t1"));
            assert_eq!(threads::crew_conversation(state, "b-1"), None);
            // Both lines count on the bug's row.
            let row = shell.hive_rows(cx).remove(0);
            assert_eq!(row.line.attention.as_deref(), Some("2 need you"));
        })
        .unwrap();
}

#[gpui::test]
fn new_conversation_is_offered_where_the_host_keeps_them(cx: &mut TestAppContext) {
    // RpcClient::new spawns its reader on tokio. Current-thread, so nothing
    // wakes the test scheduler from a tokio worker: a multi-thread runtime
    // let the second engine's closed reply channel fail the pending
    // createChat from another thread, a flake on CI.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let window = shell(cx, &dir);
    let (out, mut server_in) = tokio::sync::mpsc::channel::<String>(16);
    let (_server_out, inbound) = tokio::sync::mpsc::channel::<String>(16);
    window
        .update(cx, |shell, _, cx| {
            with_threads(shell, cx);
            shell.state.update(cx, |state, _| {
                state.set_test_engine(
                    crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
                        out.clone(),
                        inbound,
                    ))
                    .with_test_engine_info(|info| {
                        info.device_id = "local".into();
                        info.capabilities = vec![halterio_proto::capabilities::HIVE_V1.into()];
                    }),
                );
            });
            assert!(!threads::can_start(shell.state.read(cx), "b"), "an engine before H13");
            let (out2, inbound2) = (out.clone(), tokio::sync::mpsc::channel::<String>(16).1);
            shell.state.update(cx, |state, _| {
                state.set_test_engine(
                    crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
                        out2, inbound2,
                    ))
                    .with_test_engine_info(|info| {
                        info.device_id = "local".into();
                        info.capabilities = vec![
                            halterio_proto::capabilities::HIVE_V1.into(),
                            halterio_proto::capabilities::HIVE_THREADS_V1.into(),
                        ];
                    }),
                );
            });
            assert!(threads::can_start(shell.state.read(cx), "b"));

            shell.run_hive_action(HiveAction::NewConversation("b".into()), cx);
            let sent = &shell.hive.thread_requests;
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[0]["op"], "createChat");
            assert_eq!(sent[0]["spaceId"], "web", "in the bug's place");
            let id = sent[0]["chatId"].as_str().unwrap().to_owned();
            assert_eq!(
                sent[1],
                serde_json::json!({
                    "op": "setHiveThread", "chatId": id, "bugChatId": "b",
                    "targetDeviceId": "local",
                })
            );
            // Until the engine answers, a second click makes nothing.
            shell.run_hive_action(HiveAction::NewConversation("b".into()), cx);
            assert_eq!(shell.hive.thread_requests.len(), 2);
        })
        .unwrap();
    cx.run_until_parked();
    let first: serde_json::Value = serde_json::from_str(&server_in.try_recv().unwrap()).unwrap();
    assert_eq!(first["params"]["op"], "createChat", "{first}");
}
