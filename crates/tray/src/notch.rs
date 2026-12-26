//! The pill at the notch: while this computer's agents work, a black band
//! grows out of the notch's right edge (or the middle of the menu bar on a
//! screen without one) with the working wings in it — the dot-matrix mark,
//! so it reads as Halterio on its own; amber wings when a session needs you. A click opens that session.
//! It folds back into the notch a moment after the last agent stops.
//!
//! It lives in the `halterio-menubar` helper ([`crate::menubar`]), which is
//! already an `NSApplication` with no Dock icon, and follows the
//! [`TrayActivity`] the engine sends with the menu. Shape and motion are in
//! [`crate::pill`].
//!
//! The panel never takes focus (a non-activating panel in an accessory
//! app), sits above the menu bar, shows on every Space, full-screen ones
//! included, and is ordered out entirely while idle, so it costs nothing
//! then. While shown it redraws its few dozen points at 15 Hz (60 Hz while
//! growing or folding), the same clock as the app's wings.

use std::cell::RefCell;
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplicationDidChangeScreenParametersNotification, NSBackingStoreType, NSBezierPath, NSColor,
    NSEvent, NSPanel, NSScreen, NSStatusBar, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
    NSWorkspace,
};
use objc2_foundation::{NSNotificationCenter, NSPoint, NSRect, NSSize, NSString, NSTimer};

use crate::pill::{self, Layout};
use crate::{TrayAction, TrayActivity};

/// Above the menu bar (`NSMainMenuWindowLevel` + 3), below pop-up menus.
const LEVEL: isize = 24 + 3;
/// Redraws while the wings move, and while the pill grows or folds.
const STEADY_HZ: f64 = 15.0;
const MOVING_HZ: f64 = 60.0;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioNotchView"]
    struct NotchView;
    unsafe impl NSObjectProtocol for NotchView {}
    impl NotchView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let scale = self
                .window()
                .map_or(2.0, |window| window.backingScaleFactor());
            STATE.with_borrow(|state| {
                if let Some(state) = state.as_ref() {
                    state.draw(scale);
                }
            });
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            let open = STATE.with_borrow(|state| {
                state.as_ref().map(|state| state.activity.open.clone())
            });
            match open {
                Some(Some(id)) => crate::menubar::report(&TrayAction::OpenSession { id }),
                Some(None) => crate::menubar::report(&TrayAction::OpenApp),
                None => {}
            }
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _timer: &NSTimer) {
            if let Some(mtm) = MainThreadMarker::new() {
                tick(mtm);
            }
        }

        #[unsafe(method(screensChanged:))]
        fn screens_changed(&self, _note: &AnyObject) {
            if let Some(mtm) = MainThreadMarker::new() {
                place(mtm);
            }
        }
    }
);

impl NotchView {
    fn new(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

struct Notch {
    panel: Retained<NSPanel>,
    view: Retained<NotchView>,
    layout: Layout,
    activity: TrayActivity,
    /// Whether the pill is out or on its way out.
    out: bool,
    /// 0 folded into the notch .. 1 fully out, as last drawn.
    reveal: f64,
    /// The running grow/fold: where it started and when.
    moving: Option<(f64, Instant)>,
    /// When the last agent stopped, while the pill lingers.
    idle_since: Option<Instant>,
    /// The wings' clock.
    epoch: Instant,
    reduce_motion: bool,
    timer: Option<(Retained<NSTimer>, f64)>,
}

thread_local! {
    static STATE: RefCell<Option<Notch>> = const { RefCell::new(None) };
}

/// Show what `activity` says: grow the pill out while agents work (and the
/// setting is on), fold it away a moment after they stop.
pub(crate) fn update(activity: &TrayActivity, mtm: MainThreadMarker) {
    let wanted = activity.notch && !activity.is_idle();
    if wanted && STATE.with_borrow(Option::is_none) {
        STATE.set(Some(Notch::new(mtm)));
    }
    let show = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        state.activity = activity.clone();
        let tip = activity.summary().unwrap_or_default();
        state.view.setToolTip(Some(&NSString::from_str(&tip)));
        if wanted {
            state.idle_since = None;
            if !state.out {
                state.out = true;
                state.moving = Some((state.reveal, Instant::now()));
                state.reduce_motion =
                    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
                return Some(true);
            }
        } else if state.out && state.idle_since.is_none() {
            // Linger: `tick` folds it once nothing has started again.
            state.idle_since = Some(Instant::now());
        }
        state.view.setNeedsDisplay(true);
        None
    });
    if show == Some(true) {
        place(mtm);
        let panel = STATE.with_borrow(|state| state.as_ref().map(|s| s.panel.clone()));
        if let Some(panel) = panel {
            panel.orderFrontRegardless();
        }
        schedule(MOVING_HZ, mtm);
    }
}

