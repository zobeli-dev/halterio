//! The simpler interface (docs/design/ui-simplification.md), one opt-in
//! setting (`UiSettings::simple_ui`, ⋯ → Show → Simpler interface) that
//! turns on every proposal at once:
//!
//! - P1, two-line session rows: `shell/sidebar_two_line.rs`.
//! - P2, three sections: Needs you, Working (the attention group "Running"),
//!   and Later, one shelf for Snoozed and Settled. Pinned rows lead their
//!   own section with a pin instead of a Pinned section of their own.
//! - P3, a shorter nav: New session (the titlebar's `+`, ⌘N) and
//!   Automations (a footer button) leave the nav.
//! - P4–P7 live with the views they change; each checks
//!   [`crate::settings::simple_ui`].

use super::*;
use halterio_proto::view::AttentionGroup;

/// Nav rows the simpler interface hides, by their `sidebar_hidden_items` key.
const HIDDEN_NAV: [&str; 2] = ["new-session", "automations"];

/// The `(key, label)` an attention group's header carries. The key never
/// changes: it is stored with the open row's hold.
pub(super) fn attention_entry(simple: bool, group: AttentionGroup) -> (String, String) {
    let (key, label) = sidebar_attention::attention_group_entry(group);
    if simple && group == AttentionGroup::Running {
        (key, "Working".to_string())
    } else {
        (key, label)
    }
}

impl Shell {
    pub(super) fn simple_ui(&self) -> bool {
        self.settings.simple_ui
    }

    /// Turn the simpler interface on or off. The nav rows it hides go into
    /// `sidebar_hidden_items`, so ⋯ → Navigation keeps telling the truth and
    /// can bring one back; turning it off shows only the rows it hid.
    pub(super) fn set_simple_ui(&mut self, on: bool) {
        if self.settings.simple_ui == on {
            return;
        }
        self.settings.simple_ui = on;
        if on {
            for key in HIDDEN_NAV {
                if self.settings.sidebar_hidden_items.insert(key.to_string()) {
                    self.settings.simple_ui_hid.insert(key.to_string());
                }
            }
        } else {
            for key in std::mem::take(&mut self.settings.simple_ui_hid) {
                self.settings.sidebar_hidden_items.remove(&key);
            }
        }
    }

    /// Whether the footer carries Automations: the simpler interface took
    /// its nav row away.
    pub(super) fn automations_in_footer(&self) -> bool {
        self.simple_ui() && !self.sidebar_item_shown(sidebar_nav::NavItem::Automations.key())
    }

    /// The footer's Automations button, beside Settings, while the nav
    /// row is away.
    pub(super) fn render_footer_automations(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.automations_in_footer() {
            return None;
        }
        let open = matches!(self.route, Route::Automations);
        let id = "footer-automations";
        Some(
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label("Automations")
                .tooltip(crate::settings::widgets::text_tooltip("Automations"))
                .tab_index(0)
                .size(px(SIDEBAR_FOOTER_BUTTON_SIZE))
                .flex_none()
                .rounded(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(if open {
                    theme.glass_hover()
                } else {
                    motion::hover_blend(id, theme.glass_hover().opacity(0.0), theme.glass_hover())
                })
                .on_hover(motion::hover_listener(id))
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_nav_page(Route::Automations, NavEntry::Automations, cx)
                }))
                .child(
                    icon(icons::CLOCK_CIRCLE)
                        .size(px(15.0))
                        .text_color(if open {
                            theme.text
                        } else {
                            motion::hover_blend(id, theme.text_muted, theme.text)
                        }),
                )
                .into_any_element(),
        )
    }

    /// Whether a row wears the pin: the simpler interface has no Pinned
    /// section to say so.
    pub(super) fn sidebar_row_pinned(&self, chat_id: &str, cx: &App) -> bool {
        self.simple_ui() && self.sidebar_list_pins(cx).iter().any(|id| id == chat_id)
    }

    /// Snoozed sessions as rows of the Later shelf, each with when it comes
    /// back in place of its age.
    pub(super) fn later_snoozed_rows(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Vec<(SharedString, spaces::ActiveChatRow)> {
        self.schedule_snooze_wake(cx);
        let snoozed = self.snoozed_sidebar_chats(cx);
        let now = Utc::now();
        let local_now = chrono::Local::now();
        let model = self.sidebar_model(cx);
        let state = self.state.read(cx);
        snoozed
            .into_iter()
            .map(|(until, chat)| {
                let wake: SharedString = sidebar_snooze::local_ms(until)
                    .map(|at| sidebar_snooze::wake_label(at, local_now))
                    .unwrap_or_default()
                    .into();
                let status = state.display_status_for(&chat, now);
                (wake, self.sidebar_chat_data(status, chat, state, &model))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_reads_working_only_in_the_simpler_interface() {
        let (key, label) = attention_entry(true, AttentionGroup::Running);
        assert_eq!((key.as_str(), label.as_str()), ("running", "Working"));
        assert_eq!(attention_entry(false, AttentionGroup::Running).1, "Running");
        assert_eq!(
            attention_entry(true, AttentionGroup::NeedsYou).1,
            "Needs you"
        );
    }
}
