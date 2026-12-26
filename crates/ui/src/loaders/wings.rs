//! The working wings (docs/design/halterio-identity.md §6): the mark as a
//! small dot matrix, two wings joined in the middle, that fold toward the
//! centre and open again. They mean "an agent is working" wherever one is:
//! the sidebar rows, the transcript's working line, the "Sending…" line,
//! chips, tabs and to-dos. Generic progress keeps [`super::ring_spinner`].
//!
//! Drawing: [`WING_DOTS`], round dots on a [`WING_COLS`] × [`WING_ROWS`] grid,
//! painted as quads snapped to device pixels so every dot is the same size
//! and the gaps stay open at any scale. Tones come from the theme's glyph
//! palette, light at the top and deep at the bottom.
//!
//! Motion: [`motion::wing_beat`] on the shared pulse clock. The dots stay
//! where they are; a fold dims them from the wing tips inward to a faint
//! floor ([`motion::wing_dot_light`]). See `motion::wings` for reduced motion
//! and the background pause (the rest state is every dot lit).

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EntityId, Hsla, IntoElement, ParentElement as _,
    Pixels, Render, RenderOnce, SharedString, Size, Styled as _, Window, canvas, div, fill, point,
    px, size,
};

use crate::motion::{self, WingBeat};
use crate::theme::GlyphPalette;

/// The wings' three tones, top to bottom (the theme's glyph palette).
pub type WingTones = [Hsla; 3];

/// Columns of the matrix; the middle one is the centre line.
pub const WING_COLS: usize = 5;
/// Rows of the matrix.
pub const WING_ROWS: usize = 5;

/// The mark in dots: the upper wings flare up and out, the bar joins them,
/// the lower wings taper in under it.
pub const WING_DOTS: [[bool; WING_COLS]; WING_ROWS] = {
    const X: bool = true;
    const O: bool = false;
    [
        [X, O, O, O, X],
        [X, X, O, X, X],
        [X, X, X, X, X],
        [X, X, O, X, X],
        [O, X, O, X, O],
    ]
};

/// A dot's diameter, as a fraction of the grid's pitch.
pub const WING_DOT_FILL: f32 = 0.75;

/// The slot of the wings at `cell_px`, the grid's pitch: 5 × 5 cells
/// (10 × 10 px in the sidebar's rows, where the pitch is 2 px).
pub fn wing_glyph_size(cell_px: f32) -> Size<Pixels> {
    size(px(cell_px * WING_COLS as f32), px(cell_px * WING_ROWS as f32))
}

/// The slot of the wings on a line of their own (the transcript's working
/// line and the "Sending…" line): the same matrix as [`wing_glyph_size`].
pub fn wing_square_size(cell_px: f32) -> Size<Pixels> {
    wing_glyph_size(cell_px)
}

/// The working wings at `cell_px` (the grid's pitch), in the glyph palette's
/// tones. `key` scopes the cached view; give each instance its own. (`_view`
/// and `_cx` keep the call shape of the loader they replaced.)
pub fn wing_spinner(
    key: impl Into<SharedString>,
    cell_px: f32,
    palette: GlyphPalette,
    _view: EntityId,
    _cx: &mut App,
) -> impl IntoElement {
    Wings {
        key: key.into(),
        size: wing_glyph_size(cell_px),
        tones: palette.rows(),
    }
}

/// [`wing_spinner`] in one colour, for spots where the palette would pull
/// focus (the sidebar's connection line) or sits on a plate (dictation).
/// (`_view` and `_cx` keep the old glyph's call shape, as in [`wing_spinner`].)
pub fn wing_spinner_mono(
    key: impl Into<SharedString>,
    cell_px: f32,
    tint: Hsla,
    _view: EntityId,
    _cx: &mut App,
) -> impl IntoElement {
    Wings {
        key: key.into(),
        size: wing_glyph_size(cell_px),
        tones: mono_tones(tint),
    }
}

/// The working wings for a line of their own (the transcript's working line
/// and the "Sending…" line).
pub fn wing_spinner_square(
    key: impl Into<SharedString>,
    cell_px: f32,
    palette: GlyphPalette,
) -> impl IntoElement {
    Wings {
        key: key.into(),
        size: wing_square_size(cell_px),
        tones: palette.rows(),
    }
}

/// One tint as three tones: the lower half a little lighter in weight.
pub fn mono_tones(tint: Hsla) -> WingTones {
    [tint, tint, tint.opacity(tint.a * 0.7)]
}

#[derive(IntoElement)]
struct Wings {
    key: SharedString,
    size: Size<Pixels>,
    tones: WingTones,
}

impl RenderOnce for Wings {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The beat notifies this small cached view, not the surface around
        // it, so cached siblings are reused while the wings move.
        let (slot, tones) = (self.size, self.tones);
        let view = window.with_global_id(self.key.into(), |id, window| {
            window.with_element_state(id, |previous: Option<Entity<WingsView>>, _| {
                let view = previous.unwrap_or_else(|| cx.new(|_| WingsView { tones }));
                view.update(cx, |view, cx| {
                    if view.tones != tones {
                        view.tones = tones;
                        cx.notify();
                    }
                });
                (view.clone(), view)
            })
        });
        view.cached(gpui::StyleRefinement::default().w(slot.width).h(slot.height))
    }
}

struct WingsView {
    tones: WingTones,
}

impl Render for WingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let beat = motion::wing_beat(cx.entity_id(), cx);
        let tones = self.tones;
        div().size_full().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| paint_wings(window, cx, bounds, tones, beat),
            )
            .size_full(),
        )
    }
}

