//! The ink overlay: a transparent, click-through window over the recorded
//! display that draws the live strokes, which hold and then fade. It's left
//! out of the recording; keyframes get the ink drawn in from the strokes.
//!
//! Strokes are drawn as Hex and Scrawl draw them: the pointer's samples
//! smoothed ([`halterio_annotate::ink::smooth`]) into one red line with
//! round joins and caps.
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, Context, IntoElement, PathBuilder, PathStyle, Render, StrokeOptions, Window, WindowHandle,
    canvas, div, point, prelude::*, px,
};
use halterio_annotate::ink::{self, LiveInk};
use halterio_annotate::{Display, Pt};
use lyon::tessellation::{LineCap, LineJoin};

pub(super) struct InkOverlay {
    ink: Arc<LiveInk>,
    /// Where the window's top-left sits on the display, in points.
    offset: (f32, f32),
    /// The display's top-left, in global points (Linux feeds the pointer
    /// from here on Wayland).
    #[cfg(target_os = "linux")]
    origin: Pt,
}

pub(super) fn open(
    display: Display,
    ink: Arc<LiveInk>,
    cx: &mut App,
) -> Option<WindowHandle<InkOverlay>> {
    cx.open_window(
        super::popup_options(display, super::whole(display)),
        |window, cx| {
            super::native::pass_through(window);
            let offset = super::native::cover_screen(window, display, cx);
            cx.new(|_| InkOverlay {
                ink,
                offset,
                #[cfg(target_os = "linux")]
                origin: display.origin,
            })
        },
    )
    .map_err(|e| tracing::warn!(error = %e, "Annotate couldn't open the ink overlay"))
    .ok()
}

fn pen() -> PathStyle {
    PathStyle::Stroke(
        StrokeOptions::default()
            .with_line_width(ink::WIDTH)
            .with_line_join(LineJoin::Round)
            .with_line_cap(LineCap::Round)
            .with_tolerance(0.05),
    )
}

impl Render for InkOverlay {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let strokes = self.ink.visible(now);
        let (dx, dy) = self.offset;
        // Keep redrawing while something fades.
        if strokes.iter().any(|s| s.ended.is_some()) {
            window.request_animation_frame();
        }
        let (r, g, b) = ink::RED;
        let red = (u32::from(r) << 24) | (u32::from(g) << 16) | (u32::from(b) << 8);
        let root = div().size_full();
        #[cfg(target_os = "linux")]
        let root =
            super::linux::take_pointer(root, Pt::new(self.origin.x + dx, self.origin.y + dy));
        root.child(
            canvas(
                move |_, _, _| strokes,
                move |bounds, strokes, window, _| {
                    for stroke in strokes {
                        let opacity = stroke.opacity(now);
                        if opacity <= 0.0 || stroke.points.is_empty() {
                            continue;
                        }
                        let at = |p: Pt| {
                            point(
                                bounds.origin.x + px(p.x - dx),
                                bounds.origin.y + px(p.y - dy),
                            )
                        };
                        let points = ink::smooth(&stroke.points);
                        let mut path = PathBuilder::default().with_style(pen());
                        path.move_to(at(points[0]));
                        if points.len() == 1 {
                            // A dot: a round cap on a hair-length line.
                            path.line_to(at(Pt::new(points[0].x + 0.1, points[0].y)));
                        }
                        for p in &points[1..] {
                            path.line_to(at(*p));
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, gpui::rgba(red | (opacity * 255.0) as u32));
                        }
                    }
                },
            )
            .size_full(),
        )
    }
}
