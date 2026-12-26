//! The panel lifecycle through Shell's actions and actual GPUI layout.
use super::*;
use gpui::{AppContext, Bounds, TestAppContext, VisualTestContext};

pub(super) fn setup(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Shell>, &mut VisualTestContext) {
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
        let mut config = UiSettings::default();
        config.sidebar_width = 300.0;
        config.files_panel_width = 377.0;
        // The session card shifts the composer while it fits; these panels
        // measure the composer centered in its column.
        config.session_info_hidden = true;
        settings::init(config, dir.path(), cx);
    });
    let (shell, cx) = cx.add_window_view(|_, cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.no_project = true;
            state.selected_chat = Some("a".into());
            state.chats = ["a", "b"]
                .into_iter()
                .map(|id| {
                    serde_json::from_value(serde_json::json!({
                        "id": id, "title": id, "deviceId": "local", "archived": false,
                        "createdAt": Utc::now(),
                    }))
                    .unwrap()
                })
                .collect();
            state
        });
        let mut shell = Shell::new(
            state,
            EngineBootConfig {
                data_dir: dir.path().into(),
                ipc_port: 0,
                edge_url: String::new(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: halterio_proto::HarnessId::Mock,
            },
            cx,
        );
        shell.debug_gate = Some(GatePhase::Ready);
        shell.splash = SplashPhase::Gone;
        shell.active_chat = "a".into();
        shell.sidebar_opened_at = 1;
        shell.panel_open_sequence = 1;
        shell.test_time = Some(std::time::Instant::now());
        shell
    });
    cx.simulate_resize(gpui::size(px(1600.0), px(900.0)));
    (dir, shell, cx)
}

pub(super) fn change(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
    action: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>),
) {
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            action(shell, window, cx);
            cx.notify();
        })
    });
}

enum Panel {
    Sidebar,
    Files,
    Right,
}

