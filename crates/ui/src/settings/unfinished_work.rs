//! Settings → General → Unfinished work: restart Halterio without picking
//! work back up, or start what such a start left waiting
//! (`halterio_engine::boot_hold`). The shell does both.

use gpui::{Context, div, prelude::*, px};
use halterio_engine::boot_hold::HoldReason;

use crate::settings::shortcuts::{ShortcutsEvent, ShortcutsPage};
use crate::settings::widgets::{self, ActionTone};
use crate::theme::Theme;

pub(super) fn section(
    theme: &Theme,
    held: Option<HoldReason>,
    cx: &mut Context<ShortcutsPage>,
) -> gpui::Div {
    // The row keeps its title: it is what Settings search jumps to.
    let (body, button, event) = match held {
        None => (
            "Halterio picks work back up when it starts: turns that were cut off, retries, \
             scheduled messages, goals and automations. This restarts it and leaves all of that \
             until you start it. Anything running now is interrupted.",
            "Restart",
            ShortcutsEvent::RestartWithoutResuming,
        ),
        Some(HoldReason::Copy) => (
            "Halterio’s data folder was copied or moved, so scheduled messages, retries, goals \
             and automations wait. If you use Halterio here from now on, start them.",
            "This is my Halterio now",
            ShortcutsEvent::StartWaitingWork,
        ),
        Some(HoldReason::Asked | HoldReason::Local) => (
            "Halterio started that way. Scheduled messages, retries, goals and automations wait until you start them. \
             Sessions that were cut off continue when you send them a message.",
            "Start waiting work",
            ShortcutsEvent::StartWaitingWork,
        ),
    };
    widgets::section(
        theme,
        "Unfinished work",
        widgets::section_card(theme).mt_0().child(
            widgets::card_row(theme, false)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(theme, "Restart without resuming"))
                        .child(widgets::meta_line(
                            theme,
                            vec![div().child(body).into_any_element()],
                        )),
                )
                .child(
                    widgets::text_action(theme, ActionTone::Filled, button)
                        .id("unfinished-work")
                        .debug_selector(|| "unfinished-work".into())
                        .flex_none()
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone()))),
                ),
        ),
    )
}
