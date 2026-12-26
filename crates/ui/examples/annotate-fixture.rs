//! Settings → Annotate (turned on) beside the capsule in each state:
//! recording, building, ready and failed. Nothing records and no engine runs.
//! `HALTERIO_PALETTE_LIGHT` shows the light appearance; on Linux,
//! `HALTERIO_ANNOTATE_WAYLAND` shows a Wayland desktop missing what Annotate
//! needs (no shortcuts portal, no releases, no layer-shell).
//!
//! `cargo run -p halterio-ui --example annotate-fixture --features annotate-fixture`
use gpui::{
    AnyView, AppContext, Bounds, Context, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use halterio_ui::*;

struct Fixture {
    page: AnyView,
    capsules: Vec<(AnyView, gpui::Size<gpui::Pixels>)>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .flex()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .child(div().w(px(820.)).h_full().child(self.page.clone()))
            .child(
                div()
                    .flex_1()
                    .p(px(24.))
                    .pt(px(80.))
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .children(self.capsules.iter().map(|(capsule, size)| {
                        div().w(size.width).h(size.height).child(capsule.clone())
                    })),
            )
    }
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
            let (page, capsules) = annotate::fixture(cx);
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(1320.), px(900.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Fixture { page, capsules }),
            )
            .expect("open the Annotate fixture");
            cx.activate(true);
        });
    Ok(())
}