impl Panel {
    fn toggle(self, shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
        match self {
            Self::Sidebar => shell.toggle_sidebar(cx),
            Self::Files => shell.toggle_files_panel(window, cx),
            Self::Right => shell.toggle_right_pane(cx),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Frame {
    // Sidebar, Files, surface host, visible conversation.
    widths: [f32; 4],
    composer: Bounds<Pixels>,
    strip: Option<Bounds<Pixels>>,
}

fn draw(shell: &Entity<Shell>, cx: &mut VisualTestContext, millis: u64) -> Frame {
    shell.update(cx, |shell, cx| {
        *shell.test_time.as_mut().unwrap() +=
            Duration::from_millis(millis).mul_f32(motion::speed_scale());
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear());
    let mut width = |id| cx.debug_bounds(id).map_or(0.0, |b| f32::from(b.size.width));
    Frame {
        widths: [
            width("sidebar-column"),
            width("files-panel"),
            width("right-panel"),
            width("conversation-column"),
        ],
        composer: shell.read_with(cx, |s, cx| {
            s.composer.read(cx).surface_bounds().get().unwrap()
        }),
        strip: cx.debug_bounds("right-titlebar-controls"),
    }
}

#[track_caller]
fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.5,
        "expected {expected}px, got {actual}px"
    );
}

#[track_caller]
fn expect(frame: Frame, widths: [f32; 4]) {
    for (actual, expected) in frame.widths.into_iter().zip(widths) {
        near(actual, expected);
    }
}

#[track_caller]
fn continuous(before: Frame, after: Frame) {
    expect(after, before.widths);
    near(
        f32::from(after.composer.left()),
        f32::from(before.composer.left()),
    );
    near(
        f32::from(after.composer.size.width),
        f32::from(before.composer.size.width),
    );
    if let (Some(before), Some(after)) = (before.strip, after.strip) {
        near(f32::from(after.left()), f32::from(before.left()));
    }
}

pub(super) fn settled(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Frame {
    // A closing column may make room for a hidden neighbour to return.
    draw(shell, cx, 600);
    draw(shell, cx, 600)
}

fn select(shell: &mut Shell, chat: Option<&str>, cx: &mut Context<Shell>) {
    let state = shell.state.clone();
    state.update(cx, |s, cx| s.select_chat(chat.map(str::to_owned), cx));
    shell.on_state_changed(&state, cx);
}

#[gpui::test]
fn session_panel_toggles_stay_off_the_nav_pages(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    let mut toggles_on = |route: Route| {
        change(&shell, cx, |s, _, cx| s.set_route(route, cx));
        cx.update(|window, cx| window.draw(cx).clear());
        cx.debug_bounds("right-titlebar-controls").is_some()
    };
    assert!(toggles_on(Route::Chat));
    for route in [Route::PullRequests, Route::Automations] {
        assert!(!toggles_on(route), "{route:?}");
    }
}

#[gpui::test]
fn panels_share_space_and_keep_rendered_geometry_through_their_lifecycle(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    let initial = settled(&shell, cx);
    expect(initial, [300.0, 0.0, 0.0, 1300.0]);

    // Each column responds gently, with no click jump or overshoot. Measure
    // the rendered widths, not a second implementation of the easing curve.
    for (panel, column, target) in [
        (Panel::Right, 2, 650.0),
        (Panel::Files, 1, 377.0),
        (Panel::Sidebar, 0, 0.0),
    ] {
        let before = draw(&shell, cx, 0);
        change(&shell, cx, |s, window, cx| panel.toggle(s, window, cx));
        continuous(before, draw(&shell, cx, 0));
        let source = before.widths[column];
        let first = draw(&shell, cx, 16);
        let progress = (first.widths[column] - source) / (target - source);
        assert!(
            progress > 0.0 && progress < 0.1,
            "column {column} lurches: {progress}"
        );
        let mut previous = first.widths[column];
        for _ in 0..15 {
            let frame = draw(&shell, cx, 16);
            let width = frame.widths[column];
            assert!(width >= source.min(target) - 0.5 && width <= source.max(target) + 0.5);
            assert!((width - previous) * (target - source) >= -0.5);
            // The visible composer follows its column throughout panel motion.
            let composer_width = f32::from(frame.composer.size.width);
            near(
                composer_width,
                (frame.widths[3] - 2.0 * Theme::SPACE_LG)
                    .min(f32::from(initial.composer.size.width)),
            );
            near(
                f32::from(frame.composer.left()),
                frame.widths[0] + (frame.widths[3] - composer_width) / 2.0,
            );
            // Until the pane outgrows the caption clearance plus the fixed
            // explorer, terminal, and pane toggles, the strip is just those.
            let strip = frame.strip.unwrap();
            let clearance = frame.widths.iter().sum::<f32>() - f32::from(strip.right());
            if frame.widths[2] > clearance + 28.0 * 3.0 + 4.0 * 2.0 {
                near(
                    f32::from(strip.left()),
                    frame.widths[0] + frame.widths[3],
                );
            }
            previous = width;
        }
        near(previous, target);
    }
    let wide = settled(&shell, cx);
    expect(wide, [0.0, 377.0, 611.5, 611.5]);
    near(f32::from(wide.strip.unwrap().left()), 611.5);
    // A collapsed sidebar leaves the left edge to the window's own resize.
    let edge = |x| gpui::point(px(x), px(400.0));
    cx.simulate_mouse_down(edge(3.0), MouseButton::Left, Default::default());
    for x in [40.0, 80.0] {
        cx.simulate_mouse_move(edge(x), Some(MouseButton::Left), Default::default());
    }
    cx.simulate_mouse_up(edge(80.0), MouseButton::Left, Default::default());
    expect(settled(&shell, cx), wide.widths);

    // Mid-flight reversal, then a different panel interrupting the return.
    change(&shell, cx, |s, _, cx| s.toggle_right_pane(cx));
    let closing = draw(&shell, cx, 75);
    change(&shell, cx, |s, _, cx| s.toggle_right_pane(cx));
    continuous(closing, draw(&shell, cx, 0));
    let reopening = draw(&shell, cx, 40);
    change(&shell, cx, |s, _, cx| s.toggle_sidebar(cx));
    continuous(reopening, draw(&shell, cx, 0));
    expect(settled(&shell, cx), [300.0, 377.0, 461.5, 461.5]);

    // A drag holds until a toggle; a seam reset restores the allocation.
    let seam = gpui::point(px(761.5), px(400.0));
    let dragged = gpui::point(px(723.0), px(400.0));
    cx.simulate_mouse_down(seam, MouseButton::Left, Default::default());
    for _ in 0..2 {
        cx.simulate_mouse_move(dragged, Some(MouseButton::Left), Default::default());
    }
    cx.simulate_mouse_up(dragged, MouseButton::Left, Default::default());
    expect(draw(&shell, cx, 0), [300.0, 377.0, 500.0, 423.0]);
    expect(draw(&shell, cx, 300), [300.0, 377.0, 500.0, 423.0]);
    // Visiting a chat with other panels open is not a toggle.
    change(&shell, cx, |s, _, cx| {
        s.panels.update("b", |p| p.changes_open = true);
        select(s, Some("b"), cx);
    });
    expect(settled(&shell, cx), [300.0, 0.0, 500.0, 800.0]);
    change(&shell, cx, |s, _, cx| {
        s.panels.update("b", |p| p.changes_open = false);
        select(s, Some("a"), cx);
    });
    expect(settled(&shell, cx), [300.0, 377.0, 500.0, 423.0]);
    change(&shell, cx, |s, _, cx| {
        s.reset_panel_widths(PaneResizeKind::Right, cx)
    });
    expect(settled(&shell, cx), [300.0, 377.0, 461.5, 461.5]);
    change(&shell, cx, |s, _, cx| {
        s.reset_panel_widths(PaneResizeKind::Files, cx)
    });
    expect(settled(&shell, cx), [300.0, 286.0, 507.0, 507.0]);

    // Narrowing hides the oldest open column without closing it. Asking
    // for it promotes it; closing a neighbour makes room for its return.
    cx.simulate_resize(gpui::size(px(1000.0), px(900.0)));
    let narrow = draw(&shell, cx, 0);
    expect(narrow, [300.0, 0.0, 360.0, 340.0]);
    assert!(shell.read_with(cx, |s, cx| s.files_panel_open(cx)));
    change(&shell, cx, |s, window, cx| s.toggle_files_panel(window, cx));
    expect(settled(&shell, cx), [300.0, 286.0, 0.0, 414.0]);
    change(&shell, cx, |s, window, cx| s.toggle_files_panel(window, cx));
    expect(settled(&shell, cx), [300.0, 0.0, 360.0, 340.0]);
    cx.simulate_resize(gpui::size(px(1600.0), px(900.0)));
    change(&shell, cx, |s, window, cx| s.toggle_files_panel(window, cx));
    let ordinary = settled(&shell, cx);
    expect(ordinary, [300.0, 286.0, 507.0, 507.0]);
    // The sidebar's seam follows the pointer, not a tween behind it.
    let sidebar_seam = |x| gpui::point(px(x), px(400.0));
    cx.simulate_mouse_down(sidebar_seam(300.0), MouseButton::Left, Default::default());
    // The first move starts the drag; the following ones move the seam.
    for x in [310.0, 320.0, 340.0] {
        cx.simulate_mouse_move(sidebar_seam(x), Some(MouseButton::Left), Default::default());
        let width = draw(&shell, cx, 16).widths[0];
        if x > 310.0 {
            near(width, x);
        }
    }
    cx.simulate_mouse_move(
        sidebar_seam(300.0),
        Some(MouseButton::Left),
        Default::default(),
    );
    cx.simulate_mouse_up(sidebar_seam(300.0), MouseButton::Left, Default::default());
    // A squeezed sidebar lays its rows and menus out within its column.
    cx.simulate_resize(gpui::size(px(1130.0), px(900.0)));
    near(draw(&shell, cx, 0).widths[0], 250.0);
    near(shell.read_with(cx, |s, _| s.sidebar_content_width()), 250.0);
    cx.simulate_resize(gpui::size(px(1600.0), px(900.0)));
    expect(settled(&shell, cx), ordinary.widths);

    // Fullscreen clips the conversation, retaining its composer layout.
    change(&shell, cx, |s, _, cx| s.toggle_right_pane_expand(cx));
    for millis in [0, 75, 180] {
        let frame = draw(&shell, cx, millis);
        near(
            f32::from(frame.composer.size.width),
            f32::from(ordinary.composer.size.width),
        );
    }
    expect(draw(&shell, cx, 0), [300.0, 286.0, 1014.0, 0.0]);
    change(&shell, cx, |s, _, cx| select(s, Some("b"), cx));
    expect(settled(&shell, cx), [300.0, 0.0, 0.0, 1300.0]);
    assert!(!shell.read_with(cx, |s, _| s.right_pane_expanded));
    change(&shell, cx, |s, _, cx| select(s, Some("a"), cx));
    expect(draw(&shell, cx, 0), [300.0, 286.0, 1014.0, 0.0]);
    change(&shell, cx, |s, _, cx| s.toggle_right_pane_expand(cx));
    expect(settled(&shell, cx), ordinary.widths);

    // Navigation interrupts a close and lands directly on the destination.
    change(&shell, cx, |s, _, cx| s.toggle_right_pane(cx));
    draw(&shell, cx, 75);
    change(&shell, cx, |s, _, cx| select(s, None, cx));
    expect(draw(&shell, cx, 0), [300.0, 0.0, 0.0, 1300.0]);
    expect(settled(&shell, cx), [300.0, 0.0, 0.0, 1300.0]);
    change(&shell, cx, |s, _, cx| select(s, Some("a"), cx));
    expect(settled(&shell, cx), [300.0, 286.0, 0.0, 1014.0]);
    change(&shell, cx, |s, _, cx| {
        s.open_settings(SettingsSection::Appearance, cx)
    });
    draw(&shell, cx, 0);
    assert!(cx.debug_bounds("conversation-column").is_none());
    change(&shell, cx, |s, _, cx| s.close_settings(cx));
    expect(draw(&shell, cx, 0), [300.0, 286.0, 0.0, 1014.0]);

    // Window resizing and reduced motion apply directly, without a lagging tween.
    for width in [1024.0, 800.0, 600.0, 800.0, 1600.0] {
        cx.simulate_resize(gpui::size(px(width), px(900.0)));
        let frame = draw(&shell, cx, 0);
        near(frame.widths.iter().sum(), width);
        expect(draw(&shell, cx, 300), frame.widths);
    }
    // A side chat's composer keeps its column's layout under the pane's mask.
    change(&shell, cx, |s, _, cx| {
        let chat = serde_json::from_value(serde_json::json!({
            "id": "side", "parentChatId": "a", "deviceId": "local",
            "archived": false, "createdAt": Utc::now(),
        }))
        .unwrap();
        s.open_side_chat(chat, s.panel_key(cx), cx);
    });
    settled(&shell, cx);
    let side_composer = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            let tab = s.side_chats.values().next().unwrap();
            tab.composer.read(cx).surface_bounds().get().unwrap()
        })
    };
    let resting = side_composer(cx);
    for _ in 0..2 {
        change(&shell, cx, |s, _, cx| s.toggle_right_pane(cx));
        draw(&shell, cx, 75);
        let moving = side_composer(cx);
        near(f32::from(moving.size.width), f32::from(resting.size.width));
        near(
            f32::from(moving.size.height),
            f32::from(resting.size.height),
        );
        settled(&shell, cx);
    }
    change(&shell, cx, |s, _, cx| s.toggle_right_pane(cx));
    settled(&shell, cx);
    cx.update(|_, cx| motion::set_reduced_motion(cx, true));
    for panel in [
        Panel::Sidebar,
        Panel::Right,
        Panel::Files,
        Panel::Files,
        Panel::Right,
        Panel::Sidebar,
    ] {
        change(&shell, cx, |s, window, cx| panel.toggle(s, window, cx));
        let landed = draw(&shell, cx, 0);
        near(landed.widths.iter().sum(), 1600.0);
        expect(settled(&shell, cx), landed.widths);
    }
}

