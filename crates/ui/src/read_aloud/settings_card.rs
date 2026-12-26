//! IM31: Settings → Voice, the "Read aloud" card.

use super::ReadAloudSettings;
use crate::{
    settings::{self, widgets},
    theme::Theme,
};
use gpui::{App, IntoElement, ParentElement, Styled, div, prelude::*, px};

fn set(cx: &mut App, change: impl FnOnce(&mut ReadAloudSettings)) {
    settings::update(settings::SavePolicy::Immediate, cx, |s| {
        change(&mut s.read_aloud)
    });
    if !settings::current(cx).read_aloud.enabled {
        super::stop(cx);
    }
    cx.refresh_windows();
}

fn switch(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    on: bool,
    enabled: bool,
    change: fn(&mut ReadAloudSettings, bool),
) -> gpui::AnyElement {
    let toggle = move |cx: &mut App| set(cx, |s| change(s, !on));
    widgets::toggle_switch(theme, on, id)
        .id(id)
        .tab_index(0)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .when(!enabled, |el| el.opacity(0.4))
        .when(enabled, |el| {
            el.cursor_pointer()
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                .on_click(move |_, _, cx| toggle(cx))
                .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        toggle(cx);
                    }
                })
                .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| toggle(cx))
        })
        .into_any_element()
}

fn row(
    theme: &Theme,
    first: bool,
    title: &'static str,
    meta: String,
    control: gpui::AnyElement,
) -> gpui::Div {
    widgets::card_row(theme, first)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .flex()
                .flex_col()
                .child(widgets::row_title(theme, title))
                .child(widgets::meta_line(
                    theme,
                    meta.split(" · ")
                        .map(|part| part.to_owned().into_any_element())
                        .collect(),
                )),
        )
        .child(control)
}

/// The card, under Dictation on the Voice page. `dictation`: it is on and
/// its model ready (the Voice page knows; it is drawing that card now).
pub fn card(theme: &Theme, dictation: bool, cx: &App) -> gpui::Div {
    let s = settings::current(cx).read_aloud;
    let voice = super::voice_found(cx);
    let first = row(
        theme,
        true,
        "Read answers aloud",
        if voice {
            "Adds Read aloud beside Copy · Uses this computer’s voice".to_owned()
        } else {
            no_voice().to_owned()
        },
        switch(
            theme,
            "read-aloud-enabled",
            "Read answers aloud",
            s.enabled && voice,
            voice,
            |s, on| s.enabled = on,
        ),
    );
    let mut card = widgets::section_card(theme).child(first);
    if s.enabled && voice {
        card = card
            .child(row(
                theme,
                false,
                "Read when an answer finishes",
                "Only the session you’re looking at · Any key stops it".to_owned(),
                switch(
                    theme,
                    "read-aloud-auto",
                    "Read when an answer finishes",
                    s.auto_read,
                    true,
                    |s, on| s.auto_read = on,
                ),
            ))
            .child(row(
                theme,
                false,
                "Reply by voice",
                if dictation {
                    "Starts dictation when reading ends · You still send".to_owned()
                } else {
                    "Turn on Dictation to use it".to_owned()
                },
                switch(
                    theme,
                    "read-aloud-reply",
                    "Reply by voice",
                    s.reply_by_voice && dictation,
                    dictation,
                    |s, on| s.reply_by_voice = on,
                ),
            ));
    }
    card
}

fn no_voice() -> &'static str {
    if cfg!(any(target_os = "macos", windows)) {
        "This computer has no voice to read with"
    } else {
        "Needs a voice: install espeak-ng"
    }
}