/// Fit the panel to the screen with the notch (else the main screen).
fn place(mtm: MainThreadMarker) {
    let Some((frame, layout)) = geometry(mtm) else {
        return;
    };
    let handles = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        state.layout = layout;
        Some((state.panel.clone(), state.view.clone()))
    });
    if let Some((panel, view)) = handles {
        panel.setFrame_display(frame, false);
        view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
        view.setNeedsDisplay(true);
    }
}

/// The panel's frame and the pill's layout on the screen it belongs on.
fn geometry(mtm: MainThreadMarker) -> Option<(NSRect, Layout)> {
    let screens = NSScreen::screens(mtm);
    let notched = screens
        .iter()
        .find(|screen| screen.safeAreaInsets().top > 0.0);
    let screen = notched.or_else(|| NSScreen::mainScreen(mtm))?;
    let frame = screen.frame();
    let inset = screen.safeAreaInsets().top;
    let (notch_left, notch_width, height) = if inset > 0.0 {
        // The menu bar's two halves either side of the notch.
        let left = screen.auxiliaryTopLeftArea().size.width;
        let right = screen.auxiliaryTopRightArea().size.width;
        let width = (frame.size.width - left - right).max(0.0);
        (frame.origin.x + left, width, inset)
    } else {
        let bar = frame.origin.y + frame.size.height
            - (screen.visibleFrame().origin.y + screen.visibleFrame().size.height);
        let height = if bar > 0.0 {
            bar
        } else {
            NSStatusBar::systemStatusBar().thickness()
        };
        let side = Layout::new(0.0, height).side;
        (
            frame.origin.x + (frame.size.width - side) / 2.0,
            0.0,
            height,
        )
    };
    let layout = Layout::new(notch_width, height);
    let width = layout.window_width();
    let rect = NSRect::new(
        NSPoint::new(
            (notch_left - layout.ear).round(),
            frame.origin.y + frame.size.height - height,
        ),
        NSSize::new(width, height),
    );
    Some((rect, layout))
}

/// Advance the grow/fold and the linger, and redraw.
fn tick(mtm: MainThreadMarker) {
    enum Next {
        Steady,
        Hide,
        Same,
    }
    let next = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        let now = Instant::now();
        if state.out
            && state
                .idle_since
                .is_some_and(|since| now.duration_since(since).as_secs_f64() >= pill::LINGER_SECS)
        {
            state.out = false;
            state.idle_since = None;
            state.moving = Some((state.reveal, now));
            state.view.setNeedsDisplay(true);
            return Some(Next::Same);
        }
        let mut next = Next::Same;
        if let Some((from, started)) = state.moving {
            let target = if state.out { 1.0 } else { 0.0 };
            let t = now.duration_since(started).as_secs_f64() / pill::REVEAL_SECS;
            // Ease from wherever it was, so a reversal mid-way doesn't jump.
            let span = (target - from).abs().max(0.05);
            let progress = (t / span).min(1.0);
            state.reveal = from + (target - from) * progress;
            if progress >= 1.0 {
                state.moving = None;
                next = if state.out { Next::Steady } else { Next::Hide };
            }
        }
        state.view.setNeedsDisplay(true);
        Some(next)
    });
    match next {
        Some(Next::Steady) => schedule(STEADY_HZ, mtm),
        Some(Next::Hide) => {
            stop_timer();
            let panel = STATE.with_borrow(|state| state.as_ref().map(|s| s.panel.clone()));
            if let Some(panel) = panel {
                panel.orderOut(None);
            }
        }
        Some(Next::Same) => {
            let moving =
                STATE.with_borrow(|state| state.as_ref().is_some_and(|s| s.moving.is_some()));
            if moving {
                schedule(MOVING_HZ, mtm);
            }
        }
        None => {}
    }
}

/// Redraw at `hz` (a no-op when already at it).
fn schedule(hz: f64, _mtm: MainThreadMarker) {
    let current = STATE.with_borrow(|state| {
        state
            .as_ref()
            .and_then(|s| s.timer.as_ref().map(|(_, rate)| *rate))
    });
    if current == Some(hz) {
        return;
    }
    stop_timer();
    STATE.with_borrow_mut(|state| {
        let Some(state) = state.as_mut() else {
            return;
        };
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                1.0 / hz,
                &state.view,
                sel!(tick:),
                None,
                true,
            )
        };
        state.timer = Some((timer, hz));
    });
}

fn stop_timer() {
    let timer = STATE.with_borrow_mut(|state| state.as_mut().and_then(|s| s.timer.take()));
    if let Some((timer, _)) = timer {
        timer.invalidate();
    }
}

