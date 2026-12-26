//! Offscreen frames of the composer's compact→expanded flip, one PNG per
//! drawn frame: `composer-flip-frames OUTPUT_DIR [--default]`. Type one line,
//! then enough to wrap, and look at the frames around the flip. The flip only
//! exists with the one-line session composer; `--default` keeps the default
//! setting, where a session shows the two-row new-session box throughout.
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;
use std::time::Duration;

struct Fixture {
    composer: Entity<composer::Composer>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .flex()
            .flex_col()
            .justify_end()
            .child(self.composer.clone())
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("This fixture requires macOS")
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    let out = std::path::PathBuf::from(std::env::args().nth(1).expect("OUTPUT_DIR"));
    let one_line = std::env::args().nth(2).as_deref() != Some("--default");
    std::fs::create_dir_all(&out)?;
    let data = tempfile::tempdir()?;
    let native = gpui_platform::current_platform(true);
    let platform = gpui::bench_platform(
        Some(Box::new(gpui_platform::current_headless_renderer)),
        native.text_system(),
    );
    let executor = platform.background_executor();
    let handles = std::rc::Rc::new(std::cell::RefCell::new(None));
    let captured = handles.clone();
    let data_dir = data.path().to_path_buf();
    let app = gpui::Application::with_platform(platform)
        .with_assets(icons::Assets)
        .run_embedded(move |cx| {
            gpui_tokio::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.compact_session_composer = one_line;
            settings::init(settings.clone(), data_dir.clone(), cx);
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
            theme_library::init(data_dir.clone(), cx);
            appearance::init(
                appearance::AppearanceMode::Dark,
                settings.theme_selection,
                settings.accent,
                halterio_theme::SurfacePreference::Frosted,
                cx,
            );
            history::init(
                settings.git_history_columns.clone(),
                settings.git_history_column_widths.clone(),
                settings.git_history_column_order.clone(),
                settings.git_history_author_display,
                cx,
            );
            motion::init(settings.reduce_motion, settings.pause_animations_in_background, cx);
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.connection = halterio_proto::view::ConnectionStatus::Ready;
                state.selected_chat = Some("flip".into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id":"flip", "deviceId":"local", "spaceId":"project", "title":"Flip",
                        "archived":false, "createdAt":"2026-10-27T00:00:00Z",
                        "config":{"harness":"claude-code", "model":"claude-haiku-4-5", "reasoning":null, "sandbox":"workspace-write"}
                    }))
                    .unwrap(),
                ];
                state
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(0.), px(0.)),
                            size(px(760.), px(260.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let composer = cx.new(|cx| composer::Composer::new(state, cx));
                        cx.new(|_| Fixture { composer })
                    },
                )
                .unwrap();
            *captured.borrow_mut() = Some(window);
        });
    let window = handles.borrow_mut().take().unwrap();
    let dispatcher = executor.dispatcher().as_bench().unwrap();
    let mut frame = 0;
    let mut tick = |save: bool| -> anyhow::Result<()> {
        objc::rc::autoreleasepool(|| -> anyhow::Result<()> {
            app.update(|cx| {
                window
                    .update(cx, |_, window, cx| {
                        window.simulate_next_frame(cx);
                    })
                    .unwrap()
            });
            dispatcher.run_until_idle();
            if save {
                let image = app.update(|cx| {
                    window
                        .update(cx, |_, window, _| window.render_to_image())
                        .unwrap()
                })?;
                image.save(out.join(format!("{frame:03}.png")))?;
                frame += 1;
            }
            Ok(())
        })?;
        std::thread::sleep(Duration::from_millis(8));
        Ok(())
    };
    let set = |text: &str| {
        app.update(|cx| {
            window
                .update(cx, |fixture, _, cx| {
                    fixture
                        .composer
                        .update(cx, |composer, cx| composer.fixture_set_text(text, cx))
                })
                .unwrap()
        })
    };
    for _ in 0..60 {
        tick(false)?;
    }
    let line = "test a long line test a long linetest a long linetest a long linetest a long line";
    set(line);
    for _ in 0..30 {
        tick(false)?;
    }
    tick(true)?;
    set(&format!("{line} aaaaa aaaa"));
    for _ in 0..40 {
        tick(true)?;
    }
    app.update(|cx| cx.quit());
    Ok(())
}
