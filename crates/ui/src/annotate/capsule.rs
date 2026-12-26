//! The capsule: a small pill at the top of the recorded display. While
//! recording it shows the time and the microphone, with Stop and discard;
//! then the annotation's state, with Add to chat, Show and close. Its window
//! is as wide as what it shows, and keeps its top centre as that changes.
use std::time::Duration;

use gpui::{
    App, Context, Entity, FontWeight, IntoElement, Render, SharedString, Subscription, Window,
    WindowHandle, div, point, prelude::*, px, size,
};
use halterio_annotate::{Display, clock};

use super::{Controller, Phase};
use crate::theme::Theme;

const HEIGHT: f32 = 34.0;
/// Below the menu bar, even on a display with a notch.
const TOP: f32 = 40.0;
const TEXT: f32 = 12.0;

/// The window's width for what the capsule shows.
fn width_for(controller: &Controller) -> f32 {
    match &controller.phase {
        Phase::Idle | Phase::Starting => 132.0,
        Phase::Recording if controller.untranscribed => 264.0 + draw_width(),
        Phase::Recording => 196.0 + draw_width(),
        Phase::Building => 170.0,
        Phase::Ready(_) => 318.0,
        Phase::NeedsScreenRecording => 318.0,
        Phase::Failed(_) => 380.0,
    }
}

/// Room for the Draw button, where the capsule has one (Linux Wayland).
fn draw_width() -> f32 {
    if draw_button() { 78.0 } else { 0.0 }
}

/// Square and opaque, not a pill (Linux X11 with no compositing manager).
fn square() -> bool {
    #[cfg(target_os = "linux")]
    let square = super::linux::square_capsule();
    #[cfg(not(target_os = "linux"))]
    let square = false;
    square
}

fn draw_button() -> bool {
    #[cfg(target_os = "linux")]
    let shown = super::linux::draw_button();
    #[cfg(not(target_os = "linux"))]
    let shown = false;
    shown
}

/// The window size for what the capsule shows.
pub(super) fn size_for(controller: &Controller) -> gpui::Size<gpui::Pixels> {
    size(px(width_for(controller)), px(HEIGHT))
}

pub(super) struct Capsule {
    controller: Entity<Controller>,
    width: f32,
    /// The capsule's own window (none in the fixture).
    native: Option<super::native::Handle>,
    _observe: Subscription,
}

pub(super) fn open(
    display: Display,
    controller: Entity<Controller>,
    cx: &mut App,
) -> Option<WindowHandle<Capsule>> {
    let initial = width_for(controller.read(cx));
    let bounds = gpui::Bounds {
        origin: point(px(((display.width - initial) / 2.0).max(0.0)), px(TOP)),
        size: size(px(initial), px(HEIGHT)),
    };
    cx.open_window(super::popup_options(display, bounds), |window, cx| {
        super::native::no_shadow(window);
        super::native::show_top_center(window, display, initial, HEIGHT, TOP, cx);
        cx.new(|cx| Capsule::new(controller, Some(window), cx))
    })
    .map_err(|e| tracing::warn!(error = %e, "Annotate couldn't open its capsule"))
    .ok()
}

impl Capsule {
    /// `window` is the capsule's own, which it resizes; the fixture passes
    /// none.
    pub(super) fn new(
        controller: Entity<Controller>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> Self {
        let width = width_for(controller.read(cx));
        let native = window.and_then(|window| super::native::handle(window));
        let observe = cx.observe(&controller, |this: &mut Self, controller, cx| {
            let wanted = width_for(controller.read(cx));
            if wanted != this.width {
                this.width = wanted;
                if let Some(native) = this.native.clone() {
                    cx.spawn(async move |_, cx| {
                        super::native::fit_top_center(&native, wanted, HEIGHT);
                        #[cfg(target_os = "linux")]
                        super::linux::resize(&native, wanted, HEIGHT, cx);
                        let _ = cx;
                    })
                    .detach();
                }
            }
            cx.notify();
        });
        Self {
            controller,
            width,
            native,
            _observe: observe,
        }
    }
}

fn button(
    theme: &Theme,
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(id)
        .flex_none()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .rounded_full()
        .text_size(px(TEXT))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .map(|b| {
            if primary {
                b.bg(theme.accent)
                    .text_color(theme.on_accent)
                    .hover(|s| s.bg(theme.accent_strong))
            } else {
                b.bg(theme.element_hover)
                    .text_color(theme.text)
                    .hover(|s| s.bg(theme.element_active))
            }
        })
        .child(label)
}

fn close(theme: &Theme, id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_size(px(14.0))
        .text_color(theme.text_muted)
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label)
        .hover(|s| s.bg(theme.element_hover))
        .group(id)
        // An svg paints in its own text colour, not its parent's.
        .child(
            crate::icons::icon(crate::icons::CLOSE)
                .size(px(12.0))
                .text_color(theme.text_muted)
                .group_hover(id, |s| s.text_color(theme.text)),
        )
}

