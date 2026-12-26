//! The wings' beat (docs/design/halterio-identity.md §6): the "an agent is
//! working" indicator drawn by `crate::loaders::wings`, the mark as a small
//! dot matrix whose wings fold toward the centre and open again.
//!
//! Dots do not move: a fold dims them from the wing tips inward
//! ([`wing_dot_light`]), down to a faint floor, so the matrix stays put and
//! the lit butterfly narrows. The fold is a raised cosine over [`WING_BEAT`]:
//! eased at both ends, no bounce, open at the start of every cycle. The beat
//! rides the shared pulse clock at 15 Hz, which is plenty for a fold this slow.
//!
//! Reduced motion keeps the cue the activity grids had: with the system's
//! reduced motion the wings stay open and only their brightness breathes on
//! the 2.4 s pulse; an explicit "reduce motion" and the background pause keep
//! them open and still (the rest state), with nothing scheduled.

use gpui::{App, EntityId};

use super::{
    EASE_IN_OUT, HALTERIO_PULSE, MotionSpec, MotionState, ReduceMotion, pulse_phase, pulse_wave,
    schedule_pulse_every,
};

/// One fold and back. Calm on purpose: it sits in peripheral vision all day.
pub const WING_BEAT: MotionSpec = MotionSpec::new(1400, EASE_IN_OUT);

/// How far from the centre the light reaches with the wings open, in wing
/// spans (the tip is at 1). Past 1 so the tips are fully lit.
pub const WING_REACH_OPEN: f32 = 1.2;

/// The reach at the deepest point of the fold: the middle stays lit, the
/// inner wing is half lit, the tips are dark.
pub const WING_REACH_FOLDED: f32 = 0.5;

/// How wide the edge of the light is, in wing spans. Wide enough that a dot
/// fades over a few frames instead of switching.
pub const WING_REACH_EDGE: f32 = 0.4;

/// The opacity an unlit dot keeps, so the matrix never disappears.
pub const WING_DOT_DIM: f32 = 0.16;

/// How much the brightness breathes under the system's reduced motion
/// (1.0 → 0.7 → 1.0 over 2.4 s).
pub const WING_GLOW_DEPTH: f32 = 0.3;

/// How folded the wings are at `phase` (0..1 of [`WING_BEAT`]): 0 open at the
/// start of the cycle, 1 fully folded half way, back to 0 at the end. A
/// raised cosine, so it eases into and out of both ends without overshoot.
pub fn wing_fold(phase: f32) -> f32 {
    pulse_wave(phase.rem_euclid(1.0))
}

/// How lit a dot is (0..1) at `fold`, `u` wing spans out from the centre
/// line (0 the middle, 1 the wing tip).
pub fn wing_dot_light(u: f32, fold: f32) -> f32 {
    let reach = WING_REACH_OPEN + (WING_REACH_FOLDED - WING_REACH_OPEN) * fold.clamp(0.0, 1.0);
    ((reach - u.abs()) / WING_REACH_EDGE + 0.5).clamp(0.0, 1.0)
}

/// The opacity of a dot that is `light` lit: [`WING_DOT_DIM`] to 1.
pub fn wing_dot_opacity(light: f32) -> f32 {
    WING_DOT_DIM + (1.0 - WING_DOT_DIM) * light.clamp(0.0, 1.0)
}

/// The wings' opacity under the system's reduced motion, at `phase` of the
/// 2.4 s pulse: full at rest, dimming gently to `1 - WING_GLOW_DEPTH`.
pub fn wing_glow(phase: f32) -> f32 {
    1.0 - WING_GLOW_DEPTH * pulse_wave(phase.rem_euclid(1.0))
}

/// What the wings show this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WingBeat {
    /// 0 open .. 1 folded; see [`wing_fold`].
    pub fold: f32,
    /// Opacity of the whole glyph; below 1 only under system reduced motion.
    pub opacity: f32,
}

impl WingBeat {
    /// Open and fully bright: the rest state.
    pub const REST: Self = Self {
        fold: 0.0,
        opacity: 1.0,
    };
}

