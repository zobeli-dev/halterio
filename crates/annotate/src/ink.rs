//! Turning polled input into strokes and clicks, and the live ink the overlay
//! draws while recording.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::{Click, Display, Pt, Stroke};

/// Ink stays on screen this long after its stroke ends…
pub const HOLD: Duration = Duration::from_millis(650);
/// …then fades out over this long. Every stroke stays in the bundle.
pub const FADE: Duration = Duration::from_millis(650);
/// Strokes shorter than this (points) are a twitch, not a mark.
pub const MIN_STROKE: f32 = 6.0;
/// Pointer moves smaller than this (points) don't add a point.
const MIN_STEP: f32 = 1.5;

/// The ink's red, the same on screen and on keyframes (Scrawl's `#ff3b30`).
pub const RED: (u8, u8, u8) = (0xFF, 0x3B, 0x30);
/// Stroke width in points.
pub const WIDTH: f32 = 4.5;

/// `points` as the pen should draw them: first pulled toward the previous
/// point (a streamline filter, which takes the pointer's jitter out), then
/// through quadratic curves between midpoints, subdivided every few points.
/// After Scrawl's `smooth_ink_points`.
pub fn smooth(points: &[Pt]) -> Vec<Pt> {
    const STREAMLINE: f32 = 0.45;
    let lerp = |a: Pt, b: Pt, t: f32| Pt::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    let Some((&first, rest)) = points.split_first() else {
        return Vec::new();
    };
    let mut filtered = vec![first];
    for &p in rest {
        let prev = *filtered.last().unwrap();
        let next = lerp(prev, p, STREAMLINE);
        if prev.distance(next) >= 0.5 {
            filtered.push(next);
        }
    }
    // End where the pointer ended, not short of it.
    let last = *points.last().unwrap();
    match filtered.last_mut() {
        Some(end) if end.distance(last) < 0.5 => *end = last,
        _ => filtered.push(last),
    }
    if filtered.len() <= 2 {
        return filtered;
    }
    let mut curve = Vec::with_capacity(filtered.len() * 4);
    curve.push(filtered[0]);
    for i in 1..filtered.len() - 1 {
        let (prev, ctrl, next) = (filtered[i - 1], filtered[i], filtered[i + 1]);
        let a = lerp(prev, ctrl, 0.5);
        let b = if i + 1 == filtered.len() - 1 {
            next
        } else {
            lerp(ctrl, next, 0.5)
        };
        let steps = ((a.distance(ctrl) + ctrl.distance(b)) / 3.0).ceil().clamp(2.0, 8.0) as usize;
        for s in 0..steps {
            let u = s as f32 / steps as f32;
            let inv = 1.0 - u;
            curve.push(Pt::new(
                inv * inv * a.x + 2.0 * inv * u * ctrl.x + u * u * b.x,
                inv * inv * a.y + 2.0 * inv * u * ctrl.y + u * u * b.y,
            ));
        }
    }
    curve.push(*filtered.last().unwrap());
    curve
}

/// One stroke as the overlay sees it.
#[derive(Debug, Clone)]
pub struct LiveStroke {
    pub points: Vec<Pt>,
    /// `None` while it's being drawn.
    pub ended: Option<Instant>,
}

impl LiveStroke {
    /// 1 while drawn and held, falling to 0 over [`FADE`].
    pub fn opacity(&self, now: Instant) -> f32 {
        match self.ended {
            None => 1.0,
            Some(ended) => {
                let age = now.saturating_duration_since(ended);
                if age <= HOLD {
                    1.0
                } else {
                    1.0 - ((age - HOLD).as_secs_f32() / FADE.as_secs_f32()).min(1.0)
                }
            }
        }
    }
}

/// Live ink shared between the input thread and the overlay. `version`
/// changes whenever something visible does, so the overlay knows to redraw.
#[derive(Debug, Default)]
pub struct LiveInk {
    strokes: Mutex<Vec<LiveStroke>>,
    version: AtomicU64,
}

impl LiveInk {
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// Strokes still visible at `now` (finished ones that faded are dropped).
    pub fn visible(&self, now: Instant) -> Vec<LiveStroke> {
        let mut strokes = self.strokes.lock().unwrap_or_else(|e| e.into_inner());
        strokes.retain(|s| s.opacity(now) > 0.0);
        strokes.clone()
    }

    fn update(&self, f: impl FnOnce(&mut Vec<LiveStroke>)) {
        f(&mut self.strokes.lock().unwrap_or_else(|e| e.into_inner()));
        self.version.fetch_add(1, Ordering::AcqRel);
    }
}

/// What one input poll produced, besides updating the ink.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub clicked: Option<Click>,
    pub stroke_ended: Option<Stroke>,
}

/// Folds polled input into strokes and clicks on one display.
pub struct Tracker {
    display: Display,
    started: Instant,
    current: Option<Stroke>,
    was_down: bool,
}

impl Tracker {
    pub fn new(display: Display, started: Instant) -> Self {
        Self {
            display,
            started,
            current: None,
            was_down: true, // a button already down at the start isn't a click
        }
    }

