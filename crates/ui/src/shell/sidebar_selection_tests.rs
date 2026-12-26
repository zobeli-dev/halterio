//! Selecting sessions through real clicks on the sidebar (docs/design/inbox.md, T7).
use super::panel_interaction_tests::{change, settled, setup};
use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use halterio_engine::TITLE_ALREADY_RUNNING;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

/// The modifier the platform selects rows with.
pub(super) fn command() -> Modifiers {
    Modifiers::secondary_key()
}

fn shift() -> Modifiers {
    Modifiers::shift()
}

pub(super) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(super) fn fake_engine() -> (crate::state::EngineHandle, Receiver<String>, Sender<String>) {
    let (out, requests) = tokio::sync::mpsc::channel(16);
    let (replies, inbound) = tokio::sync::mpsc::channel(16);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    (engine, requests, replies)
}

/// Rows a–d in one list, newest first, with `a` open.
pub(super) fn seed(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
    engine: Option<crate::state::EngineHandle>,
) {
    change(shell, cx, |shell, _, cx| {
        shell.settings.sidebar_organization = SidebarOrganization::InOneList;
        shell.state.update(cx, |state, cx| {
            let now = Utc::now();
            state.workspace_scope = Some(WorkspaceScope::Local);
            state.chats = ["a", "b", "c", "d"]
                .into_iter()
                .enumerate()
                .map(|(age, id)| {
                    serde_json::from_value(json!({
                        "id": id, "title": format!("Title {id}"), "deviceId": "local",
                        "archived": false,
                        "createdAt": now - chrono::Duration::minutes(age as i64),
                    }))
                    .unwrap()
                })
                .collect();
            if let Some(engine) = engine {
                state.set_test_engine(engine);
            }
            cx.notify();
        });
    });
    settled(shell, cx);
}

/// A full redraw: a sidebar pane reused from its cache reports no row bounds.
fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
}

/// Where to click `id`, with any resort glide stopped: rows would otherwise
/// slide out from under the click.
fn row(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str) -> gpui::Point<Pixels> {
    change(shell, cx, |shell, _, _| shell.sidebar_resort.clear());
    redraw(cx);
    let selector: &'static str = Box::leak(format!("chat-{id}").into_boxed_str());
    cx.debug_bounds(selector).unwrap().center()
}

pub(super) fn click(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str, modifiers: Modifiers) {
    let at = row(shell, cx, id);
    cx.simulate_click(at, modifiers);
    settled(shell, cx);
}

pub(super) fn right_click(shell: &Entity<Shell>, cx: &mut VisualTestContext, id: &str) {
    let at = row(shell, cx, id);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    settled(shell, cx);
}

/// A menu's exit ends on the real clock, which these tests don't wait for, and
/// until then it stays mounted over the rows.
fn finish_menu_exit(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    change(shell, cx, |shell, _, _| {
        if shell.chat_menu.is_closing() {
            shell.chat_menu = Default::default();
        }
    });
}

pub(super) fn press(shell: &Entity<Shell>, cx: &mut VisualTestContext, selector: &'static str) {
    redraw(cx);
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_click(at, Modifiers::default());
    settled(shell, cx);
    finish_menu_exit(shell, cx);
}

pub(super) fn picked(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
    shell.read_with(cx, |shell, _| {
        ["a", "b", "c", "d"]
            .into_iter()
            .filter(|id| shell.sidebar_selection.contains(id))
            .map(String::from)
            .collect()
    })
}

fn open_session(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    shell.read_with(cx, |shell, cx| shell.state.read(cx).selected_chat.clone())
}

fn sent(requests: &mut Receiver<String>, method: &str) -> Vec<Value> {
    std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .filter(|request| request["method"] == method)
        .collect()
}