#[gpui::test]
fn the_session_menu_flips_settle_on_merge_once_there_is_a_link(cx: &mut TestAppContext) {
    use halterio_proto::session_pull_requests::{PullRequestLinkSource, SessionPullRequest};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let (out, mut requests) = tokio::sync::mpsc::channel(16);
    let (_replies, inbound) = tokio::sync::mpsc::channel(16);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| state.set_test_engine(engine));
        shell.chat_menu.open(ChatMenuState {
            chat_id: "a".into(),
            tab: None,
            position: gpui::point(px(800.0), px(200.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
    });
    settled(&shell, cx);
    assert!(cx.debug_bounds("chat-menu-settle-on-merge").is_none());

    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.sidebar_preferences.pull_requests = vec![SessionPullRequest {
                session_id: "a".into(),
                url: "https://github.com/acme/app/pull/12".into(),
                source: PullRequestLinkSource::Created,
                linked_at_ms: 1,
                summary: None,
            }];
            cx.notify();
        });
    });
    settled(&shell, cx);
    let row = cx.debug_bounds("chat-menu-settle-on-merge").unwrap();
    cx.simulate_click(row.center(), Default::default());
    settled(&shell, cx);

    // The shell's startup calls went out first.
    let params = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
        .find(|request| request["method"] == halterio_rpc::methods::MUTATE)
        .unwrap()["params"]
        .clone();
    assert_eq!(params["op"], "setChatSettleOnMerge");
    assert_eq!(params["chatId"], "a");
    assert_eq!(params["on"], false, "on by default, so this turns it off");
    assert!(cx.debug_bounds("chat-menu-settle-on-merge").is_some(), "the menu stays up");
}