/// Three bars that rise with the microphone level.
fn meter(theme: &Theme, level: f32) -> impl IntoElement {
    let level = (level * 6.0).clamp(0.0, 1.0);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.0))
        .h(px(14.0))
        .children([0.55, 1.0, 0.7].into_iter().map(move |weight| {
            div()
                .w(px(2.5))
                .h(px(3.0 + 11.0 * level * weight))
                .rounded_full()
                .bg(theme.text_muted)
        }))
}

impl Render for Capsule {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let controller = self.controller.read(cx);
        let phase = controller.phase.clone();
        let weak = self.controller.downgrade();
        let act = move |f: fn(&mut Controller, &mut Context<Controller>)| {
            let weak = weak.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                weak.update(cx, |c, cx| f(c, cx)).ok();
            }
        };
        let status = |dot: gpui::Hsla, text: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(div().flex_none().size(px(7.0)).rounded_full().bg(dot))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(TEXT))
                        .text_color(theme.text)
                        .child(text),
                )
        };
        let mut row = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(12.0))
            .pr(px(4.0));
        match phase {
            Phase::Idle => {}
            Phase::Starting => {
                row = row.child(status(theme.text_muted, "Starting…".into()));
            }
            Phase::Recording => {
                let elapsed = controller.started.map_or(Duration::ZERO, |s| s.elapsed());
                row = row
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(div().size(px(7.0)).rounded_full().bg(theme.danger))
                            .child(
                                div()
                                    .text_size(px(TEXT))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(clock(elapsed.as_millis() as u64)),
                            ),
                    )
                    .map(|row| {
                        if controller.untranscribed {
                            // The microphone records, but nothing will
                            // turn it into words.
                            row.child(
                                div()
                                    .id("annotate-untranscribed")
                                    .flex_none()
                                    .text_size(px(TEXT))
                                    .text_color(theme.warning)
                                    .cursor_pointer()
                                    .role(gpui::Role::Link)
                                    .aria_label("Not transcribing: open Voice settings")
                                    .child("Not transcribing")
                                    .on_click(|_, _, cx| super::open_voice_settings(cx)),
                            )
                        } else {
                            row.child(meter(&theme, controller.level))
                        }
                    })
                    .child(div().flex_1())
                    .when(draw_button(), |row| {
                        let on = controller.pen_toggled;
                        row.child(
                            button(
                                &theme,
                                "annotate-draw",
                                if on { "Drawing" } else { "Draw" },
                                on,
                            )
                            .on_click(act(Controller::toggle_pen)),
                        )
                    })
                    .child(
                        button(&theme, "annotate-stop", "Stop", true)
                            .on_click(act(Controller::finish)),
                    )
                    .child(
                        close(&theme, "annotate-discard", "Discard recording")
                            .on_click(act(Controller::cancel)),
                    );
            }
            Phase::Building => {
                row = row.child(status(theme.busy, "Building annotation…".into()));
            }
            Phase::Ready(bundle) => {
                let count = bundle.frames.len();
                let text = format!(
                    "Copied · {count} frame{}",
                    if count == 1 { "" } else { "s" }
                );
                row = row
                    .child(status(theme.success, text.into()))
                    .child(
                        button(&theme, "annotate-send", "Add to session", true)
                            .on_click(act(Controller::send_to_chat)),
                    )
                    .child(
                        button(&theme, "annotate-show", "Show", false)
                            .on_click(act(Controller::reveal)),
                    )
                    .child(
                        close(&theme, "annotate-close", "Close").on_click(act(Controller::dismiss)),
                    );
            }
            Phase::NeedsScreenRecording => {
                row = row
                    .child(status(theme.warning, "Needs Screen Recording".into()))
                    .child(
                        button(&theme, "annotate-allow", "Open Settings", true)
                            .on_click(act(Controller::open_privacy_settings)),
                    )
                    .child(
                        close(&theme, "annotate-close", "Close").on_click(act(Controller::dismiss)),
                    );
            }
            Phase::Failed(message) => {
                row = row.child(status(theme.danger, message)).child(
                    close(&theme, "annotate-close", "Close").on_click(act(Controller::dismiss)),
                );
            }
        }
        // No shadow: the window is the pill's size, so one would be cut off
        // at its edges. Square, it fills the window: nothing in it is clear.
        let square = square();
        div().size_full().when(!square, |d| d.p(px(1.0))).child(
            div()
                .size_full()
                .when(!square, |d| d.rounded_full())
                .bg(theme.surface_dialog)
                .border_1()
                .border_color(theme.border_strong)
                .font_family(crate::typography::effective_family_name(cx))
                .child(row),
        )
    }
}