/// This frame's beat, and keep `view` repainting on the pulse clock (15 Hz)
/// while it shows. Explicit "reduce motion" and the background pause return
/// [`WingBeat::REST`] and schedule nothing.
pub fn wing_beat(view: EntityId, cx: &mut App) -> WingBeat {
    let subtle = cx.reduce_motion();
    let animate = !subtle
        || cx.try_global::<MotionState>().is_some_and(|state| {
            state.preference == ReduceMotion::System
                && state.system
                && !(state.pause_in_background && !state.active)
        });
    if !animate {
        return WingBeat::REST;
    }
    schedule_pulse_every(view, 2, cx);
    if subtle {
        WingBeat {
            fold: 0.0,
            opacity: wing_glow(pulse_phase(&HALTERIO_PULSE, cx)),
        }
    } else {
        WingBeat {
            fold: wing_fold(pulse_phase(&WING_BEAT, cx)),
            opacity: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{PulseClock, apply};
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn the_wings_open_fold_and_open_again_without_overshoot() {
        assert!(close(wing_fold(0.0), 0.0), "open at the start");
        assert!(close(wing_fold(0.5), 1.0), "folded half way");
        assert!(close(wing_fold(1.0), 0.0), "open again");
        assert!(close(wing_fold(0.25), wing_fold(0.75)), "folds as it opens");
        assert!(close(wing_fold(1.3), wing_fold(0.3)), "periodic");
        assert!(close(wing_fold(-0.2), wing_fold(0.8)), "periodic below zero");
        let mut previous = wing_fold(0.0);
        for step in 1..=50 {
            let fold = wing_fold(step as f32 / 100.0);
            assert!(fold >= previous, "folds monotonically to the middle");
            assert!((0.0..=1.0).contains(&fold), "no overshoot: {fold}");
            previous = fold;
        }
        // Eased: the first and last tenth move much less than the middle.
        let start = wing_fold(0.05) - wing_fold(0.0);
        let middle = wing_fold(0.3) - wing_fold(0.25);
        assert!(start * 3.0 < middle, "starts gently: {start} vs {middle}");
    }

    #[test]
    fn a_fold_dims_the_dots_from_the_tips_inward() {
        // Open: every dot fully lit, tips included.
        for u in [0.0, 0.5, 1.0] {
            assert!(close(wing_dot_light(u, 0.0), 1.0), "open at {u}");
        }
        // Folded: the middle lit, the inner wing half lit, the tips dark.
        assert!(close(wing_dot_light(0.0, 1.0), 1.0));
        assert!(close(wing_dot_light(0.5, 1.0), 0.5));
        assert!(close(wing_dot_light(1.0, 1.0), 0.0));
        // Mirrored, and never brighter further out or further folded.
        assert_eq!(wing_dot_light(-0.5, 0.6), wing_dot_light(0.5, 0.6));
        for step in 0..=10 {
            let fold = step as f32 / 10.0;
            assert!(wing_dot_light(0.5, fold) >= wing_dot_light(1.0, fold));
            if step > 0 {
                let before = (step - 1) as f32 / 10.0;
                assert!(wing_dot_light(1.0, fold) <= wing_dot_light(1.0, before));
            }
        }
        assert_eq!(wing_dot_light(1.0, 2.0), wing_dot_light(1.0, 1.0), "clamped");
    }

    #[test]
    fn an_unlit_dot_stays_faintly_visible() {
        assert!(close(wing_dot_opacity(0.0), WING_DOT_DIM));
        assert!(close(wing_dot_opacity(1.0), 1.0));
        assert!((0.08..=0.25).contains(&WING_DOT_DIM));
    }

    #[test]
    fn the_period_is_calm() {
        let ms = WING_BEAT.duration_ms;
        assert!((1200..=1600).contains(&ms), "{ms} ms");
    }

    #[test]
    fn the_reduced_glow_is_gentle_and_rests_bright() {
        assert_eq!(wing_glow(0.0), 1.0);
        assert!(close(wing_glow(0.5), 1.0 - WING_GLOW_DEPTH));
        for step in 0..=20 {
            let glow = wing_glow(step as f32 / 20.0);
            assert!((1.0 - WING_GLOW_DEPTH - 1e-5..=1.0).contains(&glow));
        }
    }

    #[gpui::test]
    fn the_beat_honors_explicit_on_and_background_pause(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;

        cx.update(|cx| {
            for (preference, system, pause_in_background, active, animates) in [
                (ReduceMotion::On, false, false, true, false),
                (ReduceMotion::On, true, false, true, false),
                (ReduceMotion::System, true, true, false, false),
                (ReduceMotion::Off, true, true, false, false),
                (ReduceMotion::System, true, true, true, true),
                (ReduceMotion::System, true, false, false, true),
                (ReduceMotion::System, false, false, true, true),
                (ReduceMotion::Off, true, false, true, true),
            ] {
                cx.set_global(MotionState {
                    preference,
                    pause_in_background,
                    system,
                    active,
                });
                apply(cx);
                let view = cx.new(|_| ());
                let beat = wing_beat(view.entity_id(), cx);
                let leased = cx
                    .try_global::<PulseClock>()
                    .and_then(|clock| clock.leases.get(&view.entity_id()).map(|l| l.stride));
                let case =
                    format!("{preference:?}, system={system}, pause={pause_in_background}, active={active}");
                assert_eq!(leased.is_some(), animates, "{case}");
                if animates {
                    assert_eq!(leased, Some(2), "15 Hz: {case}");
                } else {
                    assert_eq!(beat, WingBeat::REST, "rests open: {case}");
                }
                if cx.reduce_motion() {
                    assert_eq!(beat.fold, 0.0, "never folds with reduced motion: {case}");
                }
            }
        });
    }
}
