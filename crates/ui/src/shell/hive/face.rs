//! A bug's face (docs/design/hive.md §3): a 9 × 9 dot matrix seen from
//! above, mirrored about its centre line like the wing mark
//! (`loaders::wings`), in the species' own colour. It is still: a face never
//! moves, so it paints straight from its row's canvas.

use gpui::{
    Bounds, Hsla, IntoElement, Pixels, Styled as _, Window, canvas, div, fill, hsla, point, px,
    size,
};
use gpui::{ParentElement as _, prelude::FluentBuilder as _};
use halterio_proto::hive::{HiveBug, Species};

/// A bug's face: its species, in the hue the person picked for it (H18), else
/// the species' own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Face {
    pub species: Species,
    pub hue: Option<u16>,
}

impl Face {
    pub(crate) fn of(bug: &HiveBug) -> Self {
        Self {
            species: bug.species,
            hue: bug.hue,
        }
    }

    /// The face alone, at `pitch` px a cell: a square of nine cells.
    pub(crate) fn draw(self, pitch: f32) -> impl IntoElement + use<> {
        let side = px(pitch * FACE_CELLS as f32);
        let tones = self.tones(crate::theme::current_appearance().is_dark());
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint_face(window, bounds, self.species, tones),
        )
        .w(side)
        .h(side)
        .flex_none()
    }

    /// The face on its tile: a `side` px square in its colour, with `ring`
    /// drawn around it when it is the picked one.
    pub(crate) fn plate(self, side: f32, pitch: f32, ring: Option<Hsla>) -> gpui::Div {
        let tones = self.tones(crate::theme::current_appearance().is_dark());
        div()
            .flex_none()
            .size(px(side))
            .rounded(px((side * 0.25).round()))
            .bg(tones.plate)
            .flex()
            .items_center()
            .justify_center()
            .when_some(ring, |plate, ring| plate.border_2().border_color(ring))
            .child(self.draw(pitch))
    }

    fn tones(self, dark: bool) -> FaceTones {
        let tone = |c: halterio_proto::hive::Hsla| hsla(c.h / 360.0, c.s, c.l, c.a);
        let palette = halterio_proto::hive::face_palette_in(self.species, self.hue, dark);
        FaceTones {
            body: tone(palette.body),
            deep: tone(palette.deep),
            limb: tone(palette.limb),
            glow: tone(palette.glow),
            plate: tone(palette.plate),
        }
    }
}

impl From<Species> for Face {
    fn from(species: Species) -> Self {
        Self { species, hue: None }
    }
}

/// Columns and rows of the matrix; the middle column is the centre line.
pub(crate) const FACE_CELLS: usize = halterio_proto::hive::FACE_CELLS;

/// A dot's diameter, as a fraction of the grid's pitch (the wings' own).
const FACE_DOT_FILL: f32 = 0.75;

/// What one cell of a face is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dot {
    Off,
    /// The body.
    Body,
    /// Stripes and seams.
    Deep,
    /// Legs, wings and antennae.
    Limb,
    /// The firefly's light.
    Glow,
}

/// The left half of each row (`halterio_proto::hive::face_rows`, which the
/// web app and the phones draw from too).
const fn half_rows(species: Species) -> [&'static str; FACE_CELLS] {
    halterio_proto::hive::face_rows(species)
}

/// `species` as a full matrix: each half row mirrored about the centre line.
pub(crate) fn face_dots(species: Species) -> [[Dot; FACE_CELLS]; FACE_CELLS] {
    let mut dots = [[Dot::Off; FACE_CELLS]; FACE_CELLS];
    let centre = FACE_CELLS / 2;
    for (row, half) in half_rows(species).iter().enumerate() {
        for (col, mark) in half.bytes().take(centre + 1).enumerate() {
            let dot = match mark {
                b'X' => Dot::Body,
                b'x' => Dot::Deep,
                b'o' => Dot::Limb,
                b'G' => Dot::Glow,
                _ => Dot::Off,
            };
            dots[row][col] = dot;
            dots[row][FACE_CELLS - 1 - col] = dot;
        }
    }
    dots
}

/// The species' hue, in degrees.
#[cfg(test)]
fn hue(species: Species) -> f32 {
    halterio_proto::hive::face_hue(species)
}

/// A face's colours on the current appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FaceTones {
    body: Hsla,
    deep: Hsla,
    limb: Hsla,
    glow: Hsla,
    /// The tile the face sits on.
    pub plate: Hsla,
}

impl FaceTones {
    fn of(self, dot: Dot) -> Option<Hsla> {
        match dot {
            Dot::Off => None,
            Dot::Body => Some(self.body),
            Dot::Deep => Some(self.deep),
            Dot::Limb => Some(self.limb),
            Dot::Glow => Some(self.glow),
        }
    }
}

#[allow(dead_code)]
pub(crate) fn face_tones(species: Species, dark: bool) -> FaceTones {
    Face::from(species).tones(dark)
}

