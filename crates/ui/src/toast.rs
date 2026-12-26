//! Sonner-style toasts: transient feedback stacked in the window's
//! bottom-right corner.
//!
//! The behaviour follows sonner's defaults:
//! - Toasts last four seconds, an Undo toast eight. An error stays until it is
//!   closed (its × or a swipe), so it can be read at any pace; the newest
//!   [`STICKY_LIMIT`] are kept. The countdown pauses while the pointer is over
//!   the stack and while the window is inactive.
//! - Collapsed, the newest toast sits in front and up to two older ones peek
//!   above it, each a step narrower (sonner's 5% scale).
//! - Hovering the stack fans the toasts out into a list.
//! - New toasts rise in from below; dismissed ones fade away.
//! - A toast is dismissed by swiping it off to the right.
//!
//! Push from anywhere with [`error`], [`success`] or [`info`] — or
//! [`show_with_action`] for one with a button, [`show_undo`] for one that undoes
//! its own action; the shell mounts [`render_toaster`] once per window.
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Global, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, SharedString, Size, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    point, px,
};

use crate::motion::CubicBezier;
use crate::theme::Theme;

const DURATION: Duration = Duration::from_millis(4000);
/// An Undo toast's time: long enough to notice the mistake and reach it.
const UNDO_DURATION: Duration = Duration::from_millis(8000);
/// Errors stay until closed; past this many, the oldest goes.
const STICKY_LIMIT: usize = 5;
const VISIBLE: usize = 3;
/// Sonner's `--gap` and `--width`, and its desktop viewport offset.
const GAP: f32 = 14.0;
const WIDTH: f32 = 356.0;
const OFFSET: f32 = 24.0;
/// Each toast behind the front one is narrower by this fraction of the width
/// (sonner scales by 5%; gpui has no element scale, so the sides inset).
const STEP_SCALE: f32 = 0.05;
const MOVE: Duration = Duration::from_millis(400);
const EXIT: Duration = Duration::from_millis(200);
const SWIPE_THRESHOLD: f32 = 45.0;
/// Sonner's `cubic-bezier(.215, .61, .355, 1)`.
const EASE: CubicBezier = CubicBezier::new(0.215, 0.61, 0.355, 1.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Error,
    Success,
    Info,
}

/// A value easing from one target to the next, restarting from wherever it
/// is whenever the target moves.
#[derive(Clone, Copy)]
struct Glide {
    from: f32,
    to: f32,
    started: Instant,
}

impl Glide {
    fn new(value: f32, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            started: now,
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.started).as_secs_f32() / MOVE.as_secs_f32();
        EASE.eval(t.clamp(0.0, 1.0))
    }

    fn value(&self, now: Instant) -> f32 {
        crate::motion::lerp(self.from, self.to, self.progress(now))
    }

    fn retarget(&mut self, target: f32, now: Instant, snap: bool) {
        if snap {
            *self = Self::new(target, now);
        } else if (self.to - target).abs() > 0.01 {
            self.from = self.value(now);
            self.to = target;
            self.started = now;
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }
}

/// A toast's one button: its label and what a click does (the toast then
/// closes).
#[derive(Clone)]
struct ToastAction {
    label: SharedString,
    run: Rc<dyn Fn(&mut Window, &mut App)>,
}

struct Toast {
    id: u64,
    kind: ToastKind,
    message: SharedString,
    action: Option<ToastAction>,
    /// Stays until closed (errors).
    sticky: bool,
    created: Instant,
    /// Countdown left, and when it last resumed (`None` while paused).
    remaining: Duration,
    resumed: Option<Instant>,
    closing: Option<Instant>,
    /// Natural height, measured each paint.
    height: f32,
    bottom: Option<Glide>,
    clip: Option<Glide>,
    swipe: f32,
    swipe_from: Option<f32>,
}

impl Toast {
    fn expired(&self, now: Instant) -> bool {
        !self.sticky
            && self
                .resumed
                .is_some_and(|since| now.saturating_duration_since(since) >= self.remaining)
    }

    fn pause(&mut self, now: Instant) {
        if let Some(since) = self.resumed.take() {
            self.remaining = self
                .remaining
                .saturating_sub(now.saturating_duration_since(since));
        }
    }

