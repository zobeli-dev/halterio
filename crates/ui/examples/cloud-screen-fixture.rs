//! A Cloud computer's screen in the session side pane, inside a real shell
//! with a session on a Cloud computer. No engine and no edge.
//!
//! HALTERIO_CLOUD_SCREEN picks what shows: `stopped` (the default),
//! `starting`, `connecting`, `failed`, `elsewhere`, `window` (playing in a
//! window of its own), `link` (the browser's link field with a link that
//! didn't open), `missing` (a browser tab whose localhost page isn't found on
//! the computer; six seconds after it starts), `picker` (the surface
//! picker, with the two Cloud rows) or `live`, which plays the page in
//! HALTERIO_CLOUD_SCREEN_URL (a stream page from `boat desktop <id> --json`,
//! with `&overlay=0` before the `#`) in the pane's native web view.
//! HALTERIO_CLOUD_SCREEN_VIEW=browser shows the browser instead of the
//! desktop; HALTERIO_CLOUD_SCREEN_LIGHT uses the light theme.
//! `--capture <dir>` saves `<state>-<view>.png` there and quits; `live` is
//! captured from the screen after HALTERIO_CLOUD_SCREEN_WAIT_MS (default
//! 12000), because the stream is a native view.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use halterio_proto::ScreenView;
use halterio_ui::cloud_screen::Phase;
use halterio_ui::*;

const CHAT: &str = "cloud-screen-fixture";
const DEVICE: &str = "cloud-device";

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let what = std::env::var("HALTERIO_CLOUD_SCREEN").unwrap_or_else(|_| "stopped".into());
    let view = match std::env::var("HALTERIO_CLOUD_SCREEN_VIEW").as_deref() {
        Ok("browser") => ScreenView::Browser,
        _ => ScreenView::Desktop,
    };
    let url = std::env::var("HALTERIO_CLOUD_SCREEN_URL").ok();
    let wait = std::env::var("HALTERIO_CLOUD_SCREEN_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(12_000);
    let capture = std::env::args()
        .skip_while(|arg| arg != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        halterio_editor::init(cx);
        let settings = settings::UiSettings::default();
        settings.save(&data).unwrap();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(if std::env::var_os("HALTERIO_CLOUD_SCREEN_LIGHT").is_some() { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = halterio_proto::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(halterio_proto::WorkspaceScope::Local);
            s.local_device_id = Some("local".into());
            let now = chrono::Utc::now().to_rfc3339();
            s.devices = vec![
                serde_json::from_value(serde_json::json!({"id":"local","name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap(),
                serde_json::from_value(serde_json::json!({"id":DEVICE,"name":"Cloud computer","platform":"linux","lastSeenAt":now})).unwrap(),
            ];
            s.cloud_computer_devices.insert(DEVICE.into(), "Cloud computer".into());
            s.selected_chat = Some(CHAT.into()); s.selected_space = Some("project".into());
            s.auto_selected = true; s.chats_synced = true; s.spaces_synced = true;
            s.spaces = vec![serde_json::from_value(serde_json::json!({"id":"project","deviceId":DEVICE,"path":"/home/user/.halterio/repos/fieldnotes","createdAt":"2026-09-08T00:00:00Z"})).unwrap()];
            s.chats = vec![serde_json::from_value(serde_json::json!({"id":CHAT,"deviceId":DEVICE,"spaceId":"project","title":"Check the sign-up flow in the browser","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap()];
            s
        });
        let boot = EngineBootConfig { data_dir: data, ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.),px(30.)), size(px(1280.),px(800.))))),
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.),px(14.))) }),
            app_owns_titlebar_drag: true,
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        state.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |cx| {
            // After the first frame, once the shell has picked up the session.
            cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            let shown = what.clone();
            window.update(cx, |shell, window, cx| {
                if shown == "picker" {
                    shell.fixture_cloud_screen_picker(cx);
                    return;
                }
                if shown == "missing" {
                    shell.fixture_remote_page("http://localhost:5173/pricing", window, cx);
                    return;
                }
                let Some(screen) = shell.fixture_cloud_screen(view, window, cx) else {
                    eprintln!("the session isn't on a Cloud computer");
                    return;
                };
                screen.update(cx, |screen, cx| match (shown.as_str(), &url) {
                    ("live", Some(url)) => screen.fixture_play(url, window, cx),
                    ("live", None) => eprintln!("live needs HALTERIO_CLOUD_SCREEN_URL"),
                    (state, _) => {
                        // The shell's first frame tries to connect, and there
                        // is no engine: put the state under test back after it.
                        let phase = match state {
                            "starting" => Phase::Starting,
                            "connecting" => Phase::Connecting,
                            "elsewhere" | "window" => Phase::Elsewhere,
                            "failed" => Phase::Failed(
                                format!(
                                    "Couldn’t show the Cloud computer’s {}. The stream didn’t start in time. Try again in a minute.",
                                    view.as_str()
                                )
                                .into(),
                            ),
                            _ => Phase::Stopped,
                        };
                        let state_name = state.to_owned();
                        cx.spawn(async move |screen, cx| {
                            cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                            screen
                                .update(cx, |screen, cx| {
                                    if state_name == "window" {
                                        screen.fixture_set_elsewhere(
                                            halterio_ui::cloud_screen::Elsewhere::Window,
                                            cx,
                                        );
                                    }
                                    if state_name == "link" {
                                        screen.fixture_link(
                                            "http://localhost:5173/pricing",
                                            Some("Couldn’t open the link in the Cloud browser. The Cloud browser isn’t running yet. Open it, then try again."),
                                            cx,
                                        );
                                    }
                                    screen.fixture_set_phase(phase, cx)
                                })
                                .ok();
                        })
                        .detach();
                    }
                });
            }).ok();
            let Some(dir) = capture else { return };
            let live = what == "live";
            cx.background_executor().timer(std::time::Duration::from_millis(match what.as_str() {
                "live" => wait,
                "missing" => 7500,
                _ => 1500,
            })).await;
            let _ = std::fs::create_dir_all(&dir);
            let name = format!("{what}-{}.png", view.as_str());
            if live {
                // The stream is a native view: only the screen has it.
                #[cfg(target_os = "macos")]
                {
                    let number = cx.update(|_| {
                        let app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
                        app.keyWindow().or_else(|| app.mainWindow()).map(|w| w.windowNumber())
                    });
                    if let Some(number) = number {
                        let _ = std::process::Command::new("/usr/sbin/screencapture")
                            .args(["-x", "-o", "-l", &number.to_string()])
                            .arg(dir.join(&name))
                            .status();
                    }
                }
            } else {
                let window: gpui::AnyWindowHandle = window.into();
                let _ = window.update(cx, |_, w, cx| {
                    w.draw(cx).clear();
                    if let Ok(image) = w.render_to_image() {
                        image.save(dir.join(&name)).ok();
                    }
                });
            }
            cx.update(|cx| cx.quit());
        }).detach();
        cx.activate(true);
    });
    Ok(())
}
