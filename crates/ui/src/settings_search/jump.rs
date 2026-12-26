//! Jump to a setting: scroll its page to the row and highlight it briefly.
//!
//! Settings pages draw their rows by hand, so nothing knows where a row is
//! until it's drawn. [`start`] names the target; `widgets::row_title` and
//! `widgets::section_label` add an [`anchor`] while it's the target, which
//! records where the row landed and paints the highlight; and the page's
//! scroll rail ([`follow`], called by `popover::rail` and `widgets::rail`)
//! scrolls the page there on its next render. With no jump pending, the
//! hooks cost one thread-local read.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{AnyElement, Bounds, IntoElement as _, Pixels, ScrollHandle, Styled as _, px};

use crate::shell::SettingsSection;
use crate::theme::Theme;

/// How long a target that hasn't been drawn yet (a page still loading) stays
/// pending.
const PENDING: Duration = Duration::from_secs(3);
/// The highlight: fully on, then fading out.
const HOLD: Duration = Duration::from_millis(900);
const FADE: Duration = Duration::from_millis(700);
/// Where the row lands: this far below the top of the page's viewport.
const LAND_FRACTION: f32 = 0.3;
/// A row this far inside the viewport is left where it is.
const COMFORT: f32 = 48.0;

#[derive(Debug, Clone)]
struct Jump {
    page: SettingsSection,
    title: &'static str,
    started: Instant,
    /// Where the target was last drawn, in window coordinates.
    bounds: Option<Bounds<Pixels>>,
    /// When the target was first drawn: the highlight runs from here.
    seen: Option<Instant>,
    scrolled: bool,
    /// Fixtures: the highlight stays until [`cancel`].
    held: bool,
}

thread_local! {
    static JUMP: RefCell<Option<Jump>> = const { RefCell::new(None) };
}

/// Jump to `title` on `page` (open the page first).
pub fn start(page: SettingsSection, title: &'static str) {
    JUMP.with(|jump| {
        *jump.borrow_mut() = Some(Jump {
            page,
            title,
            started: Instant::now(),
            bounds: None,
            seen: None,
            scrolled: false,
            held: false,
        });
    });
}

/// Fixtures: keep the current jump's highlight on until [`cancel`], so a
/// screenshot taken seconds later still shows it.
#[doc(hidden)]
pub fn hold() {
    JUMP.with(|jump| {
        if let Some(jump) = jump.borrow_mut().as_mut() {
            jump.held = true;
        }
    });
}

/// Drop the current jump (Settings closed, another page picked).
pub fn cancel() {
    JUMP.with(|jump| jump.borrow_mut().take());
}

/// The page and title of the jump in progress.
pub fn current() -> Option<(SettingsSection, &'static str)> {
    JUMP.with(|jump| {
        let mut jump = jump.borrow_mut();
        if jump.as_ref().is_some_and(|j| expired(j, Instant::now())) {
            *jump = None;
        }
        jump.as_ref().map(|j| (j.page, j.title))
    })
}

fn expired(jump: &Jump, now: Instant) -> bool {
    if jump.held {
        return false;
    }
    match jump.seen {
        Some(seen) => now.duration_since(seen) > HOLD + FADE,
        None => now.duration_since(jump.started) > PENDING,
    }
}

/// The highlight's strength at `elapsed` since the row was first drawn.
fn strength(elapsed: Duration, reduced_motion: bool) -> f32 {
    if elapsed <= HOLD {
        1.0
    } else if elapsed >= HOLD + FADE {
        0.0
    } else if reduced_motion {
        1.0
    } else {
        1.0 - (elapsed - HOLD).as_secs_f32() / FADE.as_secs_f32()
    }
}

