//! The send button's paint (docs/design/halterio-identity.md §8): the
//! flat primary plate (amber with an Ink arrow on Halterio; the solid accent
//! on themes without a brand plate) when there is something to send, a neutral
//! inactive disc while the composer is empty or sending is blocked. Queue and
//! Stop keep their own looks (the light disc, the stop square).

use gpui::{
    InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use super::SendButtonMode;
use crate::theme::Theme;

/// How the send disc is painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendPaint {
    /// Something to send: the primary plate.
    Ready,
    /// A message waits for the running turn: the light disc it always had.
    Queue,
    /// Nothing to send, or sending is blocked: neutral and plainly inactive.
    Inactive,
}

/// The paint for a Send/Queue button. Stop is drawn elsewhere. `acts` is
/// whether a click would do anything ([`super::Composer::send_acts`]).
pub(crate) fn send_paint(mode: SendButtonMode, blocked: bool, acts: bool) -> SendPaint {
    if blocked || !acts {
        SendPaint::Inactive
    } else if mode == SendButtonMode::Queue {
        SendPaint::Queue
    } else {
        SendPaint::Ready
    }
}

impl super::Composer {
    /// Whether a send now would carry anything: text, staged attachments,
    /// app shots or review comments, or a dictation in progress (the same
    /// test [`Self::button_mode`] makes).
    pub(super) fn has_sendable_content(&self, cx: &gpui::App) -> bool {
        let input = self.input.read(cx);
        input.dictation.phase.active()
            || super::composer_has_content(
                input.text(),
                self.staged().len(),
                self.staged_comments(cx).len(),
            )
    }

    /// Whether a click on Send (or Enter) would do anything: send what is
    /// there, or finish editing a queued message. Finishing an edit acts
    /// even with the text cleared, because it then removes the queued
    /// message, so the button must not look inactive.
    pub(super) fn send_acts(&self, cx: &gpui::App) -> bool {
        self.editing_queued.is_some() || self.has_sendable_content(cx)
    }
}

/// The 28 px send disc with its up arrow, painted per [`SendPaint`].
pub(crate) fn send_plate(
    id: &'static str,
    paint: SendPaint,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (arrow, inactive) = match paint {
        SendPaint::Ready => (theme.on_primary_plate(), false),
        SendPaint::Queue => (theme.bg, false),
        SendPaint::Inactive => (theme.text_muted.opacity(0.55), true), // contrast-exempt: disabled control
    };
    let (hover, pressed) = (theme.primary_plate_hover(), theme.primary_plate_pressed());
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size(px(28.0))
        .flex_none()
        .rounded_full()
        .map(|el| match paint {
            SendPaint::Ready => el.bg(theme.primary_plate()),
            SendPaint::Queue => el.bg(theme.text),
            SendPaint::Inactive => el.bg(theme.wash(0.09)),
        })
        .flex()
        .items_center()
        .justify_center()
        .when(!inactive, |el| {
            el.cursor_pointer().map(|el| match paint {
                SendPaint::Ready => el
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(pressed)),
                _ => el.hover(|s| s.opacity(0.88)),
            })
        })
        .child(
            crate::icons::icon(crate::icons::ARROW_UP)
                .size(px(14.0))
                .text_color(arrow),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plate_shows_only_when_there_is_something_to_send() {
        use SendButtonMode::{Queue, Send};
        assert_eq!(send_paint(Send, false, true), SendPaint::Ready);
        assert_eq!(send_paint(Send, false, false), SendPaint::Inactive);
        assert_eq!(send_paint(Send, true, true), SendPaint::Inactive);
        // A message for the running turn keeps the queue look.
        assert_eq!(send_paint(Queue, false, true), SendPaint::Queue);
        assert_eq!(send_paint(Queue, true, true), SendPaint::Inactive);
    }

    #[test]
    fn the_plate_falls_back_to_the_solid_accent_without_a_brand_plate() {
        use crate::theme::Appearance;
        use halterio_theme::{AccentSelection, SurfacePreference};
        let dark = Theme::dark();
        assert!(dark.has_brand_plate());
        let night = Theme::for_selection(
            Appearance::Dark,
            "halterio-night",
            AccentSelection::ThemeDefault,
            SurfacePreference::ThemeDefault,
        );
        assert!(!night.has_brand_plate());
        assert_ne!(dark.on_primary_plate(), dark.text);
    }
}
