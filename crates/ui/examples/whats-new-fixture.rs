//! What's new (IM6) on the bundled changelog. `--view` picks the screen:
//!
//! - `dialog` (default): the shell over a real engine and a temp profile,
//!   with "What’s new in <version>" open, forced the way a manual check
//!   would force it (`HALTERIO_WHATS_NEW`, default 0.6.0, or `--version`).
//! - `notes`: Settings → About on its own, scrolled to Release notes at
//!   `--version`'s release (default: the newest), opened as "Read the full
//!   notes" opens it.
//!   `--open-all` opens every release; `--bench` then scrolls the whole page
//!   in steps and prints the main-thread time each frame took to draw.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `whats-new-<view>.png` there and quits (on Linux, where gpui can't
//! read a frame back, take the X display instead, as `boat-builds` says).
//!
//! `cargo run -p halterio-ui --example whats-new-fixture --features ui-fixture -- --view notes`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::performance::{Figures, Performance};
use halterio_ui::whats_new::changelog::Version;
use halterio_ui::*;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn flag(name: &str) -> bool {
    std::env::args().any(|arg| arg == name)
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct NotesFixture {
    page: Entity<settings::about::AboutPage>,
}

impl Render for NotesFixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(self.page.clone())
    }
}

fn init_look(data: &std::path::Path, cx: &mut gpui::App) -> settings::UiSettings {
    gpui_tokio::init(cx);
    halterio_editor::init(cx);
    let settings = settings::UiSettings::default();
    settings::init(settings.clone(), data.to_path_buf(), cx);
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
    theme_library::init(data.to_path_buf(), cx);
    appearance::init(
        if std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some() {
            appearance::AppearanceMode::Light
        } else {
            appearance::AppearanceMode::Dark
        },
        settings.theme_selection.clone(),
        settings.accent.clone(),
        settings.surface.clone(),
        cx,
    );
    settings
}

/// Save the window as `file` (gpui's read-back, or the X display).
fn save(any: gpui::AnyWindowHandle, file: &std::path::Path, cx: &mut gpui::AsyncApp) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let saved = any
        .update(cx, |_, w, cx| {
            w.draw(cx).clear();
            w.render_to_image()
                .ok()
                .is_some_and(|image| image.save(file).is_ok())
        })
        .unwrap_or(false);
    if !saved {
        eprintln!("couldn't read the frame back; capture the display instead");
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    match argument("--view").as_deref().unwrap_or("dialog") {
        "notes" => notes(),
        _ => dialog(),
    }
}

fn notes() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let capture = argument("--capture").map(std::path::PathBuf::from);
    let focus = argument("--version").map(|v| Version::parse(&v).expect("--version"));
    let open_all = flag("--open-all");
    let bench = flag("--bench");
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            init_look(&data, cx);
            // Release notes start below the fold: open the page at the
            // newest release, or `--version`'s.
            if !bench {
                let version = focus.clone().unwrap_or_else(|| {
                    whats_new::changelog::history(
                        whats_new::changelog::bundled(),
                        &Version::running(),
                    )[0]
                    .version
                    .clone()
                });
                whats_new::focus_release_notes(version, cx);
            }
            let state = cx.new(|_| state::AppState::new());
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(860.), px(940.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let performance = cx.new(|_| {
                            Performance::fixed(state, Figures::default(), Vec::new(), false)
                        });
                        let page = cx.new(|cx| settings::about::AboutPage::new(performance, cx));
                        if open_all {
                            let notes = page.read(cx).release_notes().clone();
                            notes.update(cx, |notes, _| notes.open_all());
                        }
                        cx.new(|_| NotesFixture { page })
                    },
                )
                .expect("open the release notes fixture");
            cx.activate(true);
            let page = window
                .update(cx, |fixture, _, _| fixture.page.clone())
                .expect("fixture page");
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let any: gpui::AnyWindowHandle = window.into();
                if bench {
                    let scroll = cx.update(|cx| page.read(cx).page_scroll());
                    // Settle layout first.
                    for _ in 0..3 {
                        let _ = any.update(cx, |_, w, cx| w.draw(cx).clear());
                    }
                    let max = scroll.max_offset().y;
                    let mut times = Vec::new();
                    let mut y = px(0.);
                    while y <= max {
                        scroll.set_offset(gpui::point(px(0.), -y));
                        let start = Instant::now();
                        let _ = any.update(cx, |_, w, cx| w.draw(cx).clear());
                        times.push(start.elapsed().as_secs_f64() * 1000.0);
                        y += px(120.);
                    }
                    times.sort_by(f64::total_cmp);
                    let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
                    let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
                    println!(
                        "release notes scroll ({}): {} frames over {:.0} px, mean {:.2} ms, \
                         p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
                        if open_all {
                            "every release open"
                        } else {
                            "newest open"
                        },
                        times.len(),
                        f32::from(max),
                        mean,
                        at(0.5),
                        at(0.95),
                        at(1.0),
                    );
                }
                if let Some(dir) = &capture {
                    save(any, &dir.join("whats-new-notes.png"), cx);
                }
                if capture.is_some() || bench {
                    let _ = cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
    Ok(())
}

fn dialog() -> anyhow::Result<()> {
    let version = argument("--version").unwrap_or_else(|| "0.6.0".into());
    // The same knob a manual check uses.
    // SAFETY: set before any other thread starts.
    unsafe { std::env::set_var(whats_new::FORCE_ENV, &version) };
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
    let capture = argument("--capture").map(std::path::PathBuf::from);

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            let settings = init_look(&data, cx);
            whats_new::init(&data, cx);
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
                            size(px(1200.), px(860.)),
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
                cx.background_executor()
                    .timer(Duration::from_millis(2500))
                    .await;
                let open = window
                    .update(cx, |shell, _, _| shell.whats_new_open())
                    .unwrap_or(false);
                assert!(open, "the what's-new dialog didn't open for {version}");
                if let Some(dir) = &capture {
                    save(window.into(), &dir.join("whats-new-dialog.png"), cx);
                    let _ = cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
