//! Loaders: the working wings ([`wings`]), the generic ring spinner, upload
//! progress, and the boot splash content. All motion routes through
//! `crate::motion` pure helpers, so the math is unit-tested and these
//! elements are testable-by-compile.
//!
//! Every animated loader repaints from its own small cached view on the
//! shared, self-parking pulse clock, inside a fixed-size slot, so nothing
//! around it re-lays out. Reduced motion rests them (gpui `reduce_motion`);
//! the wings keep a gentle brightness cue under the system setting.

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EntityId, IntoElement, ParentElement,
    PathBuilder, Render, RenderOnce, SharedString, Styled, Window, canvas, div, point, px,
};

use crate::motion::{self, SPLASH_OUT, HALTERIO_PULSE};
use crate::theme::Theme;

mod wings;
pub use wings::{
    WING_COLS, WING_DOTS, WING_ROWS, WingTones, mono_tones, paint_wings, wing_glyph_size,
    wing_spinner, wing_spinner_mono, wing_spinner_square, wing_square_size,
};

/// A rounded fill that breathes on the halterio pulse clock between `floor` and
/// `peak` opacity, filling whatever positioned box it is placed in. Like [`pulse_dot`] it repaints from its own cached
/// view, so the surrounding chrome stays still.
pub fn pulse_glow(
    key: impl Into<SharedString>,
    radius: f32,
    tint: gpui::Hsla,
    floor: f32,
    peak: f32,
) -> impl IntoElement {
    PulseGlow {
        key: key.into(),
        style: GlowStyle {
            radius,
            tint,
            floor,
            peak,
        },
    }
}

#[derive(Clone, Copy, PartialEq)]
struct GlowStyle {
    radius: f32,
    tint: gpui::Hsla,
    floor: f32,
    peak: f32,
}

#[derive(IntoElement)]
struct PulseGlow {
    key: SharedString,
    style: GlowStyle,
}

impl RenderOnce for PulseGlow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = self.style;
        let view = window.with_global_id(self.key.into(), |id, window| {
            window.with_element_state(id, |previous: Option<Entity<PulseGlowView>>, _| {
                let view = previous.unwrap_or_else(|| cx.new(|_| PulseGlowView { style }));
                view.update(cx, |view, cx| {
                    if view.style != style {
                        view.style = style;
                        cx.notify();
                    }
                });
                (view.clone(), view)
            })
        });
        view.cached(gpui::StyleRefinement::default().size_full())
    }
}

struct PulseGlowView {
    style: GlowStyle,
}

impl Render for PulseGlowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let GlowStyle {
            radius,
            tint,
            floor,
            peak,
        } = self.style;
        let delta = motion::pulse_delta_slow(&HALTERIO_PULSE, cx.entity_id(), cx);
        // pulse_opacity spans 0.08..1; renormalise to 0..1 before mapping.
        let wave = (motion::pulse_opacity(delta) - 0.08) / 0.92;
        div()
            .size_full()
            .rounded(px(radius))
            .bg(tint)
            .opacity(motion::lerp(floor, peak, wave))
    }
}

/// Dashes around a [`ring_spinner`].
const SPIN_DASHES: usize = 12;
/// One full turn of a [`ring_spinner`].
const SPIN_PERIOD: std::time::Duration = std::time::Duration::from_millis(900);

/// The loading spinner for everything that isn't a session at work (those
/// keep the [`wing_spinner`]): a ring of short
/// dashes, brightest at the head and fading round to a gap at the tail,
/// turning clockwise. Only the dashes paint, so it sits on glass, washes and
/// images alike. It repaints from its own cached view, so the chrome around
/// it stays still; with reduced motion it rests.
pub fn ring_spinner(
    key: impl Into<SharedString>,
    diameter: f32,
    tint: gpui::Hsla,
) -> impl IntoElement {
    RingSpinner {
        key: key.into(),
        diameter,
        tint,
    }
}

#[derive(IntoElement)]
struct RingSpinner {
    key: SharedString,
    diameter: f32,
    tint: gpui::Hsla,
}

impl RenderOnce for RingSpinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (diameter, tint) = (self.diameter, self.tint);
        let view = window.with_global_id(self.key.into(), |id, window| {
            window.with_element_state(id, |previous: Option<Entity<RingSpinnerView>>, _| {
                let view =
                    previous.unwrap_or_else(|| cx.new(|_| RingSpinnerView { diameter, tint }));
                view.update(cx, |view, cx| {
                    if view.diameter != diameter || view.tint != tint {
                        view.diameter = diameter;
                        view.tint = tint;
                        cx.notify();
                    }
                });
                (view.clone(), view)
            })
        });
        view.cached(gpui::StyleRefinement::default().size(px(diameter)))
    }
}

struct RingSpinnerView {
    diameter: f32,
    tint: gpui::Hsla,
}

