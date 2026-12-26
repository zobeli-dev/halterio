//! Native visual QA for the pull request board and its side pane. Renders the
//! production Shell offscreen (never activated) against a real engine and the
//! local `gh`, whose calls are delayed on demand so loading states can be
//! captured.
//!
//! The Code badge, the Summary “Changes” count, the file-tree total while a
//! patch is loading, and the Code header (“File n of m”) all use the pull
//! request’s real changed-file total. `gh pr view --json files` stops at 100;
//! point this fixture at a pull request with more than 100 files to see the
//! four agree. A diff GitHub itself refuses (about 300 files, or the diff
//! size cap) fails with an error instead of advertising the short list.
//!
//!   cargo run -p halterio-ui --example pull-request-fixture \
//!     --features pull-request-fixture -- <output-dir> [owner/repo] [number]
//!
//! `--canned` in place of `owner/repo` needs no repository access: the shim
//! answers for two made-up pull requests ([`canned`]) — a Snyk bot comment
//! with its results table, bot, EMU and regular avatars, and an incomplete
//! assessment — and only the detail views are shot (`20-…` to `25-…`, `21b` at the width
//! of the window in the DAN-106 report).
//!
//! `--canned-board` uses the same shim with eight pull requests on the way to
//! merging and shoots only the board: by update, the sort menu, then
//! “Closest to merging” and its reverse (`30-…` to `33-…`).
//!
//! On Linux, run it on its own X display with a window manager. The window
//! opens at the screen's corner and ImageMagick's `import` grabs the whole
//! screen, trimmed to the window (a capture of the window's own id comes back
//! black under Xvfb), so anything else on that display ends up in the shots:
//!
//!   Xvfb :99 -screen 0 1400x900x24 & DISPLAY=:99 openbox &
//!   WAYLAND_DISPLAY= DISPLAY=:99 cargo run …
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use std::{path::PathBuf, sync::Arc, time::Duration};
use halterio_ui::*;

