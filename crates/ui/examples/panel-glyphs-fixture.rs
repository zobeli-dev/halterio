//! The panel toggles (`icons::sidebar_glyph`, `icons::bottom_panel_glyph`)
//! through their open morph: each row steps `open` from 0 to 1, at the 16 px
//! the header draws them and at 48 px. Run it at a fractional display scale
//! (Windows at 125 % or 150 %) too: the open glyph must read as one solid
//! block, with no seam between the border, the panel and the divider.
//!
//! `cargo run -p halterio-ui --example panel-glyphs-fixture`
use gpui::{
    AppContext, Bounds, Context, Hsla, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use halterio_ui::*;

const STEPS: [f32; 6] = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];

struct Fixture;

fn row(size: f32, color: Hsla, glyph: impl Fn(f32, f32, Hsla) -> gpui::Div) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(size))
        .children(STEPS.iter().map(|&open| glyph(open, size, color)))
}

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().size_full().p(px(24.)).flex().flex_col().gap(px(16.));
        for (bg, fg) in [(0x1e1e1e, 0xa6a6a6), (0xffffff, 0x1c1c1e)] {
            let mut band = div()
                .bg(gpui::rgb(bg))
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(14.));
            let color: Hsla = gpui::rgb(fg).into();
            for size in [16.0, 48.0] {
                band = band
                    .child(row(size, color, |o, s, c| {
                        icons::sidebar_glyph(o, false, s, c)
                    }))
                    .child(row(size, color, |o, s, c| {
                        icons::sidebar_glyph(o, true, s, c)
                    }))
                    .child(row(size, color, icons::bottom_panel_glyph));
            }
            page = page.child(band);
        }
        page.bg(gpui::rgb(0x808080))
    }
}

fn main() {
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(640.), px(640.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Fixture),
            )
            .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}