#[gpui::test]
fn the_session_menu_flips_resuming_after_limits(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let (out, mut requests) = tokio::sync::mpsc::channel(16);
    let (_replies, inbound) = tokio::sync::mpsc::channel(16);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| state.set_test_engine(engine));
        shell.chat_menu.open(ChatMenuState {
            chat_id: "a".into(),
            tab: None,
            position: gpui::point(px(800.0), px(200.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
    });
    settled(&shell, cx);
    let row = cx.debug_bounds("chat-menu-limit-resume").unwrap();
    cx.simulate_click(row.center(), Default::default());
    settled(&shell, cx);

    let params = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
        .find(|request| request["method"] == halterio_rpc::methods::MUTATE)
        .unwrap()["params"]
        .clone();
    assert_eq!(params["op"], "setChatLimitResume");
    assert_eq!(params["chatId"], "a");
    assert_eq!(params["on"], false, "on by default, so this turns it off");
    assert!(cx.debug_bounds("chat-menu-limit-resume").is_some(), "the menu stays up");
}

#[gpui::test]
fn the_session_menu_has_no_limit_switch_for_a_paired_hosts_session(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    let menu = |shell: &mut Shell| {
        shell.chat_menu.open(ChatMenuState {
            chat_id: "a".into(),
            tab: None,
            position: gpui::point(px(800.0), px(200.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
    };
    change(&shell, cx, move |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            let host = "paired-studio";
            state.chats[0].device_id = host.into();
            state.devices = vec![
                serde_json::from_value(serde_json::json!({
                    "id": host, "name": "Studio", "platform": "macos",
                    "lastSeenAt": Utc::now(),
                    "capabilities": [halterio_proto::capabilities::DIRECT_LINK_HOST],
                }))
                .unwrap(),
            ];
            cx.notify();
        });
        menu(shell);
    });
    settled(&shell, cx);
    assert!(cx.debug_bounds("chat-menu-limit-resume").is_none());
}

#[gpui::test]
fn regenerate_title_asks_the_host_and_offers_to_put_the_old_title_back(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let (out, mut requests) = tokio::sync::mpsc::channel(16);
    let (replies, inbound) = tokio::sync::mpsc::channel(16);
    let engine =
        crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound));
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, _| {
            state.set_test_engine(engine);
            let chat = state.chats.iter_mut().find(|chat| chat.id == "a").unwrap();
            chat.title = Some("Fix Login Flow".into());
            chat.device_id = "host".into();
        });
        shell.chat_menu.open(ChatMenuState {
            chat_id: "a".into(),
            tab: None,
            position: gpui::point(px(800.0), px(200.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
    });
    settled(&shell, cx);
    let row = cx.debug_bounds("chat-menu-regenerate-title").unwrap();
    cx.simulate_click(row.center(), Default::default());
    settled(&shell, cx);
    assert!(shell.read_with(cx, |shell, _| shell.regenerating_titles.contains("a")));
    assert!(
        !shell.read_with(cx, |shell, _| shell.chat_menu.is_open()),
        "the menu closes while the title is written"
    );

    // A second click while it's written sends nothing.
    change(&shell, cx, |shell, _, cx| shell.regenerate_title("a".into(), cx));
    settled(&shell, cx);
    let sent: Vec<serde_json::Value> = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str(&request).unwrap())
        .filter(|request: &serde_json::Value| {
            request["method"] == halterio_rpc::methods::REGENERATE_CHAT_TITLE
        })
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["chatId"], "a");
    assert_eq!(sent[0]["params"]["targetDeviceId"], "host");

    let reply = serde_json::json!({
        "id": sent[0]["id"],
        "ok": { "title": "Fix Login Flow", "previous": "Mine" },
    });
    runtime.block_on(async {
        replies.send(reply.to_string()).await.unwrap();
        tokio::task::yield_now().await;
    });
    cx.run_until_parked();
    settled(&shell, cx);
    assert!(shell.read_with(cx, |shell, _| shell.regenerating_titles.is_empty()));
    assert!(
        cx.update(|_, cx| crate::toast::messages(cx))
            .iter()
            .any(|message| message.as_ref() == "Title regenerated")
    );
    change(&shell, cx, |shell, _, cx| shell.undo_newest(cx));
    cx.run_until_parked();
    let undo = std::iter::from_fn(|| requests.try_recv().ok())
        .map(|request| serde_json::from_str::<serde_json::Value>(&request).unwrap())
        .find(|request| request["method"] == halterio_rpc::methods::MUTATE)
        .unwrap();
    assert_eq!(undo["params"]["op"], "renameChat");
    assert_eq!(undo["params"]["title"], "Mine");
}