/// The tone of `row`: light at the top, through mid, to deep at the bottom.
pub fn wing_row_tone(tones: WingTones, row: usize) -> Hsla {
    let [light, mid, deep] = tones;
    let t = row as f32 / (WING_ROWS - 1) as f32;
    if t <= 0.5 {
        motion::mix(light, mid, t * 2.0)
    } else {
        motion::mix(mid, deep, t * 2.0 - 1.0)
    }
}

/// How far column `col` is from the centre line, in wing spans (0..1).
pub fn wing_col_reach(col: usize) -> f32 {
    let centre = (WING_COLS - 1) as f32 / 2.0;
    (col as f32 - centre).abs() / centre
}

/// The matrix in device pixels at `cell_px` and `scale`: `(pitch, dot)`,
/// whole pixels, with at least one pixel of gap.
pub fn wing_dot_metrics(cell_px: f32, scale: f32) -> (f32, f32) {
    let pitch = (cell_px * scale).round().max(2.0);
    let dot = (cell_px * WING_DOT_FILL * scale).round().clamp(1.0, pitch - 1.0);
    (pitch, dot)
}

/// Paint the wings centred in `bounds` (laid out elsewhere, e.g. the
/// sidebar's slots; see `shell::sidebar_spinners`). The pitch is the slot's
/// height over [`WING_ROWS`].
pub fn paint_wings(
    window: &mut Window,
    _cx: &App,
    bounds: Bounds<Pixels>,
    tones: WingTones,
    beat: WingBeat,
) {
    let scale = window.scale_factor();
    let cell_px = f32::from(bounds.size.height) / WING_ROWS as f32;
    let (pitch, dot) = wing_dot_metrics(cell_px, scale);
    let width = pitch * (WING_COLS - 1) as f32 + dot;
    let height = pitch * (WING_ROWS - 1) as f32 + dot;
    // Device pixels, so the dots land on the pixel grid.
    let centre = bounds.center();
    let left = (f32::from(centre.x) * scale - width / 2.0).round();
    let top = (f32::from(centre.y) * scale - height / 2.0).round();
    for (row, dots) in WING_DOTS.iter().enumerate() {
        let tone = wing_row_tone(tones, row);
        for (col, lit) in dots.iter().enumerate() {
            if !lit {
                continue;
            }
            let light = motion::wing_dot_light(wing_col_reach(col), beat.fold);
            let alpha = motion::wing_dot_opacity(light) * beat.opacity.clamp(0.0, 1.0);
            let quad = Bounds::new(
                point(
                    px((left + col as f32 * pitch) / scale),
                    px((top + row as f32 * pitch) / scale),
                ),
                size(px(dot / scale), px(dot / scale)),
            );
            window.paint_quad(fill(quad, tone.opacity(tone.a * alpha)).corner_radii(px(dot / scale / 2.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_are_the_matrix_at_its_pitch() {
        // The sidebar's rows: 2 px pitch.
        assert_eq!(wing_glyph_size(2.0), size(px(10.0), px(10.0)));
        // The transcript's working line: 2.5 px pitch.
        assert_eq!(wing_square_size(2.5), size(px(12.5), px(12.5)));
    }

    #[test]
    fn the_mark_is_mirrored_and_joined_in_the_middle() {
        for row in WING_DOTS {
            let mut mirrored = row;
            mirrored.reverse();
            assert_eq!(row, mirrored, "mirrored about the centre line");
        }
        let centre = WING_COLS / 2;
        let bar: Vec<usize> = (0..WING_ROWS).filter(|&row| WING_DOTS[row][centre]).collect();
        assert_eq!(bar.len(), 1, "one bar joins the wings");
        assert!(WING_DOTS[bar[0]].iter().all(|&dot| dot), "the bar spans both wings");
        // Upper wings reach the tips, lower wings do not.
        assert!(WING_DOTS[0][0] && WING_DOTS[0][WING_COLS - 1]);
        assert!(!WING_DOTS[WING_ROWS - 1][0]);
        let count = WING_DOTS.iter().flatten().filter(|&&dot| dot).count();
        assert_eq!(count, 17);
    }

    #[test]
    fn dots_are_whole_pixels_with_a_gap_at_every_scale() {
        for cell_px in [2.0, 2.5, 3.0] {
            for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
                let (pitch, dot) = wing_dot_metrics(cell_px, scale);
                assert_eq!(pitch.fract(), 0.0);
                assert_eq!(dot.fract(), 0.0);
                assert!(dot >= 1.0 && pitch - dot >= 1.0, "{cell_px} at {scale}: {dot} of {pitch}");
                // Rounding the pitch up may push the matrix past its slot, by
                // less than a device pixel on each side (2.5 px at 1×: 14 in 12.5).
                let width = pitch * (WING_COLS - 1) as f32 + dot;
                assert!(width < cell_px * scale * WING_COLS as f32 + 2.0);
            }
        }
        // A Retina sidebar row: 3 px dots, 1 px gaps.
        assert_eq!(wing_dot_metrics(2.0, 2.0), (4.0, 3.0));
    }

    #[test]
    fn rows_run_light_to_deep_and_columns_out_from_the_middle() {
        let tones = crate::theme::Theme::dark().glyph.rows();
        assert_eq!(wing_row_tone(tones, 0), tones[0]);
        assert_eq!(wing_row_tone(tones, WING_ROWS - 1), tones[2]);
        assert_eq!(wing_col_reach(WING_COLS / 2), 0.0);
        assert_eq!(wing_col_reach(0), 1.0);
        assert_eq!(wing_col_reach(1), wing_col_reach(WING_COLS - 2));
    }

    #[test]
    fn mono_tones_keep_the_tint() {
        let tint = gpui::hsla(0.0, 0.0, 0.5, 1.0);
        let [a, b, c] = mono_tones(tint);
        assert_eq!(a, tint);
        assert_eq!(b, tint);
        assert!((c.a - 0.7).abs() < 1e-6);
    }
}
