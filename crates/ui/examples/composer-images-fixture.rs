//! The composer with pasted images, isolated: a wide, a tall and a square
//! picture as thumbnails above the input, cropped to fill, next to the chips
//! that name them. Hover a thumbnail for its remove button; click it for the
//! full-size preview. HALTERIO_PALETTE_LIGHT shows the light appearance.
//! Nothing is sent.
use gpui::{
    AppContext, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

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

/// A `width`×`height` diagonal gradient with a ring, so the crop is visible.
fn picture(width: u32, height: u32, seed: u8) -> gpui::Image {
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
        let ring = (((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt() * 14.0).sin() > 0.7;
        image::Rgba([
            (fx * 255.0) as u8 ^ seed,
            (fy * 200.0) as u8,
            if ring { 255 } else { 110 + seed / 2 },
            255,
        ])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode the fixture picture");
    gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.into_inner())
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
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
            app_menus::init(cx);
            let state = cx.new(|_| state::AppState::new());
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(820.), px(420.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    let composer = cx.new(|cx| composer::Composer::new(state, cx));
                    composer.update(cx, |composer, cx| {
                        composer.fixture_paste_images(
                            "Compare these layouts ",
                            vec![
                                picture(1600, 900, 0),
                                picture(600, 1400, 90),
                                picture(800, 800, 180),
                            ],
                            cx,
                        )
                    });
                    cx.new(|_| Fixture { composer })
                },
            )
            .expect("open the composer images fixture");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
    Ok(())
}
