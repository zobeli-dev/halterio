//! The small pieces the line, the tabs and the transcript rows share: a
//! program's state dot or check, the small raised Stop / Show button, and a
//! program tab's two-line tooltip.

use gpui::{
    AnyElement, App, AppContext as _, Div, Hsla, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, prelude::*, px,
};

use super::model::{Mark, Tooltip};
use crate::theme::Theme;

/// A small round dot (a program's state).
pub fn dot(color: Hsla, size: f32) -> Div {
    div().flex_none().size(px(size)).rounded_full().bg(color)
}

/// The mark in front of a program's tab title: a busy dot while it runs,
/// the check for exit code 0, a danger dot for another code, a faint dot
/// when stopped. `size` is the glyph box (the dot is smaller, centered).
pub fn mark(mark: Mark, size: f32, theme: &Theme) -> AnyElement {
    let boxed = |child: AnyElement| {
        div()
            .flex_none()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .child(child)
            .into_any_element()
    };
    match mark {
        Mark::Passed => boxed(
            crate::icons::icon(crate::icons::CHECK)
                .size(px(size - 2.0))
                .text_color(theme.success)
                .into_any_element(),
        ),
        Mark::Running => boxed(dot(theme.busy, 7.0).into_any_element()),
        Mark::Failed => boxed(dot(theme.danger, 7.0).into_any_element()),
        Mark::Stopped => boxed(dot(theme.text_faint, 7.0).into_any_element()),
    }
}

/// What a small button does, for its glyph.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The stop glyph in danger, then "Stop".
    Stop,
    /// "Show", no glyph.
    Show,
}

/// The app's small raised button ("Stop", "Show"): a quiet raised fill,
/// 22 px tall. `disabled` while its call is out. The caller adds the id
/// and the click.
pub fn small_button(kind: ButtonKind, disabled: bool, theme: &Theme) -> Div {
    let hover = theme.surface_raised_hover;
    let label = match kind {
        ButtonKind::Stop if disabled => "Stopping\u{2026}",
        ButtonKind::Stop => "Stop",
        ButtonKind::Show => "Show",
    };
    crate::popover::keyboard_button(div(), theme)
        .flex_none()
        .h(px(22.0))
        .px(px(7.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .rounded(px(6.0))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.hairline(0.06))
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text)
        .when(kind == ButtonKind::Stop, |button| {
            button.child(
                crate::icons::icon(crate::icons::STOP)
                    .size(px(11.0))
                    .text_color(theme.danger),
            )
        })
        .child(SharedString::from(label))
        .map(|button| {
            if disabled {
                // contrast-exempt: a disabled control.
                button.opacity(0.6)
            } else {
                button.cursor_pointer().hover(move |s| s.bg(hover))
            }
        })
}

/// A program tab's hover note: "backend · `docker compose up`", then
/// "Started by the agent 4 min ago in apps/admin · PowerShell".
pub struct ProgramTooltip {
    tooltip: Tooltip,
}

impl Render for ProgramTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        let card = div()
            .max_w(px(420.0))
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .bg(crate::popover::surface_bg(theme))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .text_size(px(11.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(SharedString::from(self.tooltip.name.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_faint)
                            .child("\u{b7}"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.font_mono.clone())
                            .text_color(theme.text_muted)
                            .child(SharedString::from(self.tooltip.command.clone())),
                    ),
            )
            .child(
                div()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(self.tooltip.detail.clone())),
            );
        crate::frost::frosted(6.0, crate::frost::MENU_BLUR, card)
    }
}

/// `.tooltip(...)` builder for a [`ProgramTooltip`].
pub fn program_tooltip(tooltip: Tooltip) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |_, cx| {
        cx.new(|_| ProgramTooltip {
            tooltip: tooltip.clone(),
        })
        .into()
    }
}
