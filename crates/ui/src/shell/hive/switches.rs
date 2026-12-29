//! The end of a bug's Overview (H18, docs/design/hive.md §6): the switches
//! its right-click menu also has, as switches, and "Edit…".

use super::*;
use crate::settings::widgets;

impl Shell {
    pub(super) fn render_overview_settings(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bug =
            halterio_proto::hive::bug(&self.state.read(cx).sidebar_preferences.hive, chat_id)?;
        let id = chat_id.to_owned();
        let rows = [
            (
                "news",
                "Pull request news",
                "Checks and reviews on its crew’s pull requests wake it",
                bug.pull_request_news,
                HiveAction::PullRequestNews(id.clone(), !bug.pull_request_news),
            ),
            (
                "tidy",
                "Tidy its notes at night",
                "Some nights it shortens NOTES.md and keeps the old text",
                bug.tidy_notes,
                HiveAction::TidyNotes(id.clone(), !bug.tidy_notes),
            ),
            (
                "paused",
                "Paused",
                "What would wake it waits until you resume it",
                bug.paused,
                HiveAction::Paused(id.clone(), !bug.paused),
            ),
        ];
        let hover = theme.glass_hover();
        let rows = rows.map(|(key, label, line, on, action)| {
            popover::keyboard_button(div(), theme)
                .id(SharedString::from(format!("hive-overview-setting-{key}")))
                .debug_selector(move || format!("hive-overview-setting-{key}"))
                .role(gpui::Role::Switch)
                .aria_label(label)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .flex_none()
                .px(px(8.0))
                .py(px(7.0))
                .gap(px(12.0))
                .flex()
                .flex_row()
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(move |el| el.bg(hover))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text.opacity(0.9))
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_faint)
                                .child(line),
                        ),
                )
                .child(widgets::toggle_switch(
                    theme,
                    on,
                    format!("hive-{key}-{chat_id}"),
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_hive_action(action.clone(), cx);
                }))
        });
        Some(
            div()
                .id("hive-overview-settings")
                .debug_selector(|| "hive-overview-settings".into())
                .flex_none()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mt(px(20.0))
                        .mb(px(6.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child("Settings"),
                )
                .children(rows)
                .child(
                    div().mt(px(6.0)).flex().child(
                        outcome::small(widgets::ActionTone::Filled, "Edit…", theme)
                            .id("hive-overview-edit")
                            .debug_selector(|| "hive-overview-edit".into())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_hive_action(HiveAction::Edit(id.clone()), cx);
                            })),
                    ),
                )
                .into_any_element(),
        )
    }
}