    /// One poll: `global` is the pointer, `drawing` whether the pen is held.
    pub fn step(
        &mut self,
        now: Instant,
        global: Pt,
        primary_down: bool,
        drawing: bool,
        ink: &LiveInk,
    ) -> Step {
        let ms = now.saturating_duration_since(self.started).as_millis() as u64;
        let inside = self.display.contains(global);
        let at = self.display.local(global);
        let mut step = Step::default();
        if primary_down && !self.was_down && inside {
            step.clicked = Some(Click { at_ms: ms, at });
        }
        self.was_down = primary_down;

        if drawing && inside {
            match &mut self.current {
                Some(stroke) => {
                    if stroke
                        .points
                        .last()
                        .is_none_or(|last| last.distance(at) >= MIN_STEP)
                    {
                        stroke.points.push(at);
                        stroke.end_ms = ms;
                        ink.update(|strokes| {
                            if let Some(live) = strokes.last_mut() {
                                live.points.push(at);
                            }
                        });
                    }
                }
                None => {
                    self.current = Some(Stroke {
                        start_ms: ms,
                        end_ms: ms,
                        points: vec![at],
                    });
                    ink.update(|strokes| {
                        strokes.push(LiveStroke {
                            points: vec![at],
                            ended: None,
                        })
                    });
                }
            }
        } else if self.current.is_some() {
            step.stroke_ended = self.end(now, ink);
        }
        step
    }

    /// Ends the stroke in progress, if any; `None` when it was too short.
    pub fn end(&mut self, now: Instant, ink: &LiveInk) -> Option<Stroke> {
        let stroke = self.current.take()?;
        let keep = stroke.length() >= MIN_STROKE;
        ink.update(|strokes| {
            if let Some(live) = strokes.iter_mut().rev().find(|s| s.ended.is_none()) {
                live.ended = Some(now);
            }
            if !keep {
                strokes.retain(|s| s.ended != Some(now));
            }
        });
        keep.then_some(stroke)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display() -> Display {
        Display {
            id: 1,
            origin: Pt::new(100.0, 0.0),
            width: 800.0,
            height: 600.0,
            scale: 2.0,
        }
    }

    #[test]
    fn holding_the_pen_draws_a_stroke_in_display_space() {
        let start = Instant::now();
        let ink = LiveInk::default();
        let mut tracker = Tracker::new(display(), start);
        for i in 0..10 {
            let now = start + Duration::from_millis(10 * i);
            let step = tracker.step(
                now,
                Pt::new(200.0 + i as f32 * 5.0, 50.0),
                false,
                true,
                &ink,
            );
            assert_eq!(step, Step::default());
        }
        let v = ink.version();
        let step = tracker.step(
            start + Duration::from_millis(120),
            Pt::new(260.0, 50.0),
            false,
            false,
            &ink,
        );
        let stroke = step.stroke_ended.expect("a stroke");
        assert_eq!(stroke.points.first(), Some(&Pt::new(100.0, 50.0)));
        assert_eq!(stroke.points.len(), 10);
        assert_eq!(stroke.end_ms, 90);
        assert!(ink.version() > v);
        let visible = ink.visible(start + Duration::from_millis(200));
        assert_eq!(visible.len(), 1);
        assert!(visible[0].ended.is_some());
        // Faded away after hold + fade.
        assert!(
            ink.visible(start + Duration::from_millis(120) + HOLD + FADE)
                .is_empty()
        );
    }

    #[test]
    fn twitches_are_not_strokes() {
        let start = Instant::now();
        let ink = LiveInk::default();
        let mut tracker = Tracker::new(display(), start);
        tracker.step(start, Pt::new(200.0, 50.0), false, true, &ink);
        tracker.step(start, Pt::new(202.0, 50.0), false, true, &ink);
        let step = tracker.step(start, Pt::new(202.0, 50.0), false, false, &ink);
        assert_eq!(step.stroke_ended, None);
        assert!(ink.visible(start).is_empty());
    }

    #[test]
    fn presses_on_the_display_are_clicks_but_a_held_button_at_start_is_not() {
        let start = Instant::now();
        let ink = LiveInk::default();
        let mut tracker = Tracker::new(display(), start);
        assert_eq!(
            tracker
                .step(start, Pt::new(200.0, 50.0), true, false, &ink)
                .clicked,
            None
        );
        tracker.step(start, Pt::new(200.0, 50.0), false, false, &ink);
        let later = start + Duration::from_millis(1500);
        let click = tracker
            .step(later, Pt::new(300.0, 60.0), true, false, &ink)
            .clicked;
        assert_eq!(
            click,
            Some(Click {
                at_ms: 1500,
                at: Pt::new(200.0, 60.0)
            })
        );
        // Off the recorded display: not a click.
        tracker.step(later, Pt::new(10.0, 60.0), false, false, &ink);
        assert_eq!(
            tracker
                .step(later, Pt::new(10.0, 60.0), true, false, &ink)
                .clicked,
            None
        );
    }

    #[test]
    fn smoothing_takes_out_jitter_and_keeps_the_ends() {
        // A zigzag along a line: smoothed, it stays much closer to the line.
        let raw: Vec<Pt> = (0..40)
            .map(|i| Pt::new(i as f32 * 4.0, if i % 2 == 0 { 3.0 } else { -3.0 }))
            .collect();
        let smooth = smooth(&raw);
        assert_eq!(smooth.first(), raw.first());
        assert_eq!(smooth.last(), raw.last());
        let wobble = |pts: &[Pt]| pts[5..pts.len() - 5].iter().map(|p| p.y.abs()).fold(0.0, f32::max);
        assert!(wobble(&smooth) < wobble(&raw) / 2.0, "{}", wobble(&smooth));
        assert!(smooth.len() > raw.len());
        assert_eq!(super::smooth(&[]), Vec::<Pt>::new());
        assert_eq!(super::smooth(&raw[..1]), raw[..1].to_vec());
    }

    #[test]
    fn opacity_holds_then_fades() {
        let now = Instant::now();
        let s = LiveStroke {
            points: vec![],
            ended: Some(now),
        };
        assert_eq!(s.opacity(now + HOLD), 1.0);
        let mid = s.opacity(now + HOLD + FADE / 2);
        assert!((0.4..0.6).contains(&mid), "{mid}");
        assert_eq!(s.opacity(now + HOLD + FADE), 0.0);
    }
}