/// The matrix in device pixels at `cell_px` and `scale`: `(pitch, dot)`,
/// whole pixels, with at least one pixel of gap (as `loaders::wings`).
pub(crate) fn face_dot_metrics(cell_px: f32, scale: f32) -> (f32, f32) {
    let pitch = (cell_px * scale).round().max(2.0);
    let dot = (cell_px * FACE_DOT_FILL * scale)
        .round()
        .clamp(1.0, pitch - 1.0);
    (pitch, dot)
}

fn paint_face(window: &mut Window, bounds: Bounds<Pixels>, species: Species, tones: FaceTones) {
    let scale = window.scale_factor();
    let cell_px = f32::from(bounds.size.height) / FACE_CELLS as f32;
    let (pitch, dot) = face_dot_metrics(cell_px, scale);
    let span = pitch * (FACE_CELLS - 1) as f32 + dot;
    // Device pixels, so the dots land on the pixel grid.
    let centre = bounds.center();
    let left = (f32::from(centre.x) * scale - span / 2.0).round();
    let top = (f32::from(centre.y) * scale - span / 2.0).round();
    for (row, dots) in face_dots(species).iter().enumerate() {
        for (col, cell) in dots.iter().enumerate() {
            let Some(tone) = tones.of(*cell) else {
                continue;
            };
            let quad = Bounds::new(
                point(
                    px((left + col as f32 * pitch) / scale),
                    px((top + row as f32 * pitch) / scale),
                ),
                size(px(dot / scale), px(dot / scale)),
            );
            window.paint_quad(fill(quad, tone).corner_radii(px(dot / scale / 2.0)));
        }
    }
}

/// `species`' face at `pitch` px a cell, in its own colour ([`Face::draw`]).
#[allow(dead_code)]
pub(crate) fn face(species: Species, pitch: f32) -> impl IntoElement {
    Face::from(species).draw(pitch)
}

/// `species`' face on its tile, in its own colour ([`Face::plate`]).
pub(crate) fn face_plate(species: Species, side: f32, pitch: f32, ring: Option<Hsla>) -> gpui::Div {
    Face::from(species).plate(side, pitch, ring)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_face_is_a_mirrored_nine_by_nine_with_a_body() {
        for species in Species::ALL {
            for half in half_rows(species) {
                assert_eq!(half.len(), FACE_CELLS / 2 + 1, "{species:?}: {half}");
                assert!(half.bytes().all(|mark| b".XxoG".contains(&mark)), "{half}");
            }
            let dots = face_dots(species);
            for row in dots {
                let mut mirrored = row;
                mirrored.reverse();
                assert_eq!(
                    row, mirrored,
                    "{species:?} is mirrored about the centre line"
                );
            }
            let body = dots
                .iter()
                .flatten()
                .filter(|dot| **dot == Dot::Body)
                .count();
            // The moth is the slimmest: seven dots down its centre line.
            assert!(body >= 7, "{species:?} has a body to read at a glance");
        }
    }

    #[test]
    fn no_two_species_share_a_face_or_a_hue() {
        let faces: HashSet<String> = Species::ALL
            .into_iter()
            .map(|species| half_rows(species).concat())
            .collect();
        assert_eq!(faces.len(), Species::ALL.len());
        let mut hues: Vec<f32> = Species::ALL.into_iter().map(hue).collect();
        hues.sort_by(f32::total_cmp);
        assert!(
            hues.windows(2).all(|pair| pair[1] - pair[0] >= 20.0),
            "{hues:?}"
        );
    }

    #[test]
    fn only_the_firefly_glows() {
        for species in Species::ALL {
            let glows = face_dots(species)
                .iter()
                .flatten()
                .any(|dot| *dot == Dot::Glow);
            assert_eq!(glows, species == Species::Firefly, "{species:?}");
        }
    }

    #[test]
    fn dots_are_whole_pixels_with_a_gap_at_every_scale() {
        for cell_px in [3.0, 4.0, 8.0] {
            for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
                let (pitch, dot) = face_dot_metrics(cell_px, scale);
                assert_eq!(pitch.fract(), 0.0);
                assert_eq!(dot.fract(), 0.0);
                assert!(dot >= 1.0 && pitch - dot >= 1.0, "{cell_px} at {scale}");
            }
        }
        // A Retina sidebar row at 3 px a cell: 5 px dots, 1 px gaps.
        assert_eq!(face_dot_metrics(3.0, 2.0), (6.0, 5.0));
    }

    #[test]
    fn a_picked_hue_colours_the_face_and_its_tile() {
        for dark in [true, false] {
            let own = Face::from(Species::Ant);
            assert_eq!(own.tones(dark), face_tones(Species::Ant, dark));
            let tones = Face { hue: Some(210), ..own }.tones(dark);
            for tone in [tones.body, tones.deep, tones.limb, tones.plate] {
                assert!((tone.h - 210.0 / 360.0).abs() < 1e-4, "{tone:?}");
            }
        }
    }

    #[test]
    fn both_appearances_have_their_own_tones() {
        for species in Species::ALL {
            let (dark, light) = (face_tones(species, true), face_tones(species, false));
            assert!(
                dark.body.l > light.body.l,
                "{species:?}: lighter dots on dark"
            );
            assert!(dark.plate.a < 0.3 && light.plate.a < 0.3);
        }
    }
}
