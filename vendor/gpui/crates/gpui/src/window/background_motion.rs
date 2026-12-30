//! Halterio: how much a window nobody is working in draws.
//!
//! A window that is open but not the active one keeps its frame clock on Windows and on X11
//! even when other windows cover it, so one repeating animation redraws it for as long as it
//! runs. In such a window an animation moves in slow steps instead, a one-time animation is
//! drawn at its end, and what really changed is drawn a few times a second. Pointer or keyboard
//! input, and resizing, count as somebody working in it, and so does opening it: it is drawn before
//! the system makes it the active one. Popups (which are never active, yet
//! always in view) keep the ordinary pace.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use collections::FxHashSet;
use gpui_util::ResultExt;
use scheduler::Instant;

use super::Window;
use crate::{App, EntityId, Task, WindowKind};

/// How often an animation moves in a window nobody is working in: enough that a window in view
/// on a second display doesn't look frozen.
pub const BACKGROUND_ANIMATION_STEP: Duration = Duration::from_millis(333);

/// The shortest time between two frames of such a window, whatever asks for them.
const BACKGROUND_FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// The same for a popup, and for an inactive window somebody points at or scrolls.
const INACTIVE_FRAME_INTERVAL: Duration = Duration::from_micros(33_333);

/// How long after input a window still counts as worked in.
const ATTENTION: Duration = Duration::from_secs(1);

pub(super) type SteppedViews = Rc<RefCell<FxHashSet<EntityId>>>;

/// Whether anybody is working in a window. Shared with its frame callback.
#[derive(Clone)]
pub(super) struct Attention {
    active: Rc<Cell<bool>>,
    last_input: Rc<Cell<Option<Instant>>>,
    popup: bool,
}

impl Attention {
    pub(super) fn new(kind: &WindowKind, active: Rc<Cell<bool>>, opened: Instant) -> Self {
        Self {
            active,
            last_input: Rc::new(Cell::new(Some(opened))),
            popup: !matches!(
                kind,
                WindowKind::Normal | WindowKind::Floating | WindowKind::Dialog
            ),
        }
    }

    pub(super) fn record_input(&self, now: Instant) {
        self.last_input.set(Some(now));
    }

    pub(super) fn in_background(&self, now: Instant) -> bool {
        !self.active.get()
            && !self.popup
            && self
                .last_input
                .get()
                .is_none_or(|at| now.saturating_duration_since(at) >= ATTENTION)
    }

    /// The shortest time between two frames while the window is inactive. `None`: draw at once.
    /// `requested` is a frame somebody asked for (an animation, the platform), `dirty` changed
    /// content.
    pub(super) fn inactive_interval(
        &self,
        now: Instant,
        requested: bool,
        forced: bool,
        dirty: bool,
    ) -> Option<Duration> {
        if self.in_background(now) && !forced {
            (requested || dirty).then_some(BACKGROUND_FRAME_INTERVAL)
        } else {
            requested.then_some(INACTIVE_FRAME_INTERVAL)
        }
    }
}

/// The views whose animation takes its next step when `timer` fires.
#[derive(Default)]
pub(super) struct AnimationSteps {
    views: SteppedViews,
    timer: Option<Task<()>>,
    /// The frame being drawn belongs to a window nobody is working in.
    drawing: bool,
}

impl App {
    /// For an animation clock of the app's own: while a window nobody is working in is drawn,
    /// registers `view` for the window's next slow step ([`BACKGROUND_ANIMATION_STEP`]) and
    /// returns `true`. `false`: the window is worked in, so the clock keeps its pace.
    pub fn request_animation_step(&self, view: EntityId) -> bool {
        let Some(views) = &self.stepped_views else {
            return false;
        };
        views.borrow_mut().insert(view);
        true
    }
}

impl Window {
    /// Whether the frame being drawn belongs to a window nobody is working in, where animations
    /// move in slow steps and one-time animations are drawn at their end.
    pub fn draws_in_background(&self) -> bool {
        self.animation_steps.drawing
    }

    pub(super) fn begin_background_draw(&mut self, cx: &mut App) {
        self.animation_steps.drawing = self.attention.in_background(cx.background_executor().now());
        cx.stepped_views = self
            .animation_steps
            .drawing
            .then(|| self.animation_steps.views.clone());
    }

    pub(super) fn end_background_draw(&mut self, cx: &mut App) {
        self.animation_steps.drawing = false;
        cx.stepped_views = None;
        if self.animation_steps.timer.is_none() && !self.animation_steps.views.borrow().is_empty() {
            self.schedule_animation_step(cx);
        }
    }

    /// The step for an animation drawn in the background; `false` when it isn't.
    pub(super) fn step_animation(&self, view: EntityId) -> bool {
        if self.animation_steps.drawing {
            self.animation_steps.views.borrow_mut().insert(view);
        }
        self.animation_steps.drawing
    }

    /// The window is redrawn whole on activation, which starts its animations again.
    pub(super) fn forget_animation_steps(&mut self) {
        self.animation_steps.timer = None;
        self.animation_steps.views.borrow_mut().clear();
    }

