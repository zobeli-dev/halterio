//! Settings → General → Power, isolated: "Keep this computer awake" (IM2).
//! `--state` picks the mode shown: `off` (default), `working` (While agents
//! work) or `always`. `--open` opens the menu. `HALTERIO_PALETTE_LIGHT` shows
//! the light appearance; `--capture <dir>` saves `keep-awake-<state>.png`
//! there and quits. No engine runs.
//!
//! `cargo run -p halterio-ui --example keep-awake-fixture --features keep-awake-fixture`
use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_engine::keep_awake::{KeepAwakeMode, KeepAwakeStatus};
use halterio_ui::*;

struct Fixture {
    card: Entity<settings::keep_awake::KeepAwakeCard>,
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(
                div()
                    .w_full()
                    .max_w(px(720.))
                    .mx_auto()
                    .px(px(24.))
                    .pt(px(8.))
                    .child(self.card.clone()),
            )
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
    let scene = argument("--state").unwrap_or_else(|| "off".into());
    let open = std::env::args().any(|arg| arg == "--open");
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
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| state::AppState::new());
            let mode = match scene.as_str() {
                "working" => KeepAwakeMode::WhileWorking,
                "always" => KeepAwakeMode::Always,
                _ => KeepAwakeMode::Off,
            };
            let status = KeepAwakeStatus {
                mode,
                supported: true,
                holding: mode == KeepAwakeMode::Always,
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(760.), px(if open { 380. } else { 180. })),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let card = cx.new(|cx| {
                            let mut card = settings::keep_awake::KeepAwakeCard::new(state, cx);
                            card.show_status(status, cx);
                            if open {
                                card.fixture_open_menu(cx);
                            }
                            card
                        });
                        cx.new(|_| Fixture { card })
                    },
                )
                .expect("open the keep-awake fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                let suffix = if open { "-open" } else { "" };
                let file = dir.join(format!("keep-awake-{scene}{suffix}.png"));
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
