//! Still frames of the working wings (docs/design/halterio-identity.md §6), to
//! judge their shape: `wing-frames <dir>` writes `wings-window.png`, the real
//! painter (`loaders::paint_wings`) at every slot size in use, at fold phases
//! 0, 0.125, 0.25, 0.375 and 0.5, on the dark and light shells, at the
//! display's scale (2× on a Retina Mac). Rendered with `render_to_image`.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, canvas, div, point, prelude::*, px, size};
use halterio_ui::*;

/// The slots in use: the matrix at pitches 2, 2.5 and 3.
const SLOTS: [(f32, f32); 3] = [(10.0, 10.0), (12.5, 12.5), (15.0, 15.0)];
const PHASES: [f32; 5] = [0.0, 0.125, 0.25, 0.375, 0.5];
const CELL: f32 = 24.0;

struct Frames;

impl Render for Frames {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let themes = [theme::Theme::dark(), theme::Theme::light()];
        div().flex().flex_row().children(themes.into_iter().map(|theme| {
            let tones = theme.glyph.rows();
            div()
                .w(px(CELL * PHASES.len() as f32))
                .h(px(CELL * SLOTS.len() as f32))
                .bg(theme.surface)
                .child(
                    canvas(|_, _, _| (), move |bounds, _, window, cx| {
                        for (row, (w, h)) in SLOTS.iter().enumerate() {
                            for (col, phase) in PHASES.iter().enumerate() {
                                let center = point(
                                    bounds.origin.x + px(CELL * (col as f32 + 0.5)),
                                    bounds.origin.y + px(CELL * (row as f32 + 0.5)),
                                );
                                let beat = motion::WingBeat { fold: motion::wing_fold(*phase), opacity: 1.0 };
                                loaders::paint_wings(window, cx, Bounds::centered_at(center, size(px(*w), px(*h))), tones, beat);
                            }
                        }
                    })
                    .size_full(),
                )
        }))
    }
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: wing-frames <dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(CELL * 2.0 * PHASES.len() as f32), px(CELL * SLOTS.len() as f32))))),
            ..Default::default()
        }, |_, cx| cx.new(|_| Frames)).unwrap();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            let any: gpui::AnyWindowHandle = window.into();
            let file = dir.join("wings-window.png");
            let _ = any.update(cx, |_, w, cx| {
                w.draw(cx).clear();
                match w.render_to_image() { Ok(image) => { image.save(&file).ok(); } Err(err) => eprintln!("capture failed: {err:#}") }
            });
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