    fn schedule_animation_step(&mut self, cx: &mut App) {
        let handle = self.handle;
        self.animation_steps.timer = Some(cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(BACKGROUND_ANIMATION_STEP)
                .await;
            handle
                .update(cx, |_, window, cx| window.take_animation_step(cx))
                .log_err();
        }));
    }

    fn take_animation_step(&mut self, cx: &mut App) {
        // Nothing of the window is on screen: look again later instead of drawing.
        if self.platform_window.is_concealed() {
            self.schedule_animation_step(cx);
            return;
        }
        self.animation_steps.timer = None;
        let views = self.animation_steps.views.take();
        for view in views {
            cx.notify(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc, time::Duration};

    use crate::{
        Animation, AnimationExt as _, AppContext as _, Context, IntoElement, MouseMoveEvent,
        ParentElement as _, PlatformInput, Render, Styled as _, TestAppContext, Window, div, px,
    };

    const TICK: Duration = Duration::from_millis(8);

    struct Loader {
        renders: Rc<Cell<usize>>,
        once: bool,
        last: Rc<Cell<f32>>,
    }

    impl Render for Loader {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let last = self.last.clone();
            let animation = Animation::new(Duration::from_secs(1));
            div().child(div().size(px(4.)).with_animation(
                "loader",
                if self.once {
                    animation
                } else {
                    animation.repeat()
                },
                move |el, t| {
                    last.set(t);
                    el.opacity(t)
                },
            ))
        }
    }

    /// Two seconds of a 120 Hz display; how often the view was drawn.
    fn two_seconds(
        cx: &mut TestAppContext,
        window: crate::AnyWindowHandle,
        renders: &Cell<usize>,
        mut each: impl FnMut(&mut Window, &mut crate::App, usize),
    ) -> usize {
        let before = renders.get();
        for tick in 0..250 {
            cx.update_window(window, |_, window, cx| {
                each(window, cx, tick);
                window.simulate_next_frame(cx);
            })
            .unwrap();
            cx.background_executor.advance_clock(TICK);
            cx.run_until_parked();
        }
        renders.get() - before
    }

    #[crate::test]
    fn an_animation_moves_in_slow_steps_while_the_window_is_inactive(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let last = Rc::new(Cell::new(0.0));
        let window = cx.add_window(|_, _| Loader {
            renders: renders.clone(),
            once: false,
            last: last.clone(),
        });
        cx.run_until_parked();
        // It was just opened: its first second is at full pace.
        let opened = two_seconds(cx, window.into(), &renders, |_, _, _| {});
        assert!((100..=140).contains(&opened), "{opened} frames");
        let inactive = two_seconds(cx, window.into(), &renders, |_, _, _| {});
        assert!((5..=7).contains(&inactive), "{inactive} frames");

        // The first frame after focus moves at full pace again, and so does every one after.
        cx.update_window(window.into(), |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        let active = two_seconds(cx, window.into(), &renders, |_, _, _| {});
        assert!(active >= 249, "{active} frames");
    }

    #[crate::test]
    fn pointing_at_an_inactive_window_keeps_it_at_full_pace(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let window = cx.add_window(|_, _| Loader {
            renders: renders.clone(),
            once: false,
            last: Rc::default(),
        });
        cx.run_until_parked();
        two_seconds(cx, window.into(), &renders, |_, _, _| {});
        let pointed = two_seconds(cx, window.into(), &renders, |window, cx, tick| {
            if tick == 0 {
                window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent::default()), cx);
                window.refresh();
            }
        });
        // One second of attention, then steps.
        assert!((100..=140).contains(&pointed), "{pointed} frames");
    }

    #[crate::test]
    fn a_one_time_animation_is_drawn_at_its_end(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let last = Rc::new(Cell::new(0.0));
        let window = cx.add_window(|_, _| Loader {
            renders: renders.clone(),
            once: true,
            last: last.clone(),
        });
        cx.run_until_parked();
        // A window that opens plays it, before the system makes it active too.
        assert!(last.get() < 1.0);
        cx.background_executor.advance_clock(super::ATTENTION);
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(last.get(), 1.0);
        assert_eq!(two_seconds(cx, window.into(), &renders, |_, _, _| {}), 0);
        // And stays there: focus doesn't play what was already shown.
        cx.update_window(window.into(), |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(last.get(), 1.0);
    }

    #[crate::test]
    fn what_changes_in_an_inactive_window_is_drawn_ten_times_a_second(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| crate::Empty);
        let mut platform = cx
            .update_window(window.into(), |_, window, _| {
                window.platform_window.as_test().unwrap().clone()
            })
            .unwrap();
        cx.run_until_parked();
        let frames = Rc::new(Cell::new(0));
        let mut count = |active: bool| {
            platform.simulate_active_status_change(active);
            frames.set(0);
            for _ in 0..250 {
                cx.update_window(window.into(), |_, window, _| {
                    let frames = frames.clone();
                    if window.next_frame_callbacks.borrow().is_empty() {
                        window.on_next_frame(move |_, _| frames.set(frames.get() + 1));
                    }
                })
                .unwrap();
                platform.simulate_display_tick();
                cx.background_executor.advance_clock(TICK);
            }
            frames.get()
        };
        assert_eq!(count(true), 250);
        let inactive = count(false);
        assert!((18..=21).contains(&inactive), "{inactive} frames");
    }

    #[crate::test]
    fn a_popup_is_never_in_the_background(cx: &mut TestAppContext) {
        let now = cx.background_executor.now();
        let attention = |kind| {
            let opened = now - 2 * super::ATTENTION;
            super::Attention::new(&kind, Rc::new(Cell::new(false)), opened)
        };
        assert!(attention(crate::WindowKind::Normal).in_background(now));
        assert!(!attention(crate::WindowKind::PopUp).in_background(now));
    }
}
