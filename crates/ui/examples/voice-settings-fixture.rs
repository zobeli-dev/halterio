//! Settings → Voice, isolated, with dictation on (the speech model as if
//! downloaded), filler removal on and a vocabulary (IM42).
//! `HALTERIO_VOICE_PROJECT` shows one project's vocabulary instead of the
//! list for every project; `HALTERIO_PALETTE_LIGHT` the light appearance;
//! `HALTERIO_VOICE_SCROLL=<px>` scrolls down (Read aloud, IM31);
//! `HALTERIO_VOICE_CLICK` turns Click to start and stop on.
//! `--capture <dir>` saves `voice-settings.png` there and quits (macOS, with
//! `--features "voice-settings-fixture ui-fixture"`).
//! Nothing records and no engine runs.
//!
//! `cargo run -p halterio-ui --example voice-settings-fixture --features voice-settings-fixture`
use gpui::{
    AnyView, AppContext, Bounds, Context, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

struct Fixture {
    page: AnyView,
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

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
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
            let page = voice_settings_fixture(cx);
            if std::env::var_os("HALTERIO_VOICE_CLICK").is_some() {
                settings::update(settings::SavePolicy::Immediate, cx, |s| {
                    s.dictation_click_to_talk = true
                });
            }
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(900.), px(1000.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Fixture { page }),
                )
                .expect("open the Voice fixture");
            cx.activate(true);
            if let Some(dir) = capture.clone() {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1200))
                        .await;
                    let _ = std::fs::create_dir_all(&dir);
                    let window: gpui::AnyWindowHandle = window.into();
                    let _ = window.update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        match w.render_to_image() {
                            Ok(image) => {
                                image.save(dir.join("voice-settings.png")).ok();
                            }
                            Err(error) => eprintln!("voice-settings-fixture: {error:#}"),
                        }
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    Ok(())
}
