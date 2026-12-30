//! Cloud desktop and Cloud browser in the side pane, through the shell and a
//! scripted engine (docs/design/cloud-computer.md, "Watching the screen").
use super::panel_interaction_tests::{change, settled as drawn, setup};
use super::*;
use crate::cloud_screen::Phase;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use halterio_proto::ScreenView;
use halterio_rpc::methods;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, Sender};

/// Draw, let what the frame started run, and draw what that changed.
fn settled(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    drawn(shell, cx);
    cx.run_until_parked();
    drawn(shell, cx);
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn fake_engine() -> (crate::state::EngineHandle, Receiver<String>, Sender<String>) {
    let (out, requests) = tokio::sync::mpsc::channel(64);
    let (replies, inbound) = tokio::sync::mpsc::channel(64);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    (engine, requests, replies)
}

/// Session `b` runs on the account's Cloud computer; `a` stays on this one.
fn seed(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
    engine: Option<crate::state::EngineHandle>,
) {
    change(shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.chats[1].device_id = "cloud".into();
            state.devices.push(
                serde_json::from_value(json!({
                    "id": "cloud", "name": "Cloud computer", "platform": "linux",
                    "lastSeenAt": Utc::now(),
                    "capabilities": [halterio_proto::capabilities::HOST_PREVIEWS_V1],
                }))
                .unwrap(),
            );
            state
                .cloud_computer_devices
                .insert("cloud".into(), "Cloud computer".into());
            if let Some(engine) = engine {
                state.set_test_engine(engine);
            }
            cx.notify();
        });
    });
    settled(shell, cx);
}

fn open_session(shell: &Entity<Shell>, cx: &mut VisualTestContext, chat: &str) {
    let chat = chat.to_owned();
    change(shell, cx, move |shell, _, cx| {
        let state = shell.state.clone();
        state.update(cx, |s, cx| s.select_chat(Some(chat), cx));
        shell.on_state_changed(&state, cx);
    });
    settled(shell, cx);
}

/// The surface tabs of the session on screen, by title.
fn tabs(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
    shell.read_with(cx, |shell, cx| {
        shell
            .right_surface_rows(cx)
            .into_iter()
            .map(|(_, title, _, _)| title.to_string())
            .collect()
    })
}

fn phase(shell: &Entity<Shell>, cx: &mut VisualTestContext, view: ScreenView) -> Option<Phase> {
    shell.read_with(cx, |shell, cx| {
        shell
            .cloud_screen_of("cloud", view)
            .map(|screen| screen.read(cx).phase().clone())
    })
}

/// Every request sent since the last look, and those for `method`.
fn sent(requests: &mut Receiver<String>, method: &str) -> (Vec<Value>, Vec<String>) {
    let all: Vec<Value> = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<Value>(&request).unwrap())
        .collect();
    let methods = all
        .iter()
        .filter_map(|request| request["method"].as_str().map(str::to_owned))
        .collect();
    (
        all.into_iter()
            .filter(|request| request["method"] == method)
            .collect(),
        methods,
    )
}

fn reply(
    runtime: &tokio::runtime::Runtime,
    replies: &Sender<String>,
    cx: &mut VisualTestContext,
    message: Value,
) {
    runtime.block_on(async {
        replies.send(message.to_string()).await.unwrap();
        while replies.capacity() < replies.max_capacity() {
            tokio::task::yield_now().await;
        }
    });
    cx.run_until_parked();
}

fn computers(state: &str) -> Value {
    json!({
        "available": true, "limit": 1,
        "computers": [{
            "id": "cc-1", "name": "Cloud computer", "state": state, "machine": "default",
            "createdAt": 0, "deviceId": "cloud",
        }],
    })
}

fn click(shell: &Entity<Shell>, cx: &mut VisualTestContext, selector: &'static str) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} isn't on screen"))
        .center();
    cx.simulate_click(at, Modifiers::default());
    settled(shell, cx);
}

/// A provider without a virtual desktop has no screen to offer.
#[gpui::test]
fn a_cloud_computer_without_a_screen_offers_none(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    open_session(&shell, cx, "b");
    change(&shell, cx, |shell, _, cx| {
        assert!(shell.cloud_screen_offered(cx));
        let mut list = computers("ready");
        list["computers"][0]["screen"] = false.into();
        shell.state.update(cx, |state, _| {
            state.set_cloud_computers(&serde_json::from_value(list).unwrap())
        });
        assert!(!shell.cloud_screen_offered(cx));
        assert_eq!(shell.cloud_screen_caption(cx), None);
    });
}