/// For `widgets::row_title` / `section_label`: while `title` is the jump's
/// target, an element to put behind the text (the parent must be
/// `relative`). `None` otherwise.
pub fn anchor(theme: &Theme, title: &str) -> Option<AnyElement> {
    current().filter(|(_, target)| *target == title)?;
    let accent = theme.accent;
    Some(
        gpui::canvas(
            |bounds, window, _| {
                let now = Instant::now();
                let (seen, held) = JUMP.with(|jump| {
                    let mut jump = jump.borrow_mut();
                    match jump.as_mut() {
                        Some(jump) => {
                            jump.bounds = Some(bounds);
                            (
                                Some(*jump.seen.get_or_insert(now)),
                                jump.held && jump.scrolled,
                            )
                        }
                        None => (None, false),
                    }
                });
                // The page renders again to scroll (its rail calls
                // `follow`) and to step the fade.
                if !held {
                    window.request_animation_frame();
                }
                seen.map(|seen| (seen, held))
            },
            move |bounds, seen, window, cx| {
                let Some((seen, held)) = seen else {
                    return;
                };
                let alpha = if held {
                    1.0
                } else {
                    strength(seen.elapsed(), crate::motion::reduced_motion(cx))
                };
                if alpha <= 0.0 {
                    return;
                }
                let band = Bounds::new(
                    gpui::point(bounds.origin.x - px(8.0), bounds.origin.y - px(4.0)),
                    gpui::size(bounds.size.width + px(16.0), bounds.size.height + px(8.0)),
                );
                window.paint_quad(
                    gpui::fill(band, accent.opacity(0.18 * alpha)).corner_radii(px(6.0)),
                );
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element(),
    )
}

/// Where to scroll `viewport` so `target` lands in view: the new y offset,
/// or `None` when it is already comfortably visible. Offsets are zero or
/// negative, as gpui keeps them.
fn landing(
    viewport: Bounds<Pixels>,
    target: Bounds<Pixels>,
    offset_y: f32,
    max_offset_y: f32,
) -> Option<f32> {
    let top = f32::from(viewport.origin.y);
    let height = f32::from(viewport.size.height);
    let target_top = f32::from(target.origin.y);
    let target_bottom = target_top + f32::from(target.size.height);
    if target_top >= top + COMFORT && target_bottom <= top + height - COMFORT {
        return None;
    }
    let delta = target_top - (top + height * LAND_FRACTION);
    Some((offset_y - delta).clamp(-max_offset_y.max(0.0), 0.0))
}

/// For the page scroll rails: scroll `scroll` once so the jump's target is
/// in view, when the target was drawn inside it.
pub fn follow(scroll: Option<&ScrollHandle>) {
    let Some(scroll) = scroll else {
        return;
    };
    let target = JUMP.with(|jump| {
        let jump = jump.borrow();
        let jump = jump.as_ref()?;
        (!jump.scrolled).then_some(jump.bounds?)
    });
    let Some(target) = target else {
        return;
    };
    let viewport = scroll.bounds();
    if viewport.size.height <= px(0.0)
        || target.origin.x < viewport.origin.x - px(1.0)
        || target.origin.x + target.size.width > viewport.origin.x + viewport.size.width + px(1.0)
    {
        return;
    }
    let offset = scroll.offset();
    if let Some(y) = landing(
        viewport,
        target,
        f32::from(offset.y),
        f32::from(scroll.max_offset().y),
    ) {
        scroll.set_offset(gpui::point(offset.x, px(y)));
    }
    JUMP.with(|jump| {
        if let Some(jump) = jump.borrow_mut().as_mut() {
            jump.scrolled = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(y: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(0.0), px(y)), gpui::size(px(100.0), px(h)))
    }

    #[test]
    fn a_row_below_the_fold_lands_a_third_down() {
        // Viewport 0..600, row at 1500 with the page unscrolled.
        let y = landing(rect(0.0, 600.0), rect(1500.0, 20.0), 0.0, 2000.0).unwrap();
        assert_eq!(y, -(1500.0 - 180.0));
    }

    #[test]
    fn a_visible_row_stays_and_the_offset_is_clamped() {
        assert_eq!(
            landing(rect(0.0, 600.0), rect(300.0, 20.0), 0.0, 2000.0),
            None
        );
        // Near the end of the page: no further than the page scrolls.
        assert_eq!(
            landing(rect(0.0, 600.0), rect(1500.0, 20.0), 0.0, 400.0),
            Some(-400.0)
        );
        // Above the viewport (scrolled past it): back up, never above 0.
        assert_eq!(
            landing(rect(0.0, 600.0), rect(-100.0, 20.0), -150.0, 2000.0),
            Some(0.0)
        );
    }

    #[test]
    fn the_highlight_holds_then_fades_and_reduced_motion_skips_the_fade() {
        assert_eq!(strength(Duration::ZERO, false), 1.0);
        let mid = HOLD + FADE / 2;
        assert!((strength(mid, false) - 0.5).abs() < 0.01);
        assert_eq!(strength(mid, true), 1.0);
        assert_eq!(strength(HOLD + FADE, false), 0.0);
        assert_eq!(strength(HOLD + FADE, true), 0.0);
    }

    #[test]
    fn a_jump_names_its_target_until_it_expires() {
        start(SettingsSection::Files, "Word wrap");
        assert_eq!(current(), Some((SettingsSection::Files, "Word wrap")));
        JUMP.with(|jump| {
            jump.borrow_mut().as_mut().unwrap().started = Instant::now() - PENDING * 2;
        });
        assert_eq!(current(), None);
        start(SettingsSection::Files, "Word wrap");
        cancel();
        assert_eq!(current(), None);
    }
}
