//! The overview: your automations as a table, the inbox, changes agents
//! proposed, and the template gallery.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use halterio_proto::automations::{
    AutomationTemplate, AutomationView, AutomationsSnapshot, PendingChange, RunStatus,
    TEMPLATE_CATEGORIES, TEMPLATES, Trigger, describe_trigger_in, diff_in,
};

use super::{AutomationsPage, Tab, clip, glyphs, when};
use crate::icons;
use crate::settings::widgets;
use crate::theme::Theme;

impl AutomationsPage {
    pub(super) fn render_overview(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let snapshot = self.snapshot.clone().unwrap_or_default();
        let unread = snapshot.inbox.len();
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(self.render_title(theme, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(
                        widgets::action_button(theme, widgets::ActionTone::Quiet)
                            .id("automations-create-with-agent")
                            .on_click(cx.listener(|page, _, _, cx| page.create_with_agent(cx)))
                            .child(
                                icons::icon(icons::MAGIC_STICK_3)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            )
                            .child("Create with agent"),
                    )
                    .child(
                        widgets::action_button(theme, widgets::ActionTone::Solid)
                            .id("automations-new")
                            .on_click(cx.listener(|page, _, _, cx| page.open_new(None, cx)))
                            .child(
                                icons::icon(icons::PLUS)
                                    .size(px(14.0))
                                    .text_color(theme.on_solid),
                            )
                            .child("New automation"),
                    ),
            );
        let mut column = super::column().child(header).child(widgets::page_subtitle(
            theme,
            if self.target.is_some() {
                "Agents that run on a schedule or when something happens, on your Cloud \
                 computer. It starts for its scheduled runs when it’s asleep."
            } else {
                "Agents that run on a schedule or when something happens, on this computer."
            },
        ));
        for change in &snapshot.pending {
            column = column.child(self.render_pending(theme, change, &snapshot, cx));
        }
        let tabs = div()
            .mt(px(22.0))
            .flex()
            .flex_row()
            .gap(px(4.0))
            .child(self.overview_tab(theme, Tab::Yours, "Yours".into(), cx))
            .child(self.overview_tab(
                theme,
                Tab::Inbox,
                if unread > 0 {
                    format!("Inbox · {unread}").into()
                } else {
                    "Inbox".into()
                },
                cx,
            ));
        column = column.child(tabs);
        column = match self.tab {
            Tab::Yours => column.child(self.render_table(theme, &snapshot, cx)),
            Tab::Inbox => column.child(self.render_inbox(theme, &snapshot, cx)),
        };
        column.child(self.render_gallery(theme, cx))
    }

    fn overview_tab(
        &mut self,
        theme: &Theme,
        tab: Tab,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.tab == tab;
        let key = if tab == Tab::Yours { "yours" } else { "inbox" };
        widgets::section_tab(
            theme,
            selected,
            if selected { 1.0 } else { 0.0 },
            SharedString::from(format!("automations-tab-{key}")),
            SharedString::from(format!("automations-tab-hover-{key}")),
        )
        .cursor_pointer()
        .on_click(cx.listener(move |page, _, _, cx| {
            page.tab = tab;
            cx.notify();
        }))
        .child(label)
        .into_any_element()
    }

    fn render_table(
        &mut self,
        theme: &Theme,
        snapshot: &AutomationsSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if snapshot.automations.is_empty() {
            return empty_state(
                theme,
                icons::CLOCK_CIRCLE,
                "No automations yet",
                "Pick a template below, or set one up yourself.",
            )
            .child(
                widgets::text_action(theme, widgets::ActionTone::Solid, "Set up manually")
                    .id("automations-empty-new")
                    .mt(px(14.0))
                    .on_click(cx.listener(|page, _, _, cx| page.open_new(None, cx))),
            )
            .into_any_element();
        }
        let head = |label: &'static str| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .child(label)
        };
        let mut card = widgets::section_card(theme).mt(px(12.0)).child(
            div()
                .mx(px(16.0))
                .py(px(10.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(div().flex_1().min_w(px(180.0)).child(head("Name")))
                .child(div().w(px(220.0)).flex_none().child(head("Trigger")))
                .child(div().w(px(96.0)).flex_none().child(head("Status")))
                .child(div().w(px(72.0)).flex_none().child(head("Tools"))),
        );
        for view in &snapshot.automations {
            card = card.child(self.render_table_row(theme, view, cx));
        }
        card.into_any_element()
    }

    fn render_table_row(
        &mut self,
        theme: &Theme,
        view: &AutomationView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = &view.automation;
        let id = a.id.clone();
        let trigger = a
            .triggers
            .iter()
            .find(|t| !matches!(t, Trigger::Manual))
            .cloned()
            .unwrap_or(Trigger::Manual);
        let extra = a
            .triggers
            .iter()
            .filter(|t| !matches!(t, Trigger::Manual))
            .count()
            .saturating_sub(1);
        let name_of = |id: &str| self.view_of(id).map(|v| v.automation.name.clone());
        let described = describe_trigger_in(&trigger, &name_of);
        let trigger_text = if matches!(trigger, Trigger::Manual) {
            "On demand".to_string()
        } else if extra > 0 {
            format!("{described} +{extra}")
        } else {
            described
        };
        let waits = super::unheld::waits(view).is_some();
        let (status, color) = if waits {
            (super::unheld::NEEDS_YOU, theme.warning)
        } else if view.error.is_some() && view.unheld.as_ref().is_none_or(|u| !u.needs_choice()) {
            ("Paused", theme.danger)
        } else if view.running > 0 {
            ("Running", theme.accent)
        } else if a.enabled {
            ("Active", theme.success)
        } else if view.stopped.is_some() {
            ("Stopped", theme.text_muted)
        } else {
            ("Inactive", theme.text_faint)
        };
        let mut sub = vec![view.project_name.clone().unwrap_or_default()];
        if let Some(line) =
            super::stopped::row_line(view).or_else(|| super::unheld::row_line(view))
        {
            sub.push(line);
        } else if let Some(next) = view.next_run_at {
            sub.push(format!("next {}", when(next)));
        } else if let Some(last) = &view.last_run
            && last.status != RunStatus::Skipped
        {
            sub.push(format!("last: {}", last.headline().to_lowercase()));
        }
        let sub: Vec<String> = sub.into_iter().filter(|s| !s.is_empty()).collect();
        let mut tools = div().flex().flex_row().gap(px(4.0));
        if a.memory {
            let (path, tint) = glyphs::tool("memory", theme);
            tools = tools.child(glyphs::glyph(path, tint.unwrap_or(theme.text_muted), 15.0));
        }
        for tool in a.tools.iter().take(4) {
            let (path, tint) = glyphs::tool(&tool.kind, theme);
            tools = tools.child(glyphs::glyph(path, tint.unwrap_or(theme.text_muted), 15.0));
        }
        div()
            .id(SharedString::from(format!("automation-row-{}", a.id)))
            .mx(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(widgets::row_divider(theme))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .on_click(cx.listener(move |page, _, _, cx| page.open_automation(&id, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(glyphs::harness(theme, a.action.harness, 16.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(widgets::row_title(theme, a.name.clone()))
                                    .when(super::unheld::has_full_access(view), |el| {
                                        el.child(
                                            icons::icon(icons::DANGER_TRIANGLE)
                                                .size(px(12.0))
                                                .text_color(theme.warning),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_muted)
                                    .child(sub.join(" · ")),
                            ),
                    ),
            )
            .child(
                div()
                    .w(px(220.0))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(glyphs::glyph(
                        glyphs::trigger(&trigger),
                        theme.text_muted,
                        14.0,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text)
                            .child(trigger_text),
                    ),
            )
            .child(
                div()
                    .w(px(96.0))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text_muted)
                    .child(div().size(px(7.0)).rounded_full().bg(color))
                    .child(status),
            )
            .child(
                div()
                    .w(px(72.0))
                    .flex_none()
                    .child(if a.memory || !a.tools.is_empty() {
                        tools.into_any_element()
                    } else {
                        div()
                            .text_color(theme.text_faint)
                            .child("–")
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_inbox(
        &mut self,
        theme: &Theme,
        snapshot: &AutomationsSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if snapshot.inbox.is_empty() {
            return empty_state(
                theme,
                icons::AUTOMATION_INBOX,
                "Nothing new",
                "Findings, questions and failures land here. Runs with nothing to do are archived.",
            )
            .into_any_element();
        }
        let names: std::collections::HashMap<&str, &str> = snapshot
            .automations
            .iter()
            .map(|v| (v.automation.id.as_str(), v.automation.name.as_str()))
            .collect();
        let mut card = widgets::section_card(theme).mt(px(8.0));
        for (ix, run) in snapshot.inbox.iter().enumerate() {
            let name = names
                .get(run.automation_id.as_str())
                .copied()
                .unwrap_or("Automation");
            card = card.child(self.render_run_row(theme, run, Some(name), ix == 0, true, cx));
        }
        div()
            .flex()
            .flex_col()
            .child(
                div().mt(px(8.0)).flex().justify_end().child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Mark all read")
                        .id("automations-inbox-all-read")
                        .on_click(cx.listener(|page, _, _, cx| page.mark_all_read(cx))),
                ),
            )
            .child(card)
            .into_any_element()
    }

    fn render_pending(
        &mut self,
        theme: &Theme,
        change: &PendingChange,
        snapshot: &AutomationsSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = change
            .automation_id
            .as_deref()
            .and_then(|id| snapshot.automation(id))
            .map(|v| &v.automation);
        let name_of = |id: &str| snapshot.automation(id).map(|v| v.automation.name.clone());
        let lines = diff_in(current, &change.proposed, &name_of);
        let title = match current {
            Some(a) => format!("An agent proposed changes to \u{201c}{}\u{201d}", a.name),
            None => format!(
                "An agent proposed a new automation: \u{201c}{}\u{201d}",
                change.proposed.name
            ),
        };
        let mut table = div().mt(px(10.0)).flex().flex_col().gap(px(6.0));
        for line in lines {
            let risky = matches!(
                line.field.as_str(),
                "permissions" | "preflight" | "filters" | "tools"
            );
            table = table.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_none()
                            .text_color(if risky {
                                theme.warning
                            } else {
                                theme.text_muted
                            })
                            .child(line.field.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .when_some(line.before.clone(), |el, before| {
                                el.child(
                                    div()
                                        .font_family(theme.font_mono.clone())
                                        .text_color(theme.diff_del)
                                        .child(format!("− {}", clip(&before, 300))),
                                )
                            })
                            .when_some(line.after.clone(), |el, after| {
                                el.child(
                                    div()
                                        .font_family(theme.font_mono.clone())
                                        .text_color(theme.diff_add)
                                        .child(format!("+ {}", clip(&after, 300))),
                                )
                            }),
                    ),
            );
        }
        let approve = change.id.clone();
        let reject = change.id.clone();
        let full_access = change.proposed.action.full_access();
        let unheld = super::unheld::pending_text(change);
        widgets::section_card(theme)
            .mt(px(16.0))
            .border_1()
            .border_color(theme.warning.opacity(0.35))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(14.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(glyphs::glyph(icons::BOT, theme.warning, 16.0))
                            .child(widgets::row_title(theme, title)),
                    )
                    .when_some(change.note.clone(), |el, note| {
                        el.child(widgets::meta_line(
                            theme,
                            vec![div().child(note).into_any_element()],
                        ))
                    })
                    .when(full_access, |el| {
                        el.child(widgets::warning_strip(
                            theme,
                            "This gives the agent full access to this computer, unattended.",
                        ))
                    })
                    .when_some(unheld, |el, text| {
                        el.child(widgets::warning_strip(theme, text))
                    })
                    .child(table)
                    .child(
                        div()
                            .mt(px(12.0))
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Reject")
                                    .id(SharedString::from(format!("pending-reject-{}", change.id)))
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.resolve(&reject, false, cx)
                                    })),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Solid, "Approve")
                                    .id(SharedString::from(format!(
                                        "pending-approve-{}",
                                        change.id
                                    )))
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.resolve(&approve, true, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_gallery(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let category = self.category;
        let mut tabs = div().flex().flex_row().flex_wrap().gap(px(2.0));
        for (id, label) in TEMPLATE_CATEGORIES {
            let selected = id == category;
            tabs = tabs.child(
                widgets::section_tab(
                    theme,
                    selected,
                    if selected { 1.0 } else { 0.0 },
                    SharedString::from(format!("template-tab-{id}")),
                    SharedString::from(format!("template-tab-hover-{id}")),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.category = id;
                    cx.notify();
                }))
                .child(label),
            );
        }
        let mut grid = div().mt(px(12.0)).grid().grid_cols(3).gap(px(12.0));
        for template in TEMPLATES.iter().filter(|t| t.in_category(category)) {
            grid = grid.child(self.render_template_card(theme, template, cx));
        }
        div()
            .mt(px(40.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(widgets::section_label(theme, "Start from a template"))
            .child(tabs)
            .child(grid)
            .into_any_element()
    }

    fn render_template_card(
        &mut self,
        theme: &Theme,
        template: &'static AutomationTemplate,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (path, tint) = glyphs::template(template.icon, theme);
        let chip = |key: &str, label: &str| {
            let (path, tint) = glyphs::chip(key, theme);
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(glyphs::glyph(path, tint.unwrap_or(theme.text_muted), 13.0))
                .child(label.to_string())
        };
        let id = template.id;
        div()
            .id(SharedString::from(format!("template-{}", template.id)))
            .min_w_0()
            .p(px(16.0))
            .rounded(px(12.0))
            .bg(widgets::block_fill(theme))
            .border_1()
            .border_color(theme.border.opacity(0.0))
            .hover(|s| s.border_color(theme.border))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.open_new(Some(id), cx)))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .child(glyphs::glyph(path, tint, 22.0))
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(3.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border)
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text)
                            .child("Use"),
                    ),
            )
            .child(
                div()
                    .mt(px(14.0))
                    .text_size(crate::typography::ui_rems(13.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(template.name),
            )
            .child(
                div()
                    .mt(px(4.0))
                    .h(px(36.0))
                    .overflow_hidden()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(crate::typography::ui_rems(18.0))
                    .text_color(theme.text_muted)
                    .child(template.description),
            )
            .child(
                div()
                    .mt(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_muted)
                    .child(chip(template.trigger_icon, template.trigger))
                    .child(
                        icons::icon(icons::ARROW_RIGHT)
                            .size(px(11.0))
                            .text_color(theme.text_faint),
                    )
                    .child(chip(template.output_icon, template.output)),
            )
            .into_any_element()
    }
}

/// An empty block with a large glyph, a title and a line under it.
fn empty_state(theme: &Theme, path: &'static str, title: &str, body: &str) -> gpui::Div {
    div()
        .mt(px(12.0))
        .py(px(36.0))
        .rounded(px(12.0))
        .bg(widgets::block_fill(theme))
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .size(px(52.0))
                .rounded_full()
                .bg(theme.wash(0.08))
                .flex()
                .items_center()
                .justify_center()
                .child(glyphs::glyph(path, theme.text_muted, 26.0)),
        )
        .child(
            div()
                .mt(px(14.0))
                .text_size(crate::typography::ui_rems(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title.to_string()),
        )
        .child(
            div()
                .mt(px(4.0))
                .text_size(crate::typography::ui_rems(12.5))
                .text_color(theme.text_muted)
                .child(body.to_string()),
        )
}
