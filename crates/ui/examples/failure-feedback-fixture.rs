//! Settings → General over a real engine and a temp profile, scrolled to the
//! Worktrees card: its "Credit Halterio in commits" row reads the engine's
//! commit credit, so it shows the co-author agents' commits get. On top, the
//! toast a failed Computer Use Stop shows (`computer_use_feed.rs`). No agent
//! runs and nothing is sent.
//!
//! Run with `HALTERIO_OPEN_ROUTE=settings/general`. `HALTERIO_PALETTE_LIGHT`
//! shows the light appearance; `--capture <dir>` saves
//! `failure-feedback.png` there and quits.
//!
//! `cargo run -p halterio-ui --example failure-feedback-fixture --features ui-fixture`
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_ui::*;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let core = runtime.block_on(async {
        halterio_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(halterio_engine::default_registry()),
            halterio_proto::HarnessId::ClaudeCode,
            None,
        )
    })?;
    // Crediting on, so the row shows what it adds (the app's engine wires
    // this up in `start`; `assemble` leaves it out).
    let credit = halterio_engine::commit_credit::CommitCredit::open(&temp.path().join("engine"), false);
    credit.set(true)?;
    core.registry.set_commit_credit(Arc::new(credit));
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
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            halterio_editor::init(cx);
            let settings = settings::UiSettings::default();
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
                if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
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
                    serde_json::from_value(json!({"id": device, "name": "This device",
                    "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(0.), px(0.)),
                            size(px(1200.), px(950.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
            cx.spawn(async move |cx| {
                let executor = cx.background_executor().clone();
                let wait = |ms: u64| executor.timer(Duration::from_millis(ms));
                wait(1500).await;
                // The Worktrees card sits at the bottom of General.
                let any: gpui::AnyWindowHandle = window.into();
                let _ = any.update(cx, |_, w, cx| {
                    let viewport = w.viewport_size();
                    for _ in 0..40 {
                        w.dispatch_event(
                            gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                                position: gpui::point(
                                    viewport.width / 2. + px(150.),
                                    viewport.height / 2.,
                                ),
                                delta: gpui::ScrollDelta::Lines(gpui::point(0., -10.)),
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                });
                cx.update(|cx| {
                    toast::error(cx, "Couldn\u{2019}t stop Computer Use. Try again.")
                });
                wait(1500).await;
                if let Some(dir) = &capture {
                    let _ = std::fs::create_dir_all(dir);
                    let file = dir.join("failure-feedback.png");
                    let saved = any
                        .update(cx, |_, w, cx| {
                            w.draw(cx).clear();
                            w.render_to_image()
                                .ok()
                                .is_some_and(|image| image.save(&file).is_ok())
                        })
                        .unwrap_or(false);
                    // Linux renderers can't read a frame back: grab the X
                    // display instead (ImageMagick, e.g. under Xvfb).
                    if !saved && std::env::var_os("DISPLAY").is_some() {
                        let _ = std::process::Command::new("import")
                            .args(["-window", "root"])
                            .arg(&file)
                            .status();
                    }
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