#[gpui::test]
fn only_a_session_on_a_cloud_computer_is_offered_its_screen(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    seed(&shell, cx, None);
    // This computer's session: no Cloud rows, and nothing to open.
    change(&shell, cx, |shell, window, cx| {
        assert!(!shell.cloud_screen_offered(cx));
        shell.open_cloud_screen(ScreenView::Desktop, window, cx);
        shell.set_surfaces_open(true, cx);
    });
    settled(&shell, cx);
    assert!(tabs(&shell, cx).is_empty());
    assert!(cx.debug_bounds("surface-card-cloud-desktop").is_none());

    open_session(&shell, cx, "b");
    change(&shell, cx, |shell, _, cx| {
        assert_eq!(
            shell.cloud_screen_caption(cx).as_deref(),
            Some("On Cloud computer")
        );
        shell.set_surfaces_open(true, cx);
    });
    settled(&shell, cx);
    click(&shell, cx, "surface-card-cloud-desktop");
    assert_eq!(tabs(&shell, cx), ["Cloud desktop"]);
    // Asked for again, it is the same tab; the browser is its own.
    change(&shell, cx, |shell, window, cx| {
        shell.open_cloud_screen(ScreenView::Desktop, window, cx);
        shell.open_cloud_screen(ScreenView::Browser, window, cx);
    });
    settled(&shell, cx);
    assert_eq!(tabs(&shell, cx), ["Cloud desktop", "Cloud browser"]);

    // The other session never sees them, and closing ends the surface.
    open_session(&shell, cx, "a");
    assert!(tabs(&shell, cx).is_empty());
    open_session(&shell, cx, "b");
    change(&shell, cx, |shell, window, cx| {
        for (surface, _, _, _) in shell.right_surface_rows(cx) {
            shell.close_right_surface(surface, window, cx);
        }
        assert!(
            shell
                .cloud_screen_of("cloud", ScreenView::Desktop)
                .is_none()
        );
        assert!(
            shell
                .cloud_screen_of("cloud", ScreenView::Browser)
                .is_none()
        );
    });
}