/// Answer `request` and let the shell take it in.
fn answer(
    runtime: &tokio::runtime::Runtime,
    replies: &Sender<String>,
    cx: &mut VisualTestContext,
    request: &Value,
    ok: Value,
) {
    let reply = json!({ "id": request["id"], "ok": ok }).to_string();
    runtime.block_on(async {
        replies.send(reply).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
}

/// Say yes to each Mutate as it comes: `mutate_each` waits for one before the
/// next. Returns their params.
pub(super) fn accept_mutates(
    runtime: &tokio::runtime::Runtime,
    requests: &mut Receiver<String>,
    replies: &Sender<String>,
    cx: &mut VisualTestContext,
) -> Vec<Value> {
    let mut params = Vec::new();
    loop {
        cx.run_until_parked();
        let batch = sent(requests, halterio_rpc::methods::MUTATE);
        if batch.is_empty() {
            return params;
        }
        for request in batch {
            params.push(request["params"].clone());
            answer(runtime, replies, cx, &request, json!({ "ok": true }));
        }
    }
}

pub(super) fn toasts(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| crate::toast::messages(cx))
        .iter()
        .map(ToString::to_string)
        .collect()
}

pub(super) fn ids(params: &[Value]) -> Vec<&str> {
    params
        .iter()
        .map(|params| params["chatId"].as_str().unwrap())
        .collect()
}

#[gpui::test]
fn command_click_selects_rows_without_opening_them(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    click(&shell, cx, "d", command());
    assert_eq!(picked(&shell, cx), ["b", "d"]);
    assert_eq!(open_session(&shell, cx).as_deref(), Some("a"));
    click(&shell, cx, "b", command());
    assert_eq!(picked(&shell, cx), ["d"]);
}

#[gpui::test]
fn shift_click_takes_the_range_from_the_open_session(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "c", shift());
    assert_eq!(picked(&shell, cx), ["a", "b", "c"]);
    assert_eq!(open_session(&shell, cx).as_deref(), Some("a"));
}

#[gpui::test]
fn a_plain_click_ends_the_selection_and_opens_the_row(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", Modifiers::default());
    assert!(picked(&shell, cx).is_empty());
    assert_eq!(open_session(&shell, cx).as_deref(), Some("c"));
}

#[gpui::test]
fn escape_ends_the_selection_before_it_interrupts_anything(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    change(&shell, cx, |shell, window, cx| {
        window.focus(&shell.shortcut_focus, cx);
    });
    cx.simulate_keystrokes("escape");
    settled(&shell, cx);
    assert!(picked(&shell, cx).is_empty());
}

#[gpui::test]
fn a_press_outside_the_sidebar_ends_the_selection_unless_a_menu_is_up(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    right_click(&shell, cx, "b");
    let outside = gpui::point(px(1400.0), px(500.0));
    cx.simulate_click(outside, Modifiers::default());
    settled(&shell, cx);
    assert_eq!(picked(&shell, cx), ["b", "c"], "that press closed the menu");
    finish_menu_exit(&shell, cx);
    cx.simulate_click(outside, Modifiers::default());
    settled(&shell, cx);
    assert!(picked(&shell, cx).is_empty());
}

#[gpui::test]
fn a_right_click_off_the_selection_is_about_that_row_alone(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    right_click(&shell, cx, "d");
    assert!(picked(&shell, cx).is_empty());
    assert!(cx.debug_bounds("chat-menu-rename").is_some());
    assert!(cx.debug_bounds("chat-menu-bulk-settle").is_none());
}

#[gpui::test]
fn one_selected_row_keeps_the_whole_session_menu(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    right_click(&shell, cx, "b");
    assert!(cx.debug_bounds("chat-menu-rename").is_some());
}

#[gpui::test]
fn a_settled_row_opens_instead_of_joining_the_selection(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    change(&shell, cx, |shell, _, cx| {
        shell.settings.sidebar_show_archived = true;
        shell.archived_open = true;
        shell.state.update(cx, |state, cx| {
            state.chats[3].archived = true;
            cx.notify();
        });
    });
    settled(&shell, cx);
    click(&shell, cx, "b", command());
    click(&shell, cx, "d", command());
    assert!(picked(&shell, cx).is_empty());
    assert_eq!(open_session(&shell, cx).as_deref(), Some("d"));
}

#[gpui::test]
fn a_row_that_leaves_the_sidebar_leaves_the_selection(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.chats[1].archived = true;
            cx.notify();
        });
    });
    settled(&shell, cx);
    assert_eq!(picked(&shell, cx), ["c"]);
}

