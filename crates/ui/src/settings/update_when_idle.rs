//! Settings → About → Version: "Restart to update when idle" (IM23,
//! `crate::app_update::idle_restart`). Off by default; kept on this computer.

use gpui::{AnyElement, App, Context, SharedString, div, prelude::*, px};

use super::widgets;
use crate::app_update::AppUpdate;
use crate::theme::Theme;

const TITLE: &str = "Restart to update when idle";

/// The row's help: what the switch does here, or why it can't.
fn help(self_updating: bool) -> &'static str {
    if self_updating {
        "Once an update has downloaded, Halterio restarts into it after 15 minutes without a \
         running session, an open terminal, unsent text, a dialog or your input."
    } else {
        "This copy of Halterio doesn’t update itself."
    }
}

fn toggle<V: 'static>(cx: &mut Context<V>) {
    let Some(update) = AppUpdate::global(cx) else {
        return;
    };
    let on = !update.read(cx).idle_restart_enabled();
    if let Err(error) = update.update(cx, |update, cx| update.set_idle_restart(on, cx)) {
        let message = crate::user_error::describe("save the update setting", error);
        crate::toast::error(cx, message);
    }
    cx.notify();
}

/// The row, for the Version card. `None` without an updater (fixtures, tests).
pub fn row<V: 'static>(theme: &Theme, cx: &mut Context<V>) -> Option<AnyElement> {
    let update = AppUpdate::global(cx)?;
    let (on, self_updating) = {
        let update = update.read(cx);
        (update.idle_restart_enabled(), update.self_updating() || fixture_self_updating(cx))
    };
    let accent = theme.accent;
    let switch = div()
        .id("update-when-idle-toggle")
        .flex_none()
        .w(px(widgets::SWITCH_WIDTH))
        .h(px(40.0))
        .flex()
        .items_center()
        .justify_center()
        .role(gpui::Role::Switch)
        .aria_label(TITLE)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .child(widgets::toggle_switch(theme, on, "update-when-idle-toggle"))
        .when(!self_updating, |el| el.opacity(0.55))
        .when(self_updating, |el| {
            el.tab_index(0)
                .cursor_pointer()
                .focus_visible(move |style| style.border_2().border_color(accent))
                .on_click(cx.listener(|_, _, _, cx| toggle(cx)))
                .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                    if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        toggle(cx);
                    }
                }))
        });
    Some(
        widgets::card_row(theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(theme, TITLE))
                    .child(widgets::meta_line(
                        theme,
                        vec![
                            div()
                                .child(SharedString::from(help(self_updating)))
                                .into_any_element(),
                        ],
                    )),
            )
            .child(switch)
            .into_any_element(),
    )
}

/// Fixtures show the switch as on a self-updating install.
fn fixture_self_updating(_cx: &App) -> bool {
    cfg!(feature = "about-settings-fixture") && std::env::var_os("HALTERIO_FIXTURE_SELF_UPDATING").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_says_what_holds_it_back() {
        assert!(help(true).contains("15 minutes"));
        assert!(help(false).contains("doesn’t update itself"));
    }
}
