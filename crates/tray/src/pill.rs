//! The notch pill's shape and motion, apart from AppKit (`notch.rs` draws it)
//! so it can be tested anywhere.
//!
//! The pill is a black band hung from the top edge of the screen: the notch
//! itself (black on black, so it reads as one shape) and a square "side" to
//! its right holding the working wings, with two small concave "ears" where
//! it meets the top edge, the way the notch's own corners flare into the menu
//! bar. Only the wings show — the dot matrix is the mark, so it says Halterio
//! on its own. On a screen without a notch the pill is just that side, in the
//! centre of the menu bar.
//!
//! The wings are the app's (`crates/ui/src/loaders/wings.rs`,
//! `motion/wings.rs`): the same 5 × 5 matrix, the same 1.4 s fold from the
//! tips inward, the same floor. Change them there first.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

/// The mark in dots (`loaders::WING_DOTS`).
pub const WING_DOTS: [[bool; 5]; 5] = {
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

/// One fold of the wings, in seconds (`motion::WING_BEAT`).
pub const WING_BEAT_SECS: f64 = 1.4;
/// One breath of the wings when they don't fold (reduced motion, or waiting
/// on the person), in seconds (the app's 2.4 s pulse).
pub const GLOW_SECS: f64 = 2.4;
/// How long the pill takes to grow out of the notch or fold back into it.
pub const REVEAL_SECS: f64 = 0.32;
/// How long the pill stays after the last agent stops, so a session that goes
/// idle between two turns doesn't make it blink.
pub const LINGER_SECS: f64 = 1.5;

/// Where things go, in points, for a screen whose notch (or menu bar) is
/// `height` tall and whose notch is `notch_width` wide (0 without one).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub notch_width: f64,
    pub height: f64,
    /// The width the pill adds to the right of the notch.
    pub side: f64,
    /// The concave corner where the pill meets the top edge.
    pub ear: f64,
    /// The pill's bottom corners.
    pub radius: f64,
    /// The wings' height.
    pub glyph: f64,
}

impl Layout {
    pub fn new(notch_width: f64, height: f64) -> Self {
        let height = height.max(18.0);
        Self {
            notch_width: notch_width.max(0.0),
            height,
            side: (height * 1.25).round(),
            ear: 6.0,
            radius: (height * 0.3).min(11.0).round(),
            glyph: (height * 0.5).round(),
        }
    }

    /// The window's width: the pill fully out, ears included. Its left edge
    /// is one ear left of the notch (or of the pill, without a notch).
    pub fn window_width(&self) -> f64 {
        self.notch_width + self.side + 2.0 * self.ear
    }

    /// The pill's left and right edges (ears excluded) in the window at
    /// `reveal` (0 hidden, 1 fully out): out of the notch's right edge, or
    /// from the centre where there's no notch.
    pub fn span(&self, reveal: f64) -> (f64, f64) {
        let grown = self.side * ease_out(reveal);
        if self.notch_width > 0.0 {
            (self.ear, self.ear + self.notch_width + grown)
        } else {
            let centre = self.ear + self.side / 2.0;
            (centre - grown / 2.0, centre + grown / 2.0)
        }
    }

    /// The wings' centre, from the window's left edge.
    pub fn wings_x(&self) -> f64 {
        self.ear + self.notch_width + self.side / 2.0
    }

    /// The wings' grid pitch and dot size at `scale` (device pixels per
    /// point), snapped so every dot is the same size with a gap between.
    pub fn wing_metrics(&self, scale: f64) -> (f64, f64) {
        let scale = scale.max(1.0);
        let pitch = ((self.glyph / 5.0) * scale).round().max(2.0);
        let dot = (pitch * 0.75).round().clamp(1.0, pitch - 1.0);
        (pitch / scale, dot / scale)
    }
}

/// How much of the wings show at `reveal`: none until the pill is half out,
/// so they never sit outside the black.
pub fn content_alpha(reveal: f64) -> f64 {
    ((reveal - 0.45) / 0.55).clamp(0.0, 1.0)
}

/// A cubic ease-out.
pub fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A raised cosine: 0 at the ends of the cycle, 1 halfway (`motion::pulse_wave`).
pub fn wave(phase: f64) -> f64 {
    (1.0 - (std::f64::consts::TAU * phase.rem_euclid(1.0)).cos()) / 2.0
}

/// How lit a dot in column `col` is at `fold` (0 open, 1 folded):
/// `motion::wing_dot_light` turned into an opacity with its floor.
pub fn dot_opacity(col: usize, fold: f64) -> f64 {
    const REACH_OPEN: f64 = 1.2;
    const REACH_FOLDED: f64 = 0.5;
    const EDGE: f64 = 0.4;
    const DIM: f64 = 0.16;
    let reach_from_centre = (col as f64 - 2.0).abs() / 2.0;
    let reach = REACH_OPEN + (REACH_FOLDED - REACH_OPEN) * fold.clamp(0.0, 1.0);
    let light = ((reach - reach_from_centre) / EDGE + 0.5).clamp(0.0, 1.0);
    DIM + (1.0 - DIM) * light
}