#[path = "pull-request-fixture/canned.rs"]
mod canned;

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn capture(
    window: gpui::AnyWindowHandle,
    cx: &mut AsyncApp,
    directory: &std::path::Path,
    name: &str,
) -> anyhow::Result<()> {
    let path = directory.join(format!("{name}.png"));
    #[cfg(not(target_os = "linux"))]
    return window.update(cx, |_, w, cx| {
        w.draw(cx).clear();
        w.render_to_image()?.save(&path)?;
        Ok(())
    })?;
    // No readback on Linux: capture the window from its X display (run under
    // a dedicated `Xvfb` with a window manager, like the browser fixture).
    #[cfg(target_os = "linux")]
    {
        // The frame loop can be idle: present the current scene first.
        window.update(cx, |_, w, cx| {
            w.refresh();
            w.draw(cx).clear();
        })?;
        std::thread::sleep(Duration::from_millis(100));
        // The screen, trimmed to the window: a capture of the window's own
        // id comes back black under Xvfb.
        let status = std::process::Command::new("import")
            .args(["-window", "root", "-trim", "+repage"])
            .arg(&path)
            .status()?;
        anyhow::ensure!(status.success(), "screenshot capture failed");
        Ok(())
    }
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let mut args = std::env::args().skip(1);
    let output = PathBuf::from(args.next().expect("output directory"));
    let repository = args.next().unwrap_or_else(|| "zobeli-dev/halterio".into());
    let canned_board = repository == "--canned-board";
    let is_canned = repository == "--canned" || canned_board;
    let repository = if is_canned {
        canned::REPOSITORY.to_owned()
    } else {
        repository
    };
    let number = args.next().unwrap_or_else(|| {
        if is_canned {
            canned::SNYK.to_string()
        } else {
            "591".into()
        }
    });
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;

    // A `gh` shim ahead of the real one: sleeps for the seconds in `delay`.
    let real_gh = which_gh()?;
    let shim = temp.path().join("bin");
    std::fs::create_dir(&shim)?;
    let delay = temp.path().join("delay");
    std::fs::write(&delay, "0")?;
    let arms = if is_canned {
        canned::install(&temp.path().join("canned"), canned_board)?
    } else {
        String::new()
    };
    std::fs::write(
        shim.join("gh"),
        format!(
            "#!/bin/sh\nsleep \"$(cat '{}')\"\nREAL_GH='{}'\n{arms}exec \"$REAL_GH\" \"$@\"\n",
            delay.display(),
            real_gh.display()
        ),
    )?;
    std::process::Command::new("chmod")
        .args(["+x", &shim.join("gh").to_string_lossy()])
        .status()?;
    let path = format!(
        "{}:{}",
        shim.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // SAFETY: set before any other thread starts.
    unsafe {
        std::env::set_var("PATH", path);
        std::env::set_var("HALTERIO_OPEN_ROUTE", "pull-requests");
    }
    let set_delay = move |seconds: u64| std::fs::write(&delay, seconds.to_string());

    let runtime = tokio::runtime::Runtime::new()?;
    let core = runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?;
    let ipc_port = port();
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let _ipc = runtime.block_on(halterio_engine::serve_ipc(
        ipc_port,
        &data,
        core.rpc_service(),
    ))?;
    let boot = EngineBootConfig {
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: halterio_proto::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let device = core.device_id.clone();
    let url = format!("https://github.com/{repository}/pull/{number}");
    let failure = Arc::new(std::sync::Mutex::new(None));
    let result = failure.clone();
    set_delay(if is_canned { 0 } else { 3 })?;
    // The app's image transport, so avatars and images load as in the app.
    let http = asset_http_client(runtime.handle().clone());
    gpui_platform::application()
        .with_assets(icons::Assets)
        .with_http_client(http)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.last_pull_request_repository = Some(repository.clone());
            settings.pull_request_destination = settings::PullRequestDestination::Native;
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                appearance::AppearanceMode::Dark,
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.connection = halterio_proto::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(halterio_proto::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": device, "name": "This device",
                        "platform": std::env::consts::OS, "lastSeenAt": null
                    }))
                    .unwrap(),
                ];
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s
            });
            // Offscreen and never activated: the user's windows keep focus.
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            // Linux captures from the X display, so the window
                            // must be on it (a dedicated Xvfb, see above).
                            if cfg!(target_os = "linux") {
                                gpui::point(px(0.), px(0.))
                            } else {
                                gpui::point(px(-12000.), px(-12000.))
                            },
                            size(px(1320.), px(848.)),
                        ))),
                        focus: false,
                        show: true,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            state.update(cx, |_, cx| cx.notify());
            cx.spawn(async move |cx| {
                let run: anyhow::Result<()> = async {
                    let any = window.into();
                    let shot = |cx: &mut AsyncApp, name: &str| capture(any, cx, &output, name);
                    if canned_board {
                        return canned_board_run(window, cx, &shot).await;
                    }
                    if is_canned {
                        return canned_run(window, cx, &shot).await;
                    }
                    pause(cx, 900).await;
                    shot(cx, "01-board-loading")?;
                    pause(cx, 6000).await;
                    set_delay(0)?;
                    shot(cx, "02-board")?;
                    window.update(cx, |s, _, cx| s.fixture_pull_request_settings(true, cx))?;
                    pause(cx, 600).await;
                    shot(cx, "02b-settings")?;
                    window.update(cx, |s, _, cx| s.fixture_pull_request_settings(false, cx))?;
                    pause(cx, 300).await;
                    window.update(cx, |_, w, _| w.resize(size(px(760.), px(848.))))?;
                    pause(cx, 600).await;
                    shot(cx, "03-board-760")?;
                    window.update(cx, |_, w, _| w.resize(size(px(1320.), px(848.))))?;
                    let board = window
                        .update(cx, |s, _, _| s.fixture_pull_requests_page())?
                        .ok_or_else(|| anyhow::anyhow!("board did not open"))?;
                    // Closed and merged pull requests, grouped after the open ones.
                    board.update(cx, |b, cx| b.fixture_include_closed(true, cx));
                    pause(cx, 4000).await;
                    shot(cx, "03b-board-closed")?;
                    board.update(cx, |b, cx| b.fixture_include_closed(false, cx));
                    // All projects: each row names its repository.
                    board.update(cx, |b, cx| {
                        b.fixture_all_repositories(
                            vec![repository.clone(), "zed-industries/zed".into()],
                            cx,
                        )
                    });
                    pause(cx, 4000).await;
                    shot(cx, "03c-board-all-repositories")?;
                    set_delay(3)?;
                    window.update(cx, |_, w, cx| {
                        w.dispatch_action(
                            Box::new(pull_request_detail::OpenPullRequest(url.clone(), None)),
                            cx,
                        )
                    })?;
                    pause(cx, 700).await;
                    shot(cx, "04-detail-loading")?;
                    pause(cx, 7000).await;
                    shot(cx, "05-summary")?;
                    let detail = window
                        .update(cx, |s, _, _| s.fixture_pull_request_detail())?
                        .ok_or_else(|| anyhow::anyhow!("detail did not open"))?;
                    // The pane at its narrowest beside the board.
                    window.update(cx, |s, _, cx| s.fixture_pull_request_pane_width(360.0, cx))?;
                    pause(cx, 500).await;
                    shot(cx, "05b-summary-pane-360")?;
                    detail.update(cx, |d, cx| d.fixture_select_tab(2, cx));
                    pause(cx, 500).await;
                    shot(cx, "05c-activity-pane-360")?;
                    detail.update(cx, |d, cx| d.fixture_select_tab(0, cx));
                    window.update(cx, |s, _, cx| s.fixture_pull_request_pane_width(640.0, cx))?;
                    detail.update(cx, |d, cx| d.fixture_select_tab(1, cx));
                    pause(cx, 700).await;
                    shot(cx, "06-code-loading")?;
                    pause(cx, 8000).await;
                    set_delay(0)?;
                    shot(cx, "07-code")?;
                    detail.update(cx, |d, cx| d.fixture_select_file(6, cx));
                    pause(cx, 500).await;
                    shot(cx, "08-code-jump")?;
                    // Expanded, the pane covers the board for code review.
                    window.update(cx, |s, _, cx| s.fixture_toggle_pull_request_pane_expand(cx))?;
                    pause(cx, 500).await;
                    shot(cx, "08b-code-expanded")?;
                    window.update(cx, |s, _, cx| s.fixture_toggle_pull_request_pane_expand(cx))?;
                    window.update(cx, |_, w, _| w.resize(size(px(760.), px(848.))))?;
                    pause(cx, 600).await;
                    shot(cx, "09-code-760")?;
                    window.update(cx, |_, w, _| w.resize(size(px(1320.), px(848.))))?;
                    detail.update(cx, |d, cx| d.fixture_select_tab(2, cx));
                    pause(cx, 800).await;
                    shot(cx, "10-activity")?;
                    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
                    detail.update(cx, |d, cx| d.fixture_select_tab(0, cx));
                    pause(cx, 800).await;
                    shot(cx, "11-summary-light")?;
                    detail.update(cx, |d, cx| d.fixture_select_tab(1, cx));
                    pause(cx, 800).await;
                    shot(cx, "12-code-light")?;
                    detail.update(cx, |d, cx| {
                        d.fixture_select_file(1, cx);
                        d.fixture_scroll_code(240.0, cx);
                    });
                    pause(cx, 500).await;
                    shot(cx, "12b-sticky-light")?;
                    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Dark, cx));
                    pause(cx, 500).await;
                    shot(cx, "12c-sticky-dark")?;
                    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
                    window.update(cx, |_, w, _| w.resize(size(px(600.), px(848.))))?;
                    detail.update(cx, |d, cx| d.fixture_select_tab(0, cx));
                    pause(cx, 800).await;
                    shot(cx, "13-summary-600-light")?;
                    Ok(())
                }
                .await;
                if let Err(error) = run {
                    eprintln!("pull request fixture failed: {error:#}");
                    *result.lock().unwrap() = Some(format!("{error:#}"));
                }
                let _ = window.update(cx, |_, w, _| w.remove_window());
                pause(cx, 100).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    if let Some(error) = failure.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}

