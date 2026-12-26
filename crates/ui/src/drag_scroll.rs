//! Edge-proportional drag autoscroll.
//!
//! One step while the pointer is held outside a viewport. Speed grows with
//! the distance past the edge and is capped so crossing the boundary never
//! jumps by a whole viewport.

/// Signed scroll step for `pointer` against an inclusive viewport edge.
/// Zero while the pointer is inside. The cap is one text row (or another
/// caller-chosen maximum) per frame.
pub(crate) fn edge_delta(pointer: f32, start: f32, end: f32, cap: f32) -> f32 {
    let distance = if pointer < start {
        pointer - start
    } else if pointer > end {
        pointer - end
    } else {
        return 0.0;
    };
    let cap = cap.max(1.0);
    distance.signum() * (distance.abs() * 0.2).clamp(1.0, cap)
}

/// `current + delta` clamped to `0..=max`, or `None` when that is not a move.
pub(crate) fn next_offset(current: f32, delta: f32, max: f32) -> Option<f32> {
    if delta == 0.0 {
        return None;
    }
    let next = (current + delta).clamp(0.0, max.max(0.0));
    (next != current).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_delta_is_zero_inside_and_capped_outside() {
        assert_eq!(edge_delta(150.0, 100.0, 300.0, 22.0), 0.0);
        assert_eq!(edge_delta(90.0, 100.0, 300.0, 22.0), -2.0);
        assert_eq!(edge_delta(315.0, 100.0, 300.0, 22.0), 3.0);
        assert_eq!(edge_delta(-100.0, 100.0, 300.0, 22.0), -22.0);
        assert_eq!(edge_delta(500.0, 100.0, 300.0, 22.0), 22.0);
    }

    #[test]
    fn next_offset_moves_toward_the_pointer_and_stops_at_the_ends() {
        assert_eq!(next_offset(10.0, 4.0, 40.0), Some(14.0));
        assert_eq!(next_offset(10.0, -4.0, 40.0), Some(6.0));
        assert_eq!(next_offset(38.0, 8.0, 40.0), Some(40.0));
        assert_eq!(next_offset(40.0, 8.0, 40.0), None);
        assert_eq!(next_offset(2.0, -8.0, 40.0), Some(0.0));
        assert_eq!(next_offset(0.0, -8.0, 40.0), None);
        assert_eq!(next_offset(0.0, 8.0, 0.0), None);
        assert_eq!(next_offset(12.0, 0.0, 40.0), None);
    }
}
