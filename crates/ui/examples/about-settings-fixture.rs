//! Settings → About with its Performance section (plan item Q2), on made-up
//! numbers. `--state` picks them: `within` (default) is a working session
//! under budget with Claude Code, Codex and a terminal; `over` stays over
//! the memory budget; `measuring` is the page before its first reading.
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `about-<state>.png` there and quits. No engine runs and nothing is
//! sampled.
//!
//! `cargo run -p halterio-ui --example about-settings-fixture --features about-settings-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_proto::HarnessId;
use halterio_ui::performance::{Figures, Performance, Point, Row};
use halterio_ui::*;

const MIB: u64 = 1024 * 1024;

struct Fixture {
    page: Entity<settings::about::AboutPage>,
}

impl Render for Fixture {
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

fn row(label: &str, harness: Option<HarnessId>, processes: usize, mib: u64, cpu: f64) -> Row {
    Row {
        label: label.into(),
        harness,
        processes,
        memory_bytes: mib * MIB,
        cpu_percent: Some(cpu),
    }
}

fn numbers(state: &str) -> (Figures, Vec<Point>, bool) {
    match state {
        "measuring" => (Figures::default(), Vec::new(), false),
        "over" => {
            let figures = Figures {
                ui: Some(row("UI", None, 1, 228, 0.6)),
                engine: Some(row("Engine", None, 1, 84, 0.3)),
                harnesses: vec![row("Claude Code", Some(HarnessId::ClaudeCode), 2, 388, 0.0)],
                other: None,
                budgeted_memory: Some(312 * MIB),
                budgeted_cpu: Some(0.9),
            };
            // Climbing through the budget a little over two minutes ago.
            let history = (0..150)
                .map(|i| Point {
                    budgeted: (196 + i * 116 / 149) as u64 * MIB,
                })
                .collect();
            (figures, history, true)
        }
        _ => {
            let figures = Figures {
                ui: Some(row("UI", None, 1, 118, 1.8)),
                engine: Some(row("Engine", None, 1, 61, 0.7)),
                harnesses: vec![
                    row("Claude Code", Some(HarnessId::ClaudeCode), 3, 412, 4.2),
                    row("Codex", Some(HarnessId::Codex), 1, 186, 0.4),
                ],
                other: Some(row("Other processes", None, 2, 21, 0.0)),
                budgeted_memory: Some(179 * MIB),
                budgeted_cpu: Some(2.5),
            };
            // Ninety seconds of history so far: a session started streaming.
            let history = (0..45)
                .map(|i| Point {
                    budgeted: (168 + (i * 7 % 13)) as u64 * MIB,
                })
                .collect();
            (figures, history, false)
        }
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    let name = argument("--state").unwrap_or_else(|| "within".into());
    let capture = argument("--capture").map(std::path::PathBuf::from);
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
            // IM23's switch reads the updater; this one never finds anything
            // (nothing listens on port 9). `HALTERIO_FIXTURE_IDLE_RESTART`
            // shows it on, `HALTERIO_FIXTURE_SELF_UPDATING` as on an install
            // that updates itself (a dev build doesn't).
            app_update::AppUpdate::init("http://127.0.0.1:9".into(), data.clone(), cx);
            if std::env::var_os("HALTERIO_FIXTURE_IDLE_RESTART").is_some()
                && let Some(update) = app_update::AppUpdate::global(cx)
            {
                update.update(cx, |update, cx| update.fixture_idle_restart(true, cx));
            }
            let state = cx.new(|_| state::AppState::new());
            let (figures, history, over) = numbers(&name);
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
                        let performance =
                            cx.new(|_| Performance::fixed(state, figures, history, over));
                        let page =
                            cx.new(|cx| settings::about::AboutPage::new(performance.clone(), cx));
                        cx.new(|_| Fixture { page })
                    },
                )
                .expect("open the About fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let file = dir.join(format!("about-{name}.png"));
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        if let Ok(image) = w.render_to_image() {
                            image.save(&file).ok();
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            } else {
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
        });
    Ok(())
}