impl Render for RingSpinnerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = motion::spin_phase(cx.entity_id(), SPIN_PERIOD, cx).unwrap_or(0.0);
        let (diameter, tint) = (self.diameter, self.tint);
        div().size(px(diameter)).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let stroke = (diameter * 0.11).max(1.5);
                    let center = bounds.center();
                    let radius = diameter / 2.0 - stroke;
                    let slot = std::f32::consts::TAU / SPIN_DASHES as f32;
                    // The head leads at 12 o'clock plus the turn; each dash
                    // behind it is dimmer, the last few nearly gone.
                    let head = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * phase;
                    for age in 0..SPIN_DASHES {
                        let opacity = (1.0 - age as f32 / SPIN_DASHES as f32).powf(1.6);
                        if opacity < 0.04 {
                            continue;
                        }
                        let start = head - slot * age as f32 - slot * 0.62;
                        let end = head - slot * age as f32;
                        let at = |theta: f32| {
                            point(
                                center.x + px(radius * theta.cos()),
                                center.y + px(radius * theta.sin()),
                            )
                        };
                        let mut builder = PathBuilder::stroke(px(stroke));
                        builder.move_to(at(start));
                        for step in 1..=4 {
                            builder.line_to(at(start + (end - start) * step as f32 / 4.0));
                        }
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, tint.opacity(opacity));
                        }
                    }
                },
            )
            .size_full(),
        )
    }
}

/// Stroke width of [`upload_progress_ring`].
const RING_STROKE: f32 = 2.5;
/// Polyline segments for a full circle — plenty for a ≤40px ring.
const RING_SEGMENTS: f32 = 64.0;

/// Radial upload-progress ring with the percent centered — overlaid on a
/// sending echo's attachment thumbnail while its bytes cross the relay
/// (2026-08-18 "Sending… forever" report; the thumbnail is where the wait
/// visibly belongs). A faint full track plus a bright arc growing clockwise
/// from 12 o'clock; gpui paths have no arc primitive, so both are stroked
/// polylines. Fixed white-on-wash palette: the caller dims the image behind
/// it, which reads in both themes.
pub fn upload_progress_ring(percent: u8, diameter: f32) -> AnyElement {
    let ring = progress_arc(
        percent,
        diameter,
        gpui::hsla(0.0, 0.0, 1.0, 0.22),
        gpui::hsla(0.0, 0.0, 1.0, 0.95),
    );
    div()
        .relative()
        .size(px(diameter))
        .flex()
        .items_center()
        .justify_center()
        .child(ring)
        .child(
            div()
                .text_size(px(9.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(gpui::hsla(0.0, 0.0, 1.0, 0.95))
                .child(SharedString::from(format!("{percent}%"))),
        )
        .into_any_element()
}

/// [`upload_progress_ring`] without the percent, in the caller's colors: for
/// a spot too small to label, such as a sent chip's icon well.
pub fn upload_progress_arc(
    percent: u8,
    diameter: f32,
    track: gpui::Hsla,
    arc: gpui::Hsla,
) -> AnyElement {
    div()
        .relative()
        .size(px(diameter))
        .child(progress_arc(percent, diameter, track, arc))
        .into_any_element()
}

/// A faint full track plus an arc growing clockwise from 12 o'clock, filling
/// its parent.
fn progress_arc(
    percent: u8,
    diameter: f32,
    track: gpui::Hsla,
    arc: gpui::Hsla,
) -> gpui::Canvas<()> {
    let frac = f32::from(percent.min(100)) / 100.0;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = diameter / 2.0 - RING_STROKE;
            let mut paint_arc = |sweep: f32, color: gpui::Hsla| {
                if sweep <= 0.0 {
                    return;
                }
                let steps = ((RING_SEGMENTS * sweep).ceil() as usize).max(2);
                let at = |i: usize| {
                    // Clockwise from 12 o'clock.
                    let theta = -std::f32::consts::FRAC_PI_2
                        + std::f32::consts::TAU * sweep * (i as f32 / steps as f32);
                    point(
                        center.x + px(radius * theta.cos()),
                        center.y + px(radius * theta.sin()),
                    )
                };
                let mut builder = PathBuilder::stroke(px(RING_STROKE));
                builder.move_to(at(0));
                for i in 1..=steps {
                    builder.line_to(at(i));
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            };
            paint_arc(1.0, track);
            paint_arc(frac, arc);
        },
    )
    .absolute()
    .inset_0()
}

/// Full-window boot splash: the mark in colour over the app background, and
/// under it the working wings with a quiet status line (connecting can take
/// a few seconds on a first launch, long enough to look frozen without
/// motion). While `fading` it plays `splash-out` (150ms hold, then 0.5s
/// fade + 6px lift); the shell removes it once [`SPLASH_OUT`] has run its
/// course. (`_view` and `_cx` keep the inherited call shape in `shell.rs`.)
pub fn splash_overlay(theme: &Theme, fading: bool, _view: EntityId, _cx: &mut App) -> AnyElement {
    let content = div()
        .absolute()
        .inset_0()
        // Frosted glass, not the opaque page tone (user request): the boot
        // overlay reads like the rest of the chrome — the frost tint over
        // the blurred window background (opaque platforms get the surface
        // tone, since `glass()` collapses to it there).
        .bg(theme.glass())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(crate::brand_mark::brand_mark(56.0, theme))
        .child(
            div()
                .mt(px(24.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(Theme::SPACE_SM))
                // The square slot the transcript's working line uses.
                .child(wing_spinner_square("boot-splash-wings", 2.5, theme.glyph))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_faint)
                        .child(SharedString::from("Setting up Halterio environment")),
                ),
        );
    if fading {
        motion::splash_out("boot-splash-out", content).into_any_element()
    } else {
        content.into_any_element()
    }
}

// Compile-time proof the specs referenced here stay wired to the catalog.
const _: () = {
    assert!(SPLASH_OUT.delay_ms == 150);
    assert!(HALTERIO_PULSE.duration_ms == 2400);
};