#[gpui::test]
fn a_range_skips_rows_inside_a_collapsed_group(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    change(&shell, cx, |shell, _, cx| {
        shell.settings.sidebar_organization = SidebarOrganization::ByDevice;
        shell.state.update(cx, |state, cx| {
            state.chats[1].device_id = "other".into();
            state.chats[2].device_id = "other".into();
            cx.notify();
        });
        let collapsed = shell.sidebar_group_collapse_key("other");
        shell.sidebar_collapsed_groups.insert(collapsed);
    });
    settled(&shell, cx);
    click(&shell, cx, "d", shift());
    assert_eq!(picked(&shell, cx), ["a", "d"]);
}

#[gpui::test]
fn settle_acts_on_every_selected_session_and_undoes_as_one(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, Some(engine));
    click(&shell, cx, "c", command());
    click(&shell, cx, "b", command());
    right_click(&shell, cx, "c");
    let menu = shell.read_with(cx, |shell, _| {
        shell.chat_menu.as_open().unwrap().bulk.clone()
    });
    assert_eq!(
        menu,
        ["b", "c"],
        "top row first, whatever the clicks' order"
    );
    press(&shell, cx, "chat-menu-bulk-settle");
    assert!(picked(&shell, cx).is_empty());
    let settled_ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ids(&settled_ops), ["b", "c"]);
    assert!(settled_ops.iter().all(|op| op["archived"] == true));
    assert_eq!(toasts(cx), ["2 sessions settled"]);

    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.chats[1].archived = true;
            state.chats[2].archived = true;
        });
        shell.undo_newest(cx);
    });
    let reopened = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ids(&reopened), ["b", "c"]);
    assert!(reopened.iter().all(|op| op["archived"] == false));
    assert!(toasts(cx).contains(&"2 sessions reopened".to_owned()));
}

#[gpui::test]
fn snooze_goes_through_its_page_and_undoes_each_previous_snooze(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, Some(engine));
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    right_click(&shell, cx, "b");
    press(&shell, cx, "chat-menu-bulk-snooze");
    assert!(cx.debug_bounds("chat-menu-snooze-0").is_some());
    assert_eq!(picked(&shell, cx), ["b", "c"], "the page is still choosing");
    press(&shell, cx, "chat-menu-snooze-0");
    let snoozes = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ids(&snoozes), ["b", "c"]);
    assert!(snoozes.iter().all(|op| op["op"] == "setChatSnooze"));
    assert_eq!(snoozes[0]["until"], snoozes[1]["until"]);
    assert!(toasts(cx)[0].starts_with("2 sessions snoozed until "));
}

#[gpui::test]
fn every_snoozed_row_selected_offers_to_wake_them(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, Some(engine));
    change(&shell, cx, |shell, _, cx| {
        shell.snoozed_open = true;
        shell.state.update(cx, |state, cx| {
            let until_ms = (Utc::now() + chrono::Duration::hours(1)).timestamp_millis();
            state.sidebar_preferences.snoozes = ["b", "c"]
                .map(|id| halterio_proto::snooze::SidebarSnooze {
                    session_id: id.into(),
                    until_ms,
                })
                .to_vec();
            cx.notify();
        });
    });
    settled(&shell, cx);
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    right_click(&shell, cx, "b");
    press(&shell, cx, "chat-menu-bulk-snooze");
    let wakes = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ids(&wakes), ["b", "c"]);
    assert!(wakes.iter().all(|op| op["until"].is_null()));
}