impl Notch {
    fn new(mtm: MainThreadMarker) -> Self {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, 32.0));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(LEVEL);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let view = NotchView::new(rect, mtm);
        panel.setContentView(Some(&view));
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &view,
                sel!(screensChanged:),
                Some(NSApplicationDidChangeScreenParametersNotification),
                None,
            );
        }
        Notch {
            panel,
            view,
            layout: Layout::new(0.0, 24.0),
            activity: TrayActivity::default(),
            out: false,
            reveal: 0.0,
            moving: None,
            idle_since: None,
            epoch: Instant::now(),
            reduce_motion: false,
            timer: None,
        }
    }

    fn draw(&self, scale: f64) {
        let layout = self.layout;
        let (h, ear, r) = (layout.height, layout.ear, layout.radius);
        let (x0, x1) = layout.span(self.reveal);
        if x1 - x0 < 0.5 {
            return;
        }
        let r = r.min((x1 - x0) / 2.0);

        // The band: flat along the top edge, flaring into it through the
        // ears, rounded at the bottom.
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(NSPoint::new(x0 - ear, 0.0));
        path.lineToPoint(NSPoint::new(x1 + ear, 0.0));
        path.curveToPoint_controlPoint(NSPoint::new(x1, ear), NSPoint::new(x1, 0.0));
        path.lineToPoint(NSPoint::new(x1, h - r));
        path.curveToPoint_controlPoint(NSPoint::new(x1 - r, h), NSPoint::new(x1, h));
        path.lineToPoint(NSPoint::new(x0 + r, h));
        path.curveToPoint_controlPoint(NSPoint::new(x0, h - r), NSPoint::new(x0, h));
        path.lineToPoint(NSPoint::new(x0, ear));
        path.curveToPoint_controlPoint(NSPoint::new(x0 - ear, 0.0), NSPoint::new(x0, 0.0));
        path.closePath();
        NSColor::blackColor().setFill();
        path.fill();

        let alpha = pill::content_alpha(self.reveal);
        if alpha <= 0.0 {
            return;
        }
        let mid_y = h / 2.0;

        // The wings.
        let needs_you = self.activity.needs_you > 0;
        let secs = self.epoch.elapsed().as_secs_f64();
        let (fold, glow) = pill::wing_beat(secs, needs_you, self.reduce_motion);
        let tones = pill::wing_tones(needs_you);
        let (pitch, dot) = layout.wing_metrics(scale);
        let span = pitch * 4.0 + dot;
        let left = snap(layout.wings_x() - span / 2.0, scale);
        let top = snap(mid_y - span / 2.0, scale);
        for (row, dots) in pill::WING_DOTS.iter().enumerate() {
            let tone = pill::row_tone(tones, row);
            for (col, lit) in dots.iter().enumerate() {
                if !lit {
                    continue;
                }
                let opacity = pill::dot_opacity(col, fold) * glow * alpha;
                NSColor::colorWithSRGBRed_green_blue_alpha(tone.0, tone.1, tone.2, opacity)
                    .setFill();
                NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                    NSPoint::new(left + col as f64 * pitch, top + row as f64 * pitch),
                    NSSize::new(dot, dot),
                ))
                .fill();
            }
        }
    }
}

/// `value` on the device-pixel grid.
fn snap(value: f64, scale: f64) -> f64 {
    (value * scale).round() / scale
}

/// Fixture (`examples/notch-fixture.rs`): draw the pill offscreen for
/// `activity` on this Mac's screen (or a `notch_width` × `height` one) and
/// write `frames` PNGs to `dir`: growing out of the notch, then the wings
/// over one beat. Works with the screen locked.
#[cfg(feature = "notch-fixture")]
pub fn capture_fixture(
    activity: TrayActivity,
    screen: Option<(f64, f64)>,
    dir: &std::path::Path,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    use objc2_app_kit::NSBitmapImageFileType;
    use objc2_foundation::NSDictionary;

    let mtm = MainThreadMarker::new().expect("run the notch fixture on the main thread");
    let _ = objc2_app_kit::NSApplication::sharedApplication(mtm);
    STATE.set(Some(Notch::new(mtm)));
    place(mtm);
    if let Some((notch_width, height)) = screen {
        let layout = Layout::new(notch_width, height);
        let size = NSSize::new(layout.window_width(), height);
        STATE.with_borrow_mut(|state| {
            let state = state.as_mut().expect("notch state");
            state.layout = layout;
            state
                .view
                .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        });
    }
    std::fs::create_dir_all(dir)?;
    // (reveal, seconds into the wings' beat)
    let frames = [
        (0.25, 0.0),
        (0.6, 0.0),
        (1.0, 0.0),
        (1.0, 0.35),
        (1.0, 0.7),
        (1.0, 1.05),
    ];
    let mut written = Vec::new();
    for (index, (reveal, secs)) in frames.into_iter().enumerate() {
        let view = STATE.with_borrow_mut(|state| {
            let state = state.as_mut().expect("notch state");
            state.activity = activity.clone();
            state.reveal = reveal;
            state.epoch = Instant::now() - std::time::Duration::from_secs_f64(secs);
            state.view.clone()
        });
        let bounds = view.bounds();
        let Some(rep) = view.bitmapImageRepForCachingDisplayInRect(bounds) else {
            continue;
        };
        view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        let data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        };
        if let Some(data) = data {
            let path = dir.join(format!("notch-{index}.png"));
            std::fs::write(&path, data.to_vec())?;
            written.push(path);
        }
    }
    Ok(written)
}