#[gpui::test]
fn looking_never_starts_the_computer_and_start_does(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    open_session(&shell, cx, "b");
    sent(&mut requests, "");

    change(&shell, cx, |shell, window, cx| {
        shell.open_cloud_screen(ScreenView::Desktop, window, cx)
    });
    settled(&shell, cx);
    // On screen: it reads where the computer stands, and nothing more.
    let (lists, all) = sent(&mut requests, methods::CLOUD_COMPUTERS);
    assert_eq!(lists.len(), 1, "{all:?}");
    assert_eq!(
        phase(&shell, cx, ScreenView::Desktop),
        Some(Phase::Checking)
    );
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": lists[0]["id"], "ok": computers("stopped") }),
    );
    settled(&shell, cx);
    assert_eq!(phase(&shell, cx, ScreenView::Desktop), Some(Phase::Stopped));
    let (_, all) = sent(&mut requests, "");
    assert!(
        !all.iter()
            .any(|m| m == methods::CLOUD_COMPUTER_START || m == methods::CLOUD_COMPUTER_SCREEN),
        "{all:?}"
    );

    // Start is the person's click: start it, wait, then ask for the page.
    click(&shell, cx, "cloud-screen-action");
    assert_eq!(
        phase(&shell, cx, ScreenView::Desktop),
        Some(Phase::Starting)
    );
    let (lists, _) = sent(&mut requests, methods::CLOUD_COMPUTERS);
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": lists[0]["id"], "ok": computers("stopped") }),
    );
    let (starts, all) = sent(&mut requests, methods::CLOUD_COMPUTER_START);
    assert_eq!(starts.len(), 1, "{all:?}");
    assert_eq!(starts[0]["params"]["id"], "cc-1");
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": starts[0]["id"], "ok": computers("starting")["computers"][0] }),
    );
    // Read again once it had time to come up.
    assert!(sent(&mut requests, methods::CLOUD_COMPUTERS).0.is_empty());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    let (lists, _) = sent(&mut requests, methods::CLOUD_COMPUTERS);
    assert_eq!(lists.len(), 1);
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": lists[0]["id"], "ok": computers("ready") }),
    );
    if !crate::cloud_screen::embeds() {
        // Where the stream can't play in the pane, it waits for a click and
        // then opens the web app's page for it in the person's browser,
        // which asks for its own stream: no page here, before or after.
        assert_eq!(
            phase(&shell, cx, ScreenView::Desktop),
            Some(Phase::Elsewhere)
        );
        let (pages, all) = sent(&mut requests, methods::CLOUD_COMPUTER_SCREEN);
        assert!(pages.is_empty(), "{all:?}");
        settled(&shell, cx);
        click(&shell, cx, "cloud-screen-action");
        let (lists, _) = sent(&mut requests, methods::CLOUD_COMPUTERS);
        reply(
            &runtime,
            &replies,
            cx,
            json!({ "id": lists[0]["id"], "ok": computers("ready") }),
        );
        assert_eq!(
            phase(&shell, cx, ScreenView::Desktop),
            Some(Phase::Elsewhere)
        );
        let (pages, all) = sent(&mut requests, methods::CLOUD_COMPUTER_SCREEN);
        assert!(pages.is_empty(), "{all:?}");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://app.halterio.com/computers/cc-1/desktop")
        );
        return;
    }
    assert_eq!(
        phase(&shell, cx, ScreenView::Desktop),
        Some(Phase::Connecting)
    );
    let (pages, all) = sent(&mut requests, methods::CLOUD_COMPUTER_SCREEN);
    assert_eq!(pages.len(), 1, "{all:?}");
    assert_eq!(
        pages[0]["params"],
        json!({ "id": "cc-1", "view": "desktop", "theme": "dark" })
    );

    // A page that doesn't come says so, with a way to try again.
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": pages[0]["id"], "err": "The stream didn't start in time. Try again in a minute." }),
    );
    settled(&shell, cx);
    assert_eq!(
        phase(&shell, cx, ScreenView::Desktop),
        Some(Phase::Failed(
            "Couldn’t show the Cloud computer’s desktop. The stream didn't start in time. Try again in a minute."
                .into()
        ))
    );
    click(&shell, cx, "cloud-screen-action");
    assert_eq!(
        phase(&shell, cx, ScreenView::Desktop),
        Some(Phase::Checking)
    );
    assert_eq!(sent(&mut requests, methods::CLOUD_COMPUTERS).0.len(), 1);
}

#[gpui::test]
fn a_hidden_surface_asks_for_nothing(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    open_session(&shell, cx, "b");
    change(&shell, cx, |shell, window, cx| {
        shell.open_cloud_screen(ScreenView::Browser, window, cx)
    });
    settled(&shell, cx);
    let (lists, _) = sent(&mut requests, methods::CLOUD_COMPUTERS);
    assert_eq!(lists.len(), 1);
    // The person moved to another session before the computer answered: a
    // running computer is found, but no page is asked for a pane nobody sees.
    open_session(&shell, cx, "a");
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": lists[0]["id"], "ok": computers("ready") }),
    );
    let waiting = if crate::cloud_screen::embeds() {
        Phase::Paused
    } else {
        // Nothing plays in the pane there: it rests until a click.
        Phase::Elsewhere
    };
    assert_eq!(phase(&shell, cx, ScreenView::Browser), Some(waiting));
    let (pages, all) = sent(&mut requests, methods::CLOUD_COMPUTER_SCREEN);
    assert!(pages.is_empty(), "{all:?}");
    // Back on it, the surface picks up where it left off.
    open_session(&shell, cx, "b");
    if crate::cloud_screen::embeds() {
        assert_eq!(
            phase(&shell, cx, ScreenView::Browser),
            Some(Phase::Checking)
        );
        assert_eq!(sent(&mut requests, methods::CLOUD_COMPUTERS).0.len(), 1);
    }
}