#[gpui::test]
fn pin_keeps_the_rows_order_and_undo_puts_them_back(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    let pins = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| shell.active_sidebar_pins(cx))
    };
    change(&shell, cx, |shell, _, cx| {
        shell.set_chat_pinned("d".into(), true, cx)
    });
    settled(&shell, cx);
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    right_click(&shell, cx, "b");
    press(&shell, cx, "chat-menu-bulk-pin");
    assert_eq!(pins(&shell, cx), ["d", "b", "c"]);
    assert_eq!(toasts(cx), ["2 sessions pinned"]);
    change(&shell, cx, |shell, _, cx| shell.undo_newest(cx));
    settled(&shell, cx);
    assert_eq!(pins(&shell, cx), ["d"]);

    // All pinned, so the row unpins, and undoing restores the order.
    change(&shell, cx, |shell, _, cx| {
        shell.set_chat_pinned("b".into(), true, cx);
        shell.set_chat_pinned("c".into(), true, cx);
    });
    settled(&shell, cx);
    click(&shell, cx, "d", command());
    click(&shell, cx, "b", command());
    right_click(&shell, cx, "b");
    press(&shell, cx, "chat-menu-bulk-pin");
    assert_eq!(pins(&shell, cx), ["c"]);
    change(&shell, cx, |shell, _, cx| shell.undo_newest(cx));
    settled(&shell, cx);
    assert_eq!(pins(&shell, cx), ["d", "b", "c"]);
}

#[gpui::test]
fn undoing_a_pin_returns_the_session_to_its_section(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    change(&shell, cx, |shell, _, cx| {
        assert!(shell.change_sidebar_section(
            halterio_proto::SidebarSectionChange::Create {
                id: "focus".into(),
                name: "Focus".into(),
            },
            cx,
        ));
        shell.assign_sidebar_section("b", Some("focus"), cx);
        shell.pin_chats(vec!["b".into(), "c".into()], true, cx);
    });
    settled(&shell, cx);
    let in_section = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            shell.active_sidebar_sections(cx)[0].session_ids.clone()
        })
    };
    assert!(in_section(&shell, cx).is_empty());
    change(&shell, cx, |shell, _, cx| shell.undo_newest(cx));
    settled(&shell, cx);
    assert_eq!(in_section(&shell, cx), ["b"]);
    assert!(shell.read_with(cx, |shell, cx| shell.active_sidebar_pins(cx).is_empty()));
}

#[gpui::test]
fn regenerate_runs_three_at_a_time_under_one_toast(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, Some(engine));
    for id in ["a", "b", "c", "d"] {
        click(&shell, cx, id, command());
    }
    right_click(&shell, cx, "a");
    press(&shell, cx, "chat-menu-bulk-regenerate");
    let method = halterio_rpc::methods::REGENERATE_CHAT_TITLE;
    let first = sent(&mut requests, method);
    assert_eq!(first.len(), 3, "the fourth waits for a slot");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.regenerating_titles.len()),
        4
    );

    let reply =
        |id: &str| json!({ "title": format!("New {id}"), "previous": format!("Title {id}") });
    answer(&runtime, &replies, cx, &first[0], reply("a"));
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.regenerating_titles.len()),
        3
    );
    assert!(toasts(cx).is_empty(), "one toast, after the last reply");
    let last = sent(&mut requests, method);
    assert_eq!(last.len(), 1);
    answer(&runtime, &replies, cx, &first[1], reply("b"));
    // `c` has its automatic title on the way, which is no failure.
    let already = json!({ "id": first[2]["id"], "err": TITLE_ALREADY_RUNNING }).to_string();
    runtime.block_on(async {
        replies.send(already).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
    answer(&runtime, &replies, cx, &last[0], reply("d"));
    assert_eq!(toasts(cx), ["3 titles regenerated"]);

    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            for chat in &mut state.chats {
                chat.title = Some(format!("New {}", chat.id));
            }
        });
        shell.undo_newest(cx);
    });
    let undone = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(undone.len(), 3);
    assert!(undone.iter().all(|op| op["op"] == "renameChat"));
    assert!(toasts(cx).contains(&"3 titles put back".to_owned()));
}

#[gpui::test]
fn the_settle_shortcut_takes_the_selection_over_the_open_session(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (engine, mut requests, replies) = fake_engine();
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, Some(engine));
    click(&shell, cx, "b", command());
    click(&shell, cx, "c", command());
    change(&shell, cx, |shell, _, cx| shell.archive_selected_chat(cx));
    let settled_ops = accept_mutates(&runtime, &mut requests, &replies, cx);
    assert_eq!(ids(&settled_ops), ["b", "c"]);
}