#[gpui::test]
fn side_chat_menu_rename_keeps_the_editor_visible_without_opening_files(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.chats.push(
                serde_json::from_value(serde_json::json!({
                    "id": "side", "title": "Side chat", "parentChatId": "a",
                    "deviceId": "local", "archived": false, "createdAt": Utc::now(),
                }))
                .unwrap(),
            );
            cx.notify();
        });
        shell.chat_menu.open(ChatMenuState {
            chat_id: "side".into(),
            tab: None,
            position: gpui::point(px(800.0), px(200.0)),
            page: ChatMenuPage::Root,
            bulk: Vec::new(),
        });
    });
    settled(&shell, cx);
    assert!(shell.read_with(cx, |shell, cx| !shell.files_panel_open(cx)));

    let rename = cx.debug_bounds("chat-menu-rename").unwrap();
    cx.simulate_click(rename.center(), Default::default());
    settled(&shell, cx);

    shell.read_with(cx, |shell, cx| {
        assert!(
            !shell.files_panel_open(cx),
            "Rename must not open the explorer"
        );
        assert!(shell.session_info_visible(cx));
        assert_eq!(shell.chat_rename.as_ref().unwrap().chat_id, "side");
    });
    let field = cx.debug_bounds("session-lanes-chat-side-title-editor").unwrap();
    let card = cx.debug_bounds("session-lanes").unwrap();
    assert!(field.top() >= card.top() && field.bottom() <= card.bottom());
}