/// A localhost link of session `chat`, clicked, opening outside Halterio (a
/// test can't host the embedded browser).
fn click_link(shell: &Entity<Shell>, cx: &mut VisualTestContext, chat: &str, url: &str) {
    use crate::markdown::render::{LinkAction, LinkActivation, LinkOutcome, LinkTarget};
    let link = LinkActivation {
        target: LinkTarget::new(url, url),
        action: LinkAction::External,
        source_session: Some(chat.into()),
    };
    change(shell, cx, move |shell, window, cx| {
        // As the transcript does with the answer.
        if let LinkOutcome::External(url) = shell.activate_session_link(&link, window, cx) {
            cx.open_url(&url);
        }
    });
    settled(shell, cx);
}

#[gpui::test]
fn a_localhost_link_opens_the_page_on_the_computer_it_names(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    shell.update(cx, |shell, cx| {
        shell.state.update(cx, |state, _| state.local_device_id = Some("local".into()))
    });

    // A session on this computer: its localhost is this one's.
    open_session(&shell, cx, "a");
    sent(&mut requests, "");
    click_link(&shell, cx, "a", "http://localhost:5173/a");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173/a"));
    assert!(sent(&mut requests, methods::WATCH_PREVIEWS).0.is_empty());

    // One on another: the address that reaches that computer's page.
    open_session(&shell, cx, "b");
    sent(&mut requests, "");
    click_link(&shell, cx, "b", "http://localhost:5173/a?b=1");
    let (watches, all) = sent(&mut requests, methods::WATCH_PREVIEWS);
    assert_eq!(watches.len(), 1, "{all:?}");
    assert_eq!(watches[0]["params"]["chatId"], "b");
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": watches[0]["id"], "item": {
            "proxyPort": 7331, "error": null, "remote": true,
            "services": [{
                "id": "web", "projectId": "p", "projectName": "site", "projectCwd": "/site",
                "deviceId": "cloud", "deviceName": "Cloud computer",
                "hostname": "cloud.site.localhost", "name": "Vite", "port": 5173, "pid": 1,
                "cwd": "/site", "startedAt": 0, "halterioOwned": true,
            }],
        } }),
    );
    settled(&shell, cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("http://cloud.site.localhost:7331/a?b=1")
    );
    assert!(tabs(&shell, cx).is_empty(), "no Cloud browser was needed");
}

/// The computer's Halterio is too old to list its pages: nothing to wait for.
#[gpui::test]
fn an_older_cloud_computer_opens_the_page_itself(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, _replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    shell.update(cx, |shell, cx| {
        shell.state.update(cx, |state, _| {
            state.local_device_id = Some("local".into());
            state.devices.last_mut().unwrap().capabilities.clear();
        })
    });
    open_session(&shell, cx, "b");
    sent(&mut requests, "");
    click_link(&shell, cx, "b", "http://localhost:5173/a");
    assert_eq!(cx.opened_url(), None);
    assert_eq!(tabs(&shell, cx), ["Cloud browser"]);
    assert!(sent(&mut requests, methods::WATCH_PREVIEWS).0.is_empty());
}

/// A paired computer with no such page: the pane says so. The address never
/// opens here, where the port is something else.
#[gpui::test]
fn a_missing_page_never_opens_on_the_wrong_computer(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    shell.update(cx, |shell, cx| {
        shell.state.update(cx, |state, _| {
            state.local_device_id = Some("local".into());
            state.cloud_computer_devices.clear();
            state.devices.last_mut().unwrap().name = "Studio".into();
        })
    });
    open_session(&shell, cx, "b");
    sent(&mut requests, "");
    click_link(&shell, cx, "b", "http://localhost:5173/a");
    let (watches, _) = sent(&mut requests, methods::WATCH_PREVIEWS);
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": watches[0]["id"], "err": "Preview discovery unavailable" }),
    );
    settled(&shell, cx);
    assert_eq!(cx.opened_url(), None);
    let looking = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let browser = shell.browsers.values().next().expect("a browser tab");
            let (url, missing) = browser.read(cx).looking_for().expect("no page is loaded");
            (url.to_owned(), missing)
        })
    };
    assert_eq!(looking(cx), ("http://localhost:5173/a".into(), false));
    cx.executor().advance_clock(std::time::Duration::from_secs(10));
    settled(&shell, cx);
    assert_eq!(looking(cx), ("http://localhost:5173/a".into(), true));
    assert_eq!(cx.opened_url(), None);
}

