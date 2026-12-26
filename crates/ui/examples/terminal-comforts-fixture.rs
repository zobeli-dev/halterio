//! Terminal comforts (IM19), isolated: a terminal tab showing a build log,
//! with no engine and no shell behind it.
//!
//! `--scene find` (default) opens the find bar on "warning": every match in
//! the scrollback washed, the current one outlined, "N of M". `--scene link`
//! holds the link modifier over `src/main.rs:12:5`, a file that exists in the
//! fixture's working directory, so the path is underlined.
//!
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; `--capture <dir>`
//! saves `terminal-<scene>-<light|dark>.png` there and quits.
//!
//! `cargo run -p halterio-ui --example terminal-comforts-fixture --features terminal-comforts-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::*;

struct Fixture {
    panel: Entity<terminal::panel::TerminalPanel>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(self.panel.clone())
    }
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args();
    args.find(|arg| arg == name)?;
    args.next()
}

/// A `cargo build` with warnings, long enough that most of it is scrollback.
fn build_log() -> String {
    let mut out = String::from("\x1b[1;32m~/halterio\x1b[0m $ cargo build -p halterio-ui\r\n");
    for (ix, krate) in [
        "serde",
        "tokio",
        "gpui",
        "alacritty_terminal",
        "halterio-proto",
    ]
    .iter()
    .cycle()
    .take(60)
    .enumerate()
    {
        out.push_str(&format!(
            "\x1b[1;32m   Compiling\x1b[0m {krate} v0.{}.{}\r\n",
            ix % 9,
            ix % 4
        ));
        if ix % 17 == 3 {
            out.push_str(
                "\x1b[1;33mwarning\x1b[0m: unused import: `std::fmt`\r\n  \x1b[1;34m-->\x1b[0m src/lib.rs:3:5\r\n",
            );
        }
    }
    out.push_str("\x1b[1;33mwarning\x1b[0m: variable does not need to be mutable\r\n");
    out.push_str("  \x1b[1;34m-->\x1b[0m src/main.rs:12:5\r\n");
    out.push_str("   \x1b[1;34m|\x1b[0m\r\n");
    out.push_str("\x1b[1;34m12\x1b[0m \x1b[1;34m|\x1b[0m     let mut rows = Vec::new();\r\n");
    out.push_str("   \x1b[1;34m|\x1b[0m         \x1b[1;33m----^^^^\x1b[0m\r\n");
    out.push_str("\x1b[1;33mwarning\x1b[0m: `halterio-ui` (lib) generated 5 warnings\r\n");
    out.push_str("\x1b[1;32m    Finished\x1b[0m `dev` profile in 41.2s\r\n");
    out.push_str("See https://doc.rust-lang.org/cargo/ for more.\r\n");
    out.push_str("\x1b[1;32m~/halterio\x1b[0m $ ");
    out
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let work = temp.path().join("halterio");
    std::fs::create_dir_all(work.join("src"))?;
    std::fs::write(work.join("src/main.rs"), "fn main() {}\n")?;
    std::fs::write(work.join("src/lib.rs"), "use std::fmt;\n")?;
    let scene = argument("--scene").unwrap_or_else(|| "find".into());
    let light = std::env::var_os("HALTERIO_PALETTE_LIGHT").is_some();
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
                if light {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.selected_chat = Some("chat".into());
                s
            });
            let work = work.to_string_lossy().into_owned();
            let scene_name = scene.clone();
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(820.), px(420.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let panel = cx.new(|cx| {
                            let mut panel = terminal::panel::TerminalPanel::new(state, cx);
                            let key =
                                panel.fixture_terminal("chat", "zsh", build_log().as_bytes(), cx);
                            panel.fixture_set_cwd(key, &work);
                            panel.set_open(true, cx);
                            panel
                        });
                        cx.new(|_| Fixture { panel })
                    },
                )
                .expect("open the terminal comforts fixture");
            cx.activate(true);
            let panel = window
                .update(cx, |fixture, _, _| fixture.panel.clone())
                .expect("fixture window");
            let scene = scene_name.clone();
            cx.spawn(async move |cx| {
                // Let the first frame size the grid before acting on it.
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(600))
                    .await;
                let _ = window.update(cx, |_, window, cx| {
                    panel.update(cx, |panel, cx| {
                        if scene == "find" {
                            panel.open_find(window, cx);
                            panel.set_find_query("warning", cx);
                            println!("find: {}", panel.find_label(cx).unwrap_or_default());
                        } else if !panel.fixture_hover_text("src/main.rs:12:5", cx) {
                            eprintln!("link: the path is not on screen");
                        }
                    });
                });
            })
            .detach();
            if let Some(dir) = capture.clone() {
                let tone = if light { "light" } else { "dark" };
                let file = dir.join(format!("terminal-{scene_name}-{tone}.png"));
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(2000))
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