    fn resume(&mut self, now: Instant) {
        if self.resumed.is_none() {
            self.resumed = Some(now);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match (self.closing, self.resumed) {
            (Some(at), _) => Some(at + EXIT),
            (None, _) if self.sticky => None,
            (None, Some(since)) => Some(since + self.remaining),
            (None, None) => None,
        }
    }
}

#[derive(Default)]
struct ToastStore {
    toasts: Vec<Toast>,
    next_id: u64,
    hovered: bool,
    expand: Option<Glide>,
    /// The single wake-up for the next expiry, replaced as deadlines move.
    wake: Option<(Instant, Task<()>)>,
    /// Windows presenting a native page (Design, Browser) under the toasts.
    over_native: std::collections::HashSet<gpui::WindowId>,
}

impl Global for ToastStore {}

/// Whether `window` presents a native page (Design, Browser) under the
/// toasts. Its toasts are then opaque: translucent frost over a native page
/// shows it through and washes the text out. Elsewhere they keep the frost.
pub fn set_over_native_page(window: &Window, over: bool, cx: &mut App) {
    let id = window.window_handle().window_id();
    let store = cx.default_global::<ToastStore>();
    if over {
        store.over_native.insert(id);
    } else {
        store.over_native.remove(&id);
    }
}

/// Add a toast and return its id. A repeat of the live front toast restarts it
/// instead of stacking, unless `distinct`.
fn push(
    cx: &mut App,
    kind: ToastKind,
    message: SharedString,
    action: Option<ToastAction>,
    distinct: bool,
) -> Option<u64> {
    let message: SharedString = message.trim().to_owned().into();
    if message.is_empty() {
        return None;
    }
    let now = Instant::now();
    let sticky = kind == ToastKind::Error;
    let lifetime = if distinct { UNDO_DURATION } else { DURATION };
    let store = cx.default_global::<ToastStore>();
    let repeated = store
        .toasts
        .iter_mut()
        .rev()
        .find(|toast| toast.closing.is_none())
        .filter(|front| !distinct && front.kind == kind && front.message == message);
    let id = if let Some(front) = repeated {
        front.remaining = lifetime;
        front.resumed = (!store.hovered).then_some(now);
        front.id
    } else {
        store.next_id += 1;
        let id = store.next_id;
        let hovered = store.hovered;
        store.toasts.push(Toast {
            id,
            kind,
            message,
            action,
            sticky,
            created: now,
            remaining: lifetime,
            resumed: (!hovered).then_some(now),
            closing: None,
            height: 0.0,
            bottom: None,
            clip: None,
            swipe: 0.0,
            swipe_from: None,
        });
        // Sticky toasts past the limit: the oldest leave.
        let live_sticky = store
            .toasts
            .iter()
            .filter(|toast| toast.sticky && toast.closing.is_none())
            .count();
        for toast in store
            .toasts
            .iter_mut()
            .filter(|toast| toast.sticky && toast.closing.is_none())
            .take(live_sticky.saturating_sub(STICKY_LIMIT))
        {
            toast.closing = Some(now);
        }
        id
    };
    cx.refresh_windows();
    Some(id)
}

/// A toast of `kind`.
pub fn show(cx: &mut App, kind: ToastKind, message: impl Into<SharedString>) {
    push(cx, kind, message.into(), None, false);
}

/// A toast of `kind` with a button ("Open Settings") that runs `run` in the
/// window it was clicked in, then closes the toast.
pub fn show_with_action(
    cx: &mut App,
    kind: ToastKind,
    message: impl Into<SharedString>,
    label: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) {
    push(
        cx,
        kind,
        message.into(),
        Some(ToastAction {
            label: label.into(),
            run: Rc::new(run),
        }),
        false,
    );
}

/// A toast with an Undo button for one action. Equal toasts stack, because
/// each button undoes its own action. Returns its id for [`dismiss`].
pub fn show_undo(
    cx: &mut App,
    kind: ToastKind,
    message: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<u64> {
    push(
        cx,
        kind,
        message.into(),
        Some(ToastAction {
            label: "Undo".into(),
            run: Rc::new(run),
        }),
        true,
    )
}

/// A failure toast.
pub fn error(cx: &mut App, message: impl Into<SharedString>) {
    push(cx, ToastKind::Error, message.into(), None, false);
}

/// A confirmation toast ("Link copied").
pub fn success(cx: &mut App, message: impl Into<SharedString>) {
    push(cx, ToastKind::Success, message.into(), None, false);
}

/// A neutral notice.
pub fn info(cx: &mut App, message: impl Into<SharedString>) {
    push(cx, ToastKind::Info, message.into(), None, false);
}

/// Surface a view's pending error as a toast, once: takes it out of `slot`.
/// For views that record a failure in an `Option` field and used to draw it
/// inline; call from render with the field.
pub fn take_error<M: Into<SharedString>>(slot: &mut Option<M>, cx: &mut App) {
    if let Some(message) = slot.take() {
        let message: SharedString = message.into();
        // Toasting mutates a global and refreshes windows: never mid-render.
        cx.defer(move |cx| error(cx, message));
    }
}

/// The live toasts' messages, oldest first.
#[cfg(test)]
pub fn messages(cx: &App) -> Vec<SharedString> {
    cx.try_global::<ToastStore>()
        .map(|store| {
            store
                .toasts
                .iter()
                .filter(|toast| toast.closing.is_none())
                .map(|toast| toast.message.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The newest live toast's button: its label and what it runs.
#[cfg(test)]
pub fn last_action(cx: &App) -> Option<(SharedString, Rc<dyn Fn(&mut Window, &mut App)>)> {
    let store = cx.try_global::<ToastStore>()?;
    let toast = store.toasts.iter().rev().find(|toast| toast.closing.is_none())?;
    let action = toast.action.as_ref()?;
    Some((action.label.clone(), action.run.clone()))
}

/// Close toast `id`, if it is still up.
pub fn dismiss(id: u64, cx: &mut App) {
    let now = Instant::now();
    if let Some(toast) = cx
        .default_global::<ToastStore>()
        .toasts
        .iter_mut()
        .find(|toast| toast.id == id && toast.closing.is_none())
    {
        toast.closing = Some(now);
    }
    cx.refresh_windows();
}

fn set_hovered(hovered: bool, cx: &mut App) {
    let now = Instant::now();
    let store = cx.default_global::<ToastStore>();
    if store.hovered == hovered {
        return;
    }
    store.hovered = hovered;
    for toast in &mut store.toasts {
        if hovered {
            toast.pause(now);
        } else {
            toast.resume(now);
        }
    }
    cx.refresh_windows();
}

/// Advance the stack: expire, remove finished exits, and pause while the
/// window is inactive. Returns whether anything is still animating.
fn tick(store: &mut ToastStore, active: bool, now: Instant) -> bool {
    let paused = store.hovered || !active;
    for toast in &mut store.toasts {
        if paused {
            toast.pause(now);
        } else {
            toast.resume(now);
        }
        if toast.closing.is_none() && toast.expired(now) {
            toast.closing = Some(now);
        }
    }
    store.toasts.retain(|toast| {
        toast
            .closing
            .is_none_or(|at| now.saturating_duration_since(at) < EXIT)
    });
    if store.toasts.is_empty() {
        store.hovered = false;
        store.expand = None;
    }
    store.toasts.iter().any(|toast| {
        toast.closing.is_some()
            || now.saturating_duration_since(toast.created) < MOVE
            || toast.bottom.is_some_and(|glide| glide.moving(now))
            || toast.clip.is_some_and(|glide| glide.moving(now))
    }) || store.expand.is_some_and(|glide| glide.moving(now))
}

/// Wake the window at the next expiry; animation frames cover the rest.
fn schedule_wake(window: &Window, cx: &mut App) {
    let store = cx.global::<ToastStore>();
    let next = store.toasts.iter().filter_map(Toast::deadline).min();
    let scheduled = store.wake.as_ref().map(|(due, _)| *due);
    let wake = match next {
        None => None,
        Some(at) if scheduled == Some(at) => return,
        Some(at) => {
            let handle = window.window_handle();
            let delay = at.saturating_duration_since(Instant::now());
            let task = cx.spawn(async move |cx| {
                cx.background_executor().timer(delay).await;
                let _ = handle.update(cx, |_, window, _| window.refresh());
            });
            Some((at, task))
        }
    };
    cx.global_mut::<ToastStore>().wake = wake;
}

/// The toast's × : closes it, for the keyboard too.
fn close_button(id: u64, theme: &Theme) -> AnyElement {
    let (rest, hover, ring) = (theme.text_muted, theme.text, theme.accent);
    div()
        .id(("toast-close", id as usize))
        .role(gpui::Role::Button)
        .aria_label("Close notification")
        .tab_index(0)
        .flex_none()
        .size(px(22.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|style| style.bg(crate::theme::ink(0.06)))
        .focus_visible(move |style| {
            style.shadow(vec![gpui::BoxShadow {
                color: ring,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(2.0),
                inset: false,
            }])
        })
        .tooltip(crate::settings::widgets::text_tooltip("Close"))
        // Not the start of a swipe.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            dismiss(id, cx);
        })
        .group("toast-close")
        // An svg paints in its own text colour, not its parent's.
        .child(
            crate::icons::icon(crate::icons::CLOSE)
                .size(px(14.0))
                .text_color(rest)
                .group_hover("toast-close", move |style| style.text_color(hover)),
        )
        .into_any_element()
}

fn kind_icon(kind: ToastKind, theme: &Theme) -> AnyElement {
    let (path, color) = match kind {
        ToastKind::Error => (crate::icons::DANGER_TRIANGLE, theme.danger),
        ToastKind::Success => (crate::icons::CHECK, theme.success),
        ToastKind::Info => (crate::icons::INFO_CIRCLE, theme.text_muted),
    };
    crate::icons::icon(path)
        .size(px(16.0))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

/// How far the stack rises from its corner so that, at rest, it clears every
/// bounds in `avoid`. The resting size keeps this steady while the stack fans
/// out on hover; it never pushes the stack past the top of the window.
fn clearance(viewport: Size<Pixels>, width: f32, height: f32, avoid: &[Bounds<Pixels>]) -> f32 {
    let (viewport_width, viewport_height) = (f32::from(viewport.width), f32::from(viewport.height));
    let right = viewport_width - OFFSET;
    let left = right - width;
    let bottom = viewport_height - OFFSET;
    let top = bottom - height;
    avoid
        .iter()
        .filter(|bounds| {
            f32::from(bounds.left()) < right
                && f32::from(bounds.right()) > left
                && f32::from(bounds.top()) < bottom
                && f32::from(bounds.bottom()) > top
        })
        .map(|bounds| bottom - f32::from(bounds.top()) + GAP)
        .fold(0.0_f32, f32::max)
        .min(viewport_height - 2.0 * OFFSET - height)
        .max(0.0)
}

/// The toaster for this window, or `None` when nothing is showing. `avoid`
/// lists what the stack must not cover, such as a composer and its send button.
pub fn render_toaster(
    window: &mut Window,
    avoid: &[Bounds<Pixels>],
    cx: &mut App,
) -> Option<AnyElement> {
    let now = Instant::now();
    let reduced = cx.reduce_motion();
    let active = window.is_window_active();
    let theme = Theme::of(cx).for_popup();
    let animating = {
        let store = cx.try_global::<ToastStore>()?;
        if store.toasts.is_empty() {
            return None;
        }
        let store = cx.global_mut::<ToastStore>();
        tick(store, active, now)
    };
    let store = cx.global_mut::<ToastStore>();
    if store.toasts.is_empty() {
        store.wake = None;
        return None;
    }
    let opaque = store
        .over_native
        .contains(&window.window_handle().window_id());

    let expanded = store.hovered;
    let expand = {
        let glide = store
            .expand
            .get_or_insert_with(|| Glide::new(if expanded { 1.0 } else { 0.0 }, now));
        glide.retarget(if expanded { 1.0 } else { 0.0 }, now, reduced);
        glide.value(now)
    };

    // Newest first: index 0 is the front toast.
    let order: Vec<usize> = (0..store.toasts.len()).rev().collect();
    let live: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&ix| store.toasts[ix].closing.is_none())
        .collect();
    let front_height = live
        .first()
        .map(|&ix| store.toasts[ix].height)
        .filter(|height| *height > 0.0)
        .unwrap_or(52.0);

    // Targets: where each toast rests collapsed and fanned out.
    let mut targets: HashMap<u64, (f32, f32, usize)> = HashMap::new();
    let mut stacked = 0.0;
    for (index, &ix) in live.iter().enumerate() {
        let toast = &store.toasts[ix];
        let height = if toast.height > 0.0 {
            toast.height
        } else {
            front_height
        };
        let collapsed = index as f32 * GAP;
        let fanned = stacked;
        stacked += height + GAP;
        let bottom = crate::motion::lerp(collapsed, fanned, expand);
        let clip = crate::motion::lerp(front_height, height, expand);
        targets.insert(toast.id, (bottom, clip, index));
    }
    let stack_height = live
        .iter()
        .map(|&ix| {
            let (bottom, clip, _) = targets[&store.toasts[ix].id];
            bottom + clip
        })
        .fold(0.0_f32, f32::max)
        .max(front_height);

    let mut moving = animating;
    let mut children: Vec<AnyElement> = Vec::new();
    // Paint oldest first so the front toast lands on top.
    for &ix in order.iter().rev() {
        let toast = &mut store.toasts[ix];
        let id = toast.id;
        let (target_bottom, target_clip, index) = targets.get(&id).copied().unwrap_or((
            toast.bottom.map_or(0.0, |glide| glide.to),
            toast.clip.map_or(front_height, |glide| glide.to),
            usize::MAX,
        ));
        let first = toast.bottom.is_none();
        let bottom = toast
            .bottom
            .get_or_insert_with(|| Glide::new(target_bottom, now));
        bottom.retarget(target_bottom, now, reduced || first);
        let clip = toast
            .clip
            .get_or_insert_with(|| Glide::new(target_clip, now));
        clip.retarget(target_clip, now, reduced || first);
        let mut y = bottom.value(now);
        let clip_height = clip.value(now);
        moving |= bottom.moving(now) || clip.moving(now);

        // Enter: rise from below the stack and fade in.
        let enter = if reduced {
            1.0
        } else {
            EASE.eval(
                (now.saturating_duration_since(toast.created).as_secs_f32()
                    / MOVE.as_secs_f32())
                .clamp(0.0, 1.0),
            )
        };
        y -= (1.0 - enter) * (clip_height + OFFSET);
        let mut opacity = enter;
        // Exit: fade out, the front toast sinking as it goes.
        if let Some(at) = toast.closing {
            let t = (now.saturating_duration_since(at).as_secs_f32() / EXIT.as_secs_f32())
                .clamp(0.0, 1.0);
            opacity *= 1.0 - t;
            if toast.swipe.abs() < 0.5 && index == usize::MAX {
                y -= t * GAP;
            }
        }
        // Past the visible count, toasts wait unseen behind the stack.
        let depth = if index == usize::MAX { 0 } else { index };
        let hidden = depth >= VISIBLE;
        if hidden {
            opacity *= expand;
        }
        let inset = WIDTH * STEP_SCALE * 0.5 * depth.min(VISIBLE) as f32 * (1.0 - expand);
        let swipe = toast.swipe;
        if swipe > 0.0 {
            opacity *= (1.0 - swipe / (WIDTH * 0.6)).clamp(0.0, 1.0);
        }
        if opacity <= 0.001 && toast.closing.is_none() && !hidden {
            // Still rising in on its first frame: nothing to hit or see yet,
            // but keep measuring below.
        } else if opacity <= 0.001 {
            continue;
        }
        let kind = toast.kind;
        let message = toast.message.clone();
        let action = toast.action.clone();
        let content = div()
            .id(("toast-content", id as usize))
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(13.0))
            .text_size(crate::typography::ui_rems(13.0))
            .text_color(theme.text)
            .child(kind_icon(kind, &theme))
            .child(div().flex_1().min_w_0().child(message.clone()))
            .children(action.map(|action| {
                let run = action.run.clone();
                // Sonner's action button: a small filled chip in the text
                // color.
                let ring = theme.accent;
                div()
                    .id(("toast-action", id as usize))
                    .role(gpui::Role::Button)
                    .aria_label(action.label.clone())
                    .tab_index(0)
                    .focus_visible(move |style| {
                        style.shadow(vec![gpui::BoxShadow {
                            color: ring,
                            offset: point(px(0.0), px(0.0)),
                            blur_radius: px(0.0),
                            spread_radius: px(2.0),
                            inset: false,
                        }])
                    })
                    .flex_none()
                    .h(px(24.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .bg(theme.text)
                    .text_color(theme.bg)
                    .text_size(crate::typography::ui_rems(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.85))
                    // Not the start of a swipe.
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        run(window, cx);
                        dismiss(id, cx);
                    })
                    .child(action.label)
            }))
            .child(close_button(id, &theme))
            .child(
                // Measure the natural height for the stack's layout.
                gpui::canvas(
                    move |bounds, _, cx| {
                        let height = f32::from(bounds.size.height);
                        if let Some(store) = cx.try_global::<ToastStore>()
                            && store
                                .toasts
                                .iter()
                                .find(|toast| toast.id == id)
                                .is_some_and(|toast| (toast.height - height).abs() > 0.5)
                        {
                            if let Some(toast) = cx
                                .global_mut::<ToastStore>()
                                .toasts
                                .iter_mut()
                                .find(|toast| toast.id == id)
                            {
                                toast.height = height;
                            }
                            cx.refresh_windows();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let card = div()
            .size_full()
            .rounded(px(crate::popover::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            // Opaque over a native page (`set_over_native_page`).
            .bg(if opaque {
                gpui::Hsla {
                    a: 1.0,
                    ..crate::popover::surface_bg(&theme)
                }
            } else {
                crate::popover::surface_bg(&theme)
            })
            .overflow_hidden()
            .child(content);
        let toast_el = div()
            .id(("toast", id as usize))
            .role(match kind {
                ToastKind::Error => gpui::Role::Alert,
                _ => gpui::Role::Status,
            })
            .aria_label(message)
            .absolute()
            .left(px(inset + swipe.max(0.0)))
            .right(px(inset - swipe.max(0.0)))
            .bottom(px(y))
            .h(px(clip_height.max(0.0)))
            .opacity(opacity)
            // Swipe right to dismiss, as sonner does for the bottom-right
            // position; short swipes spring back.
            .on_mouse_down(gpui::MouseButton::Left, move |event, _, cx| {
                if let Some(toast) = cx
                    .global_mut::<ToastStore>()
                    .toasts
                    .iter_mut()
                    .find(|toast| toast.id == id)
                {
                    toast.swipe_from = Some(f32::from(event.position.x));
                }
            })
            .on_mouse_move(move |event, window, cx| {
                let Some(toast) = cx
                    .global_mut::<ToastStore>()
                    .toasts
                    .iter_mut()
                    .find(|toast| toast.id == id)
                else {
                    return;
                };
                let Some(from) = toast.swipe_from else { return };
                if !event.dragging() {
                    toast.swipe_from = None;
                    toast.swipe = 0.0;
                } else {
                    toast.swipe = (f32::from(event.position.x) - from).max(0.0);
                }
                window.refresh();
            })
            .on_mouse_up(gpui::MouseButton::Left, move |_, window, cx| {
                release_swipe(id, cx);
                window.refresh();
            })
            .on_mouse_up_out(gpui::MouseButton::Left, move |_, window, cx| {
                release_swipe(id, cx);
                window.refresh();
            })
            .child(crate::frost::frosted(
                crate::popover::CARD_RADIUS,
                crate::frost::MENU_BLUR,
                card,
            ));
        children.push(toast_el.into_any_element());
    }

    if moving {
        window.request_animation_frame();
    }
    schedule_wake(window, cx);

    let viewport = window.viewport_size();
    let width = WIDTH.min(f32::from(viewport.width) - 2.0 * OFFSET).max(0.0);
    let resting_height = front_height + live.len().clamp(1, VISIBLE).saturating_sub(1) as f32 * GAP;
    let lift = clearance(viewport, width, resting_height, avoid);
    let stack = div()
        .id("toaster")
        .debug_selector(|| "toaster".into())
        .relative()
        .w(px(width))
        .h(px(stack_height))
        // The stack, not each toast, blocks what's beneath: an occluding
        // toast would stop the hit test before the stack and its hover —
        // the hover that holds every countdown.
        .occlude()
        .on_hover(|hovered, _, cx| set_hovered(*hovered, cx))
        .children(children);
    Some(
        gpui::deferred(
            gpui::anchored()
                .position(point(
                    viewport.width - px(OFFSET) - px(width),
                    viewport.height - px(OFFSET) - px(lift) - px(stack_height),
                ))
                .child(stack),
        )
        .with_priority(4)
        .into_any_element(),
    )
}

fn release_swipe(id: u64, cx: &mut App) {
    let Some(toast) = cx
        .global_mut::<ToastStore>()
        .toasts
        .iter_mut()
        .find(|toast| toast.id == id)
    else {
        return;
    };
    let swiped = toast.swipe;
    toast.swipe_from = None;
    if swiped >= SWIPE_THRESHOLD {
        dismiss(id, cx);
    } else if let Some(toast) = cx
        .global_mut::<ToastStore>()
        .toasts
        .iter_mut()
        .find(|toast| toast.id == id)
    {
        toast.swipe = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(store: &mut ToastStore, message: &str, now: Instant) {
        store.next_id += 1;
        store.toasts.push(Toast {
            id: store.next_id,
            kind: ToastKind::Error,
            message: message.to_owned().into(),
            action: None,
            sticky: false,
            created: now,
            remaining: DURATION,
            resumed: Some(now),
            closing: None,
            height: 52.0,
            bottom: None,
            clip: None,
            swipe: 0.0,
            swipe_from: None,
        });
    }

    #[test]
    fn toasts_expire_pause_while_hovered_or_inactive_and_leave_after_exit() {
        let start = Instant::now();
        let mut store = ToastStore::default();
        toast(&mut store, "one", start);
        // Hovering banks the elapsed second and stops the clock.
        tick(&mut store, true, start + Duration::from_secs(1));
        store.hovered = true;
        tick(&mut store, true, start + Duration::from_secs(1));
        tick(&mut store, true, start + Duration::from_secs(30));
        assert!(store.toasts[0].closing.is_none(), "paused while hovered");
        store.hovered = false;
        // An inactive window holds the clock too.
        tick(&mut store, false, start + Duration::from_secs(31));
        tick(&mut store, false, start + Duration::from_secs(60));
        assert!(store.toasts[0].closing.is_none(), "paused while inactive");
        // Three seconds remain once resumed.
        tick(&mut store, true, start + Duration::from_secs(61));
        tick(&mut store, true, start + Duration::from_millis(63_900));
        assert!(store.toasts[0].closing.is_none());
        tick(&mut store, true, start + Duration::from_millis(64_100));
        assert!(store.toasts[0].closing.is_some(), "expires on time");
        tick(&mut store, true, start + Duration::from_millis(64_400));
        assert!(store.toasts.is_empty(), "removed after its exit");
    }

    #[derive(Default)]
    struct Host {
        avoid: Vec<Bounds<Pixels>>,
    }

    impl gpui::Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .children(render_toaster(window, &self.avoid, cx))
        }
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(height)))
    }

    #[test]
    fn the_stack_rises_only_for_what_it_would_cover() {
        let viewport = gpui::size(px(1320.0), px(880.0));
        let lift = |avoid: &[Bounds<Pixels>]| clearance(viewport, WIDTH, 52.0, avoid);
        assert_eq!(lift(&[]), 0.0);

        // A docked composer reaching under the stack: sit GAP above its top.
        assert_eq!(lift(&[rect(300.0, 760.0, 800.0, 100.0)]), 96.0 + GAP);
        // A composer ending left of the stack, as with a right pane open.
        assert_eq!(lift(&[rect(300.0, 760.0, 600.0, 100.0)]), 0.0);
        // The new-session composer floats well above the corner.
        assert_eq!(lift(&[rect(300.0, 300.0, 800.0, 140.0)]), 0.0);
        // Of two composers, the taller one decides.
        assert_eq!(
            lift(&[
                rect(300.0, 760.0, 800.0, 100.0),
                rect(900.0, 700.0, 400.0, 160.0)
            ]),
            156.0 + GAP
        );
        // A composer filling the window can't push the stack off the top.
        assert_eq!(
            lift(&[rect(0.0, 0.0, 1320.0, 880.0)]),
            880.0 - 2.0 * OFFSET - 52.0
        );
    }

    #[gpui::test]
    fn a_toast_does_not_cover_what_it_is_told_to_avoid(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (host, cx) = cx.add_window_view(|_, _| Host::default());
        cx.update(|_, cx| success(cx, "Draft saved"));
        cx.run_until_parked();
        let resting = cx.debug_bounds("toaster").expect("toaster is mounted");

        let composer = Bounds::new(
            point(resting.left() - px(40.0), resting.top() - px(20.0)),
            gpui::size(px(500.0), px(200.0)),
        );
        host.update(cx, |host, cx| {
            host.avoid = vec![composer];
            cx.notify();
        });
        cx.run_until_parked();
        let lifted = cx.debug_bounds("toaster").expect("toaster is mounted");
        assert!(
            lifted.bottom() <= composer.top(),
            "{lifted:?} covers {composer:?}"
        );
    }

    #[gpui::test]
    fn toaster_shows_dedupes_and_closes(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (_, cx) = cx.add_window_view(|_, _| Host::default());
        cx.update(|_, cx| {
            error(cx, "Couldn’t save");
            error(cx, "Couldn’t save");
            success(cx, "Link copied");
        });
        cx.run_until_parked();
        // A repeat of the front toast restarts it rather than stacking.
        cx.update(|_, cx| {
            assert_eq!(messages(cx), ["Couldn’t save", "Link copied"]);
        });
        let id = cx.update(|_, cx| cx.global::<ToastStore>().toasts[1].id);
        cx.update(|_, cx| dismiss(id, cx));
        cx.update(|_, cx| assert_eq!(messages(cx), ["Couldn’t save"]));
    }

    #[gpui::test]
    fn action_runs_in_the_window_and_closes_its_toast(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (_, cx) = cx.add_window_view(|_, _| Host::default());
        let clicked = Rc::new(std::cell::Cell::new(false));
        let seen = clicked.clone();
        cx.update(|_, cx| {
            show_with_action(
                cx,
                ToastKind::Error,
                "Couldn’t start",
                "Open Settings",
                move |_, _| seen.set(true),
            );
        });
        cx.run_until_parked();
        let (id, action) = cx.update(|_, cx| {
            let toast = &cx.global::<ToastStore>().toasts[0];
            (toast.id, toast.action.clone().expect("has a button"))
        });
        assert_eq!(action.label, "Open Settings");
        cx.update(|window, cx| {
            (action.run)(window, cx);
            dismiss(id, cx);
        });
        assert!(clicked.get());
        cx.update(|_, cx| assert!(messages(cx).is_empty()));
    }

    #[gpui::test]
    fn undo_toasts_stack_so_each_button_keeps_its_action(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (_, cx) = cx.add_window_view(|_, _| Host::default());
        let (first, second) = cx.update(|_, cx| {
            (
                show_undo(cx, ToastKind::Info, "Session settled", |_, _| {}),
                show_undo(cx, ToastKind::Info, "Session settled", |_, _| {}),
            )
        });
        assert_ne!(first, second);
        cx.update(|_, cx| {
            assert_eq!(messages(cx), ["Session settled", "Session settled"]);
            dismiss(second.unwrap(), cx);
            assert_eq!(messages(cx), ["Session settled"]);
        });
    }

    #[test]
    fn errors_stay_until_closed() {
        let start = Instant::now();
        let mut store = ToastStore::default();
        toast(&mut store, "Couldn’t save", start);
        store.toasts[0].sticky = true;
        tick(&mut store, true, start + Duration::from_secs(600));
        assert!(store.toasts[0].closing.is_none(), "an error waits to be read");
        assert_eq!(store.toasts[0].deadline(), None, "no wake for it");
        assert!(UNDO_DURATION > DURATION);
    }

    #[gpui::test]
    fn only_the_newest_errors_stay(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            for n in 0..7 {
                error(cx, format!("Error {n}"));
            }
            let expected: Vec<SharedString> =
                (2..7).map(|n| format!("Error {n}").into()).collect();
            assert_eq!(messages(cx), expected);
            info(cx, "Copied");
            assert_eq!(messages(cx).len(), STICKY_LIMIT + 1, "other toasts don't count");
        });
    }

    #[test]
    fn glide_restarts_from_its_current_value() {
        let now = Instant::now();
        let mut glide = Glide::new(0.0, now);
        glide.retarget(100.0, now, false);
        let mid = now + MOVE / 2;
        let halfway = glide.value(mid);
        assert!(halfway > 0.0 && halfway < 100.0);
        glide.retarget(0.0, mid, false);
        assert!((glide.value(mid) - halfway).abs() < 0.01, "no jump on reversal");
        assert_eq!(glide.value(mid + MOVE), 0.0);
    }
}