/// The pane asks for the computer itself, whatever its previews list. One
/// this engine isn't paired with has no such way: its preview is looked for.
#[cfg(windows)]
#[gpui::test]
fn the_pane_opens_any_port_of_a_paired_computer(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    shell.update(cx, |shell, cx| {
        shell.state.update(cx, |state, _| {
            state.local_device_id = Some("local".into());
            state.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            state.devices.last_mut().unwrap().capabilities =
                vec![halterio_proto::capabilities::HOST_PORTS_V1.into()];
        })
    });
    open_session(&shell, cx, "b");
    sent(&mut requests, "");
    change(&shell, cx, |shell, window, cx| {
        shell.add_browser_surface(Some("0.0.0.0:4321/a".into()), window, cx)
    });
    settled(&shell, cx);
    let (ways, all) = sent(&mut requests, methods::OPEN_COMPUTER_PROXY);
    assert_eq!(ways.len(), 1, "{all:?}");
    assert_eq!(ways[0]["params"]["deviceId"], "cloud");
    let looking = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let browser = shell.browsers.values().next().expect("a browser tab");
            let (url, missing) = browser.read(cx).looking_for().expect("no page is loaded");
            (url.to_owned(), missing)
        })
    };
    assert_eq!(looking(cx), ("http://localhost:4321/a".into(), false));
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": ways[0]["id"], "err": "The other computer isn't connected." }),
    );
    settled(&shell, cx);
    cx.executor().advance_clock(std::time::Duration::from_secs(10));
    settled(&shell, cx);
    assert_eq!(looking(cx), ("http://localhost:4321/a".into(), true));
}

#[gpui::test]
fn a_page_with_no_preview_opens_in_the_cloud_browser(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _guard = runtime.enter();
    let (_dir, shell, cx) = setup(cx);
    let (engine, mut requests, replies) = fake_engine();
    seed(&shell, cx, Some(engine));
    shell.update(cx, |shell, cx| {
        shell.state.update(cx, |state, _| state.local_device_id = Some("local".into()))
    });
    open_session(&shell, cx, "b");
    sent(&mut requests, "");
    click_link(&shell, cx, "b", "http://localhost:5173/a");
    let (watches, _) = sent(&mut requests, methods::WATCH_PREVIEWS);
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": watches[0]["id"], "err": "Preview discovery unavailable" }),
    );
    settled(&shell, cx);
    assert_eq!(cx.opened_url(), None);
    assert_eq!(tabs(&shell, cx), ["Cloud browser"]);
    let screen = shell.read_with(cx, |shell, _| {
        shell.cloud_screen_of("cloud", ScreenView::Browser).unwrap()
    });
    // It waits for the browser, and starts nothing by itself.
    let (lists, all) = sent(&mut requests, methods::CLOUD_COMPUTERS);
    assert_eq!(lists.len(), 1, "{all:?}");
    assert!(!all.iter().any(|m| m == methods::CLOUD_COMPUTER_OPEN_LINK
        || m == methods::CLOUD_COMPUTER_START));
    screen.read_with(cx, |screen, _| {
        assert_eq!(screen.queued_link(), Some("http://localhost:5173/a"))
    });
    reply(
        &runtime,
        &replies,
        cx,
        json!({ "id": lists[0]["id"], "ok": computers("ready") }),
    );
    screen.update(cx, |screen, cx| screen.fixture_set_phase(Phase::Live, cx));
    settled(&shell, cx);
    let (opens, all) = sent(&mut requests, methods::CLOUD_COMPUTER_OPEN_LINK);
    assert_eq!(opens.len(), 1, "{all:?}");
    assert_eq!(
        opens[0]["params"],
        json!({ "id": "cc-1", "url": "http://localhost:5173/a" })
    );
    reply(&runtime, &replies, cx, json!({ "id": opens[0]["id"], "ok": { "ok": true } }));

    // On screen, the next one goes at once; words that are no address don't.
    change(&shell, cx, |shell, window, cx| {
        let screen = shell.cloud_screen_of("cloud", ScreenView::Browser).unwrap();
        screen.update(cx, |screen, cx| {
            screen.open_link("mailto:a@b.c", window, cx);
            screen.open_link("localhost:3000/b", window, cx);
        });
    });
    settled(&shell, cx);
    let (opens, _) = sent(&mut requests, methods::CLOUD_COMPUTER_OPEN_LINK);
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0]["params"]["url"], "http://localhost:3000/b");
}