/// An sRGB colour, 0..1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub f64, pub f64, pub f64);

impl Rgb {
    const fn hex(hex: u32) -> Self {
        Self(
            ((hex >> 16) & 0xff) as f64 / 255.0,
            ((hex >> 8) & 0xff) as f64 / 255.0,
            (hex & 0xff) as f64 / 255.0,
        )
    }

    fn mix(self, other: Self, t: f64) -> Self {
        Self(
            self.0 + (other.0 - self.0) * t,
            self.1 + (other.1 - self.1) * t,
            self.2 + (other.2 - self.2) * t,
        )
    }
}

/// The wings' tones, top to bottom: periwinkle while agents work (Halterio
/// Dark's running colour, `#a5b4fc`), amber when one needs you (`#ff9f23`).
pub fn wing_tones(needs_you: bool) -> [Rgb; 3] {
    if needs_you {
        [Rgb::hex(0xffc46b), Rgb::hex(0xff9f23), Rgb::hex(0xe8820c)]
    } else {
        [Rgb::hex(0xc7d0fe), Rgb::hex(0xa5b4fc), Rgb::hex(0x8290f0)]
    }
}

/// The tone of `row`: light at the top, through mid, to deep at the bottom.
pub fn row_tone(tones: [Rgb; 3], row: usize) -> Rgb {
    let t = row as f64 / 4.0;
    if t <= 0.5 {
        tones[0].mix(tones[1], t * 2.0)
    } else {
        tones[1].mix(tones[2], t * 2.0 - 1.0)
    }
}

/// What the wings show `secs` into their animation: `(fold, opacity)`.
/// They fold while agents work; when one needs you, or the system asks for
/// less motion, they stay open and breathe instead.
pub fn wing_beat(secs: f64, needs_you: bool, reduce_motion: bool) -> (f64, f64) {
    if needs_you || reduce_motion {
        (0.0, 1.0 - 0.3 * wave(secs / GLOW_SECS))
    } else {
        (wave(secs / WING_BEAT_SECS), 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wings_are_the_apps() {
        let count = WING_DOTS.iter().flatten().filter(|&&dot| dot).count();
        assert_eq!(count, 17);
        for row in WING_DOTS {
            let mut mirrored = row;
            mirrored.reverse();
            assert_eq!(row, mirrored);
        }
    }

    #[test]
    fn a_fold_dims_the_tips_first_and_never_to_nothing() {
        assert!((dot_opacity(0, 0.0) - 1.0).abs() < 1e-9);
        assert!(
            (dot_opacity(2, 1.0) - 1.0).abs() < 1e-9,
            "the middle stays lit"
        );
        assert!(dot_opacity(0, 1.0) < dot_opacity(1, 1.0));
        assert!((dot_opacity(0, 1.0) - 0.16).abs() < 1e-9, "the floor");
    }

    #[test]
    fn the_pill_grows_out_of_the_notch() {
        // A 14" MacBook Pro: a 185 pt notch, 32 pt tall.
        let layout = Layout::new(185.0, 32.0);
        let (left, right) = layout.span(0.0);
        assert_eq!(right - left, 185.0, "hidden behind the notch");
        let (left, right) = layout.span(1.0);
        assert_eq!(left, layout.ear, "the left edge stays at the notch");
        assert_eq!(right + layout.ear, layout.window_width());
        assert!(layout.wings_x() > layout.ear + 185.0 && layout.wings_x() < right);
        assert_eq!(content_alpha(0.3), 0.0);
        assert_eq!(content_alpha(1.0), 1.0);
        // Without a notch the pill is just the wings' side, grown from its centre.
        let flat = Layout::new(0.0, 24.0);
        let (left, right) = flat.span(0.0);
        assert_eq!(left, right);
        assert_eq!(flat.span(1.0), (flat.ear, flat.ear + flat.side));
        assert_eq!(flat.wings_x(), flat.window_width() / 2.0);
    }

    #[test]
    fn wing_dots_are_whole_pixels_with_a_gap() {
        for height in [24.0, 32.0, 37.0] {
            for scale in [1.0, 2.0, 3.0] {
                let (pitch, dot) = Layout::new(185.0, height).wing_metrics(scale);
                let (pitch, dot) = (pitch * scale, dot * scale);
                assert!((pitch - pitch.round()).abs() < 1e-9);
                assert!((dot - dot.round()).abs() < 1e-9);
                assert!((pitch - dot).round() >= 1.0);
            }
        }
    }

    #[test]
    fn waiting_on_you_breathes_instead_of_folding() {
        assert_eq!(wing_beat(0.7, false, false).0, 1.0, "folded half way");
        let (fold, opacity) = wing_beat(1.2, true, false);
        assert_eq!(fold, 0.0);
        assert!((opacity - 0.7).abs() < 1e-9);
        assert_eq!(wing_beat(0.7, false, true).0, 0.0);
    }
}