#[gpui::test]
fn side_chat_rename_leaves_takeover_to_show_its_editor(cx: &mut TestAppContext) {
    let (_dir, shell, cx) = setup(cx);
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            state.chats.push(
                serde_json::from_value(serde_json::json!({
                    "id": "side", "title": "Side chat", "parentChatId": "a",
                    "deviceId": "local", "archived": false, "createdAt": Utc::now(),
                }))
                .unwrap(),
            );
            cx.notify();
        });
        shell.toggle_right_pane(cx);
    });
    settled(&shell, cx);
    change(&shell, cx, |s, _, cx| s.toggle_right_pane_expand(cx));
    near(settled(&shell, cx).widths[3], 0.0);

    change(&shell, cx, |s, _, cx| s.open_rename_chat("side".into(), cx));
    let frame = settled(&shell, cx);
    assert!(!shell.read_with(cx, |s, _| s.right_pane_expanded));
    assert!(frame.widths[3] > 0.0, "the transcript column must return");
    let field = cx.debug_bounds("session-lanes-chat-side-title-editor").unwrap();
    let card = cx.debug_bounds("session-lanes").unwrap();
    assert!(field.top() >= card.top() && field.bottom() <= card.bottom());
}

fn check_side_chat_rename_scroll(cx: &mut TestAppContext, width: f32, reduced_motion: bool) {
    let (_dir, shell, cx) = setup(cx);
    cx.simulate_resize(gpui::size(px(width), px(900.0)));
    cx.update(|_, cx| motion::set_reduced_motion(cx, reduced_motion));
    change(&shell, cx, |shell, _, cx| {
        shell.state.update(cx, |state, cx| {
            let now = Utc::now();
            for index in 0..40 {
                state.chats.push(
                    serde_json::from_value(serde_json::json!({
                        "id": format!("side-{index}"), "title": format!("Side {index}"),
                        "parentChatId": "a", "deviceId": "local", "archived": false,
                        "createdAt": now - chrono::Duration::minutes(index),
                    }))
                    .unwrap(),
                );
            }
            cx.notify();
        });
    });
    settled(&shell, cx);
    assert!(cx.debug_bounds("session-lanes").is_none());

    // Reveal a paged-out row from a hidden card, then a row above the new
    // scroll position. Both directions must leave the whole editor visible.
    for (chat, selector) in [
        ("side-39", "session-lanes-chat-side-39-title-editor"),
        ("side-0", "session-lanes-chat-side-0-title-editor"),
    ] {
        change(&shell, cx, |shell, _, cx| {
            shell.open_rename_chat(chat.into(), cx);
        });
        settled(&shell, cx);
        for _ in 0..4 {
            cx.run_until_parked();
            draw(&shell, cx, 100);
        }
        let field = cx.debug_bounds(selector).unwrap();
        let card = cx.debug_bounds("session-lanes").unwrap();
        assert!(
            field.top() >= card.top() && field.bottom() <= card.bottom(),
            "{chat}'s editor {field:?} is outside the card {card:?}"
        );
        cx.update(|window, cx| {
            shell.read_with(cx, |shell, cx| {
                let rename = shell.chat_rename.as_ref().unwrap();
                assert_eq!(rename.chat_id, chat);
                assert!(rename.input.focus_handle(cx).is_focused(window));
            });
        });
    }
}

#[gpui::test]
fn side_chat_rename_scrolls_to_its_row_in_a_docked_card(cx: &mut TestAppContext) {
    check_side_chat_rename_scroll(cx, 1600.0, false);
}

#[gpui::test]
fn side_chat_rename_scrolls_to_its_row_in_a_floating_card_without_motion(cx: &mut TestAppContext) {
    check_side_chat_rename_scroll(cx, 1000.0, true);
}