/// `--canned`: the made-up pull requests' Summary and Activity, dark and light.
/// Avatars load from GitHub, so allow the network a few seconds.
async fn canned_run(
    window: gpui::WindowHandle<shell::Shell>,
    cx: &mut AsyncApp,
    shot: &dyn Fn(&mut AsyncApp, &str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let open = |cx: &mut AsyncApp, number: u64| {
        let url = format!("https://github.com/{}/pull/{number}", canned::REPOSITORY);
        window.update(cx, |_, w, cx| {
            w.dispatch_action(
                Box::new(pull_request_detail::OpenPullRequest(url, None)),
                cx,
            )
        })
    };
    pause(cx, 3000).await;
    open(cx, canned::SNYK)?;
    pause(cx, 5000).await;
    window.update(cx, |s, _, cx| s.fixture_toggle_pull_request_pane_expand(cx))?;
    pause(cx, 800).await;
    shot(cx, "20-snyk-summary")?;
    let detail = window
        .update(cx, |s, _, _| s.fixture_pull_request_detail())?
        .ok_or_else(|| anyhow::anyhow!("detail did not open"))?;
    // The merge method menu, as on GitHub.
    detail.update(cx, |d, cx| d.fixture_merge_menu(true, cx));
    pause(cx, 500).await;
    shot(cx, "20a-snyk-merge-menu")?;
    detail.update(cx, |d, cx| d.fixture_merge_menu(false, cx));
    // The merge card's second, confirming step.
    detail.update(cx, |d, cx| d.fixture_arm_merge(cx));
    pause(cx, 400).await;
    shot(cx, "20b-snyk-merge-confirm")?;
    // Blacksmith's banner at the end of the description, through GitHub.
    detail.update(cx, |d, cx| {
        d.fixture_disarm_merge(cx);
        d.fixture_scroll_summary(2000.0, cx);
    });
    pause(cx, 2500).await;
    shot(cx, "20c-snyk-description-banner")?;
    detail.update(cx, |d, cx| d.fixture_scroll_summary(-4000.0, cx));
    detail.update(cx, |d, cx| d.fixture_select_tab(2, cx));
    pause(cx, 2500).await;
    shot(cx, "21-snyk-activity")?;
    // The width of the window in the DAN-106 report.
    window.update(cx, |_, w, _| w.resize(size(px(1915.), px(1040.))))?;
    pause(cx, 800).await;
    shot(cx, "21b-snyk-activity-1915")?;
    window.update(cx, |_, w, _| w.resize(size(px(1320.), px(848.))))?;
    pause(cx, 300).await;
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
    pause(cx, 800).await;
    shot(cx, "22-snyk-activity-light")?;
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Dark, cx));
    window.update(cx, |_, w, _| w.resize(size(px(760.), px(848.))))?;
    pause(cx, 800).await;
    shot(cx, "23-snyk-activity-760")?;
    window.update(cx, |_, w, _| w.resize(size(px(1320.), px(848.))))?;
    open(cx, canned::INCOMPLETE)?;
    pause(cx, 4000).await;
    if let Some(detail) = window.update(cx, |s, _, _| s.fixture_pull_request_detail())? {
        detail.update(cx, |d, cx| d.fixture_select_tab(0, cx));
    }
    pause(cx, 800).await;
    shot(cx, "24-incomplete-summary")?;
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
    open(cx, canned::SNYK)?;
    pause(cx, 2000).await;
    if let Some(detail) = window.update(cx, |s, _, _| s.fixture_pull_request_detail())? {
        detail.update(cx, |d, cx| d.fixture_select_tab(0, cx));
    }
    pause(cx, 800).await;
    shot(cx, "25-snyk-summary-light")?;
    Ok(())
}

