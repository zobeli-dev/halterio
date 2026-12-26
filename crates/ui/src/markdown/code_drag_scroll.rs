//! Horizontal autoscroll for a fenced code block during a text-selection drag.
//!
//! Each scrolling fence registers its [`gpui::ScrollHandle`] while it paints.
//! A drag held past the fence's left or right edge steps that handle; the
//! selection head is clamped to the revealed edge so the range grows with the
//! text that scrolls into view.

use std::cell::RefCell;

use gpui::{Bounds, Pixels, Point, ScrollHandle, point, px};

use crate::drag_scroll::{self, edge_delta};

/// One code line of travel per selection-scroll tick.
const CODE_DRAG_SCROLL_CAP: f32 = 18.0;

struct Fence {
    surface: u64,
    id: String,
    scroll: ScrollHandle,
}

thread_local! {
    static FENCES: RefCell<Vec<Fence>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn clear_surface(surface: u64) {
    FENCES.with(|fences| fences.borrow_mut().retain(|fence| fence.surface != surface));
}

pub(crate) fn clear_prefix(prefix: &str) {
    FENCES.with(|fences| {
        fences
            .borrow_mut()
            .retain(|fence| !fence.id.starts_with(prefix))
    });
}

#[cfg(test)]
pub(crate) fn clear_all() {
    FENCES.with(|fences| fences.borrow_mut().clear());
}

/// Remember a fence that painted this frame. `id` is the scroll element id
/// (`{row}-code{ix}`), unique within one surface.
pub(crate) fn register(surface: u64, id: impl AsRef<str>, scroll: ScrollHandle) {
    let id = id.as_ref().to_string();
    FENCES.with(|fences| {
        let mut fences = fences.borrow_mut();
        if let Some(existing) = fences
            .iter_mut()
            .find(|fence| fence.surface == surface && fence.id == id)
        {
            existing.scroll = scroll;
            return;
        }
        fences.push(Fence { surface, id, scroll });
    });
}

/// The fence whose vertical span contains the pointer, preferring one the
/// pointer is already inside horizontally.
fn fence_for_pointer(position: Point<Pixels>) -> Option<(Bounds<Pixels>, ScrollHandle)> {
    let surface = super::selection::anchor_surface();
    let y = f32::from(position.y);
    let x = f32::from(position.x);
    FENCES.with(|fences| {
        let mut best: Option<(Bounds<Pixels>, ScrollHandle, f32)> = None;
        for fence in fences.borrow().iter() {
            if fence.surface != surface {
                continue;
            }
            let bounds = fence.scroll.bounds();
            if f32::from(bounds.size.width) <= 1.0 || f32::from(bounds.size.height) <= 1.0 {
                continue;
            }
            let top = f32::from(bounds.top());
            let bottom = f32::from(bounds.bottom());
            if y < top || y > bottom {
                continue;
            }
            let left = f32::from(bounds.left());
            let right = f32::from(bounds.right());
            let outside = if x < left {
                left - x
            } else if x > right {
                x - right
            } else {
                0.0
            };
            if best.as_ref().is_none_or(|(_, _, best_outside)| outside < *best_outside) {
                best = Some((bounds, fence.scroll.clone(), outside));
            }
        }
        best.map(|(bounds, scroll, _)| (bounds, scroll))
    })
}

/// Keep the selection head on the revealed edge while the pointer is outside
/// a fence. Inside, or with no fence under the pointer, the point is unchanged.
///
/// Once the fence is already at that content end, the pointer is left alone.
/// The line's layout extends to the last glyph, which can sit past the
/// viewport when the step that arrived here was wider than the 12px padding.
pub(crate) fn clamp_drag_position(position: Point<Pixels>) -> Point<Pixels> {
    let Some((bounds, scroll)) = fence_for_pointer(position) else {
        return position;
    };
    let max = f32::from(scroll.max_offset().x).max(0.0);
    let current = (-f32::from(scroll.offset().x)).clamp(0.0, max);
    let left = bounds.left();
    let right = bounds.right();
    const END_EPS: f32 = 0.5;
    if position.x > right && current >= max - END_EPS {
        return position;
    }
    if position.x < left && current <= END_EPS {
        return position;
    }
    if position.x >= left && position.x <= right {
        return position;
    }
    point(
        position.x.clamp(left, (right - px(0.5)).max(left)),
        position.y,
    )
}

fn scroll_step(position: Point<Pixels>) -> Option<(ScrollHandle, f32)> {
    let (bounds, scroll) = fence_for_pointer(position)?;
    let delta = edge_delta(
        f32::from(position.x),
        f32::from(bounds.left()),
        f32::from(bounds.right()),
        CODE_DRAG_SCROLL_CAP,
    );
    let max = f32::from(scroll.max_offset().x).max(0.0);
    let current = (-f32::from(scroll.offset().x)).clamp(0.0, max);
    let next = drag_scroll::next_offset(current, delta, max)?;
    Some((scroll, next))
}

/// Whether a held pointer should keep the horizontal autoscroll loop running.
pub(crate) fn wants_scroll(position: Point<Pixels>) -> bool {
    scroll_step(position).is_some()
}

/// Move the fence under `position` toward the pointer. False when the pointer
/// is inside, no fence applies, or the offset is already at that end.
pub(crate) fn step(position: Point<Pixels>) -> bool {
    let Some((scroll, next)) = scroll_step(position) else {
        return false;
    };
    let offset = scroll.offset();
    scroll.set_offset(point(px(-next), offset.y));
    true
}
