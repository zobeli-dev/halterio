//! "From outside…" in a bug's Schedule (H15), beside "Add…": the automation
//! editor with a new automation that messages the bug when its webhook is
//! called (the outside prompt, six runs an hour), on the bug's computer.
//! Offered where "Add…" is and the bug's computer takes webhooks. Nothing is saved until the person saves; the
//! webhook's address and key come after that save.

use super::*;
use halterio_proto::HarnessId;

impl Shell {
    pub(super) fn render_outside_add(
        &mut self,
        add: Option<(Option<String>, String, HarnessId)>,
        chat_id: &str,
        name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (target, project, harness) = add?;
        let bug = chat_id.to_owned();
        Some(
            div()
                .id("hive-schedule-outside")
                .debug_selector(|| "hive-schedule-outside".into())
                .px(px(6.0))
                .py(px(2.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|style| style.bg(crate::theme::ink(0.08)))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.text_muted)
                .tooltip(crate::settings::widgets::text_tooltip(format!(
                    "Let something outside Halterio message {name}"
                )))
                .child(
                    icon(icons::GLOBE)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                )
                .child("From outside…")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (target, bug, project) = (target.clone(), bug.clone(), project.clone());
                    // Through the history, so Back returns to the bug.
                    this.open_nav_page(Route::Automations, NavEntry::Automations, cx);
                    let page = this.automations_page(cx);
                    page.update(cx, |page, cx| {
                        page.open_new_outside(target, bug, project, harness, cx)
                    });
                }))
                .into_any_element(),
        )
    }
}