/// `--canned-board`: the board's readiness sort (T20).
async fn canned_board_run(
    window: gpui::WindowHandle<shell::Shell>,
    cx: &mut AsyncApp,
    shot: &dyn Fn(&mut AsyncApp, &str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    pause(cx, 3000).await;
    shot(cx, "30-board-updated")?;
    let board = window
        .update(cx, |s, _, _| s.fixture_pull_requests_page())?
        .ok_or_else(|| anyhow::anyhow!("board did not open"))?;
    board.update(cx, |b, cx| b.fixture_sort_menu(true, cx));
    pause(cx, 600).await;
    shot(cx, "31-sort-menu")?;
    board.update(cx, |b, cx| {
        b.fixture_sort_menu(false, cx);
        b.fixture_sort_by_readiness(true, cx);
    });
    pause(cx, 800).await;
    shot(cx, "32-board-closest-to-merging")?;
    board.update(cx, |b, cx| b.fixture_sort_by_readiness(false, cx));
    pause(cx, 800).await;
    shot(cx, "33-board-furthest-from-merging")?;
    cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
    board.update(cx, |b, cx| b.fixture_sort_by_readiness(true, cx));
    pause(cx, 800).await;
    shot(cx, "34-board-closest-light")?;
    Ok(())
}

fn which_gh() -> anyhow::Result<PathBuf> {
    let output = std::process::Command::new("sh")
        .args(["-c", "command -v gh"])
        .output()?;
    let path = String::from_utf8(output.stdout)?.trim().to_owned();
    anyhow::ensure!(!path.is_empty(), "gh is not installed");
    Ok(path.into())
}
