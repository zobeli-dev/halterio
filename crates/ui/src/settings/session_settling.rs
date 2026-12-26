//! Settings → General → Sessions: when sessions settle on their own
//! (docs/design/inbox.md, T3 and T4). The settings are in the synced
//! preferences, so they hold on every device.

use gpui::{AnyElement, Context, Entity, Subscription, Task, div, prelude::*, px};
use halterio_proto::settle::IDLE_DAYS_CHOICES;
use halterio_rpc::methods;

use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

fn idle_days_label(days: u32) -> String {
    match days {
        0 => "Off".to_owned(),
        1 => "1 day".to_owned(),
        days => format!("{days} days"),
    }
}

pub struct SessionSettlingCard {
    state: Entity<AppState>,
    idle_select: widgets::SelectState,
    error: Option<String>,
    task: Option<Task<()>>,
    _state: Subscription,
}

impl SessionSettlingCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            idle_select: widgets::SelectState::default(),
            error: None,
            task: None,
            _state: state_sub,
        }
    }

    fn toggle_on_merge(&mut self, cx: &mut Context<Self>) {
        let on = !self.state.read(cx).sidebar_preferences.settle.on_merge;
        self.save(serde_json::json!({ "op": "setSettleOnMerge", "on": on }), cx);
    }

    /// IM4: "Fix failing checks" for pull requests linked from now on.
    fn toggle_auto_fix_ci(&mut self, cx: &mut Context<Self>) {
        let on = !self.state.read(cx).sidebar_preferences.auto_fix_ci.on;
        self.save(serde_json::json!({ "op": "setAutoFixCi", "on": on }), cx);
    }

    fn set_idle_days(&mut self, days: u32, cx: &mut Context<Self>) {
        self.save(serde_json::json!({ "op": "setSettleIdleDays", "days": days }), cx);
    }

    fn save(&mut self, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |card, cx| {
                if let Err(error) = result {
                    card.error = Some(crate::user_error::describe("change this", &error));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn render_on_merge_switch(
        &self,
        on: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_switch(
            "settle-on-merge",
            "Settle when the pull request merges",
            on,
            Self::toggle_on_merge,
            theme,
            cx,
        )
    }

    fn render_switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        toggle: fn(&mut Self, &mut Context<Self>),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        div()
            .id(id)
            .flex_none()
            .w(px(widgets::SWITCH_WIDTH))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .role(gpui::Role::Switch)
            .aria_label(label)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .focus_visible(move |style| style.border_2().border_color(accent))
            .cursor_pointer()
            .child(widgets::toggle_switch(theme, on, id))
            .on_click(cx.listener(move |card, _, _, cx| toggle(card, cx)))
            .on_key_down(cx.listener(move |card, event: &gpui::KeyDownEvent, _, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    toggle(card, cx);
                }
            }))
            .into_any_element()
    }

    fn render_idle_select(
        &self,
        days: u32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        widgets::select(
            "settle-idle-days",
            "Settle idle sessions",
            theme,
            |card: &mut Self| &mut card.idle_select,
        )
        .options(
            IDLE_DAYS_CHOICES
                .into_iter()
                .map(|days| widgets::SelectOption::new(idle_days_label(days))),
            IDLE_DAYS_CHOICES
                .iter()
                .position(|choice| *choice == days)
                .unwrap_or_default(),
        )
        .width(112.0)
        .on_select(|card, ix, _, cx| card.set_idle_days(IDLE_DAYS_CHOICES[ix], cx))
        .render(&self.idle_select, cx)
    }
}

impl Render for SessionSettlingCard {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let settle = &self.state.read(cx).sidebar_preferences.settle;
        let (on, idle_days) = (settle.on_merge, settle.idle_days);
        let auto_fix = self.state.read(cx).sidebar_preferences.auto_fix_ci.on;
        widgets::section(
            &theme,
            "Sessions",
            widgets::section_card(&theme)
                .mt_0()
                .child(
                    widgets::card_row(&theme, true)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(widgets::row_title(
                                    &theme,
                                    "Settle when the pull request merges",
                                ))
                                .child(widgets::meta_line(
                                    &theme,
                                    vec![
                                        div()
                                            .child(
                                                "Sessions move to Settled once they have nothing \
                                                 left open. The session menu overrides this.",
                                            )
                                            .into_any_element(),
                                    ],
                                )),
                        )
                        .child(self.render_on_merge_switch(on, &theme, cx)),
                )
                .child(
                    widgets::card_row(&theme, false)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(widgets::row_title(&theme, "Settle idle sessions"))
                                .child(widgets::meta_line(
                                    &theme,
                                    vec![
                                        div()
                                            .child(
                                                "Untouched sessions move to Settled, unless \
                                                 pinned, snoozed or unread.",
                                            )
                                            .into_any_element(),
                                    ],
                                )),
                        )
                        .child(self.render_idle_select(idle_days, &theme, cx)),
                )
                .child(
                    widgets::card_row(&theme, false)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(widgets::row_title(
                                    &theme,
                                    "Fix failing checks on new pull requests",
                                ))
                                .child(widgets::meta_line(
                                    &theme,
                                    vec![
                                        div()
                                            .child(
                                                "When a session’s pull request fails its checks, ask that session to fix them and push, up to 3 times. It never merges. The session card overrides this.",
                                            )
                                            .into_any_element(),
                                    ],
                                )),
                        )
                        .child(self.render_switch(
                            "auto-fix-ci",
                            "Fix failing checks on new pull requests",
                            auto_fix,
                            Self::toggle_auto_fix_ci,
                            &theme,
                            cx,
                        )),
                )
                .child(keep_details_open_row(&theme, cx)),
        )
    }
}

/// "Keep session details open": the session card floating over a narrow
/// conversation stays until its button hides it. A choice about this
/// window, so it is saved with this device's settings, not synced.
fn keep_details_open_row(theme: &Theme, cx: &gpui::App) -> AnyElement {
    let on = crate::settings::session_info_pinned(cx);
    widgets::card_row(theme, false)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(theme, "Keep session details open"))
                .child(widgets::meta_line(
                    theme,
                    vec![
                        div()
                            .child(
                                "When the window is too narrow to show session details beside the conversation, they stay open over it until you press their button again.",
                            )
                            .into_any_element(),
                    ],
                )),
        )
        .child(
            widgets::toggle_switch(theme, on, "session-details-pinned")
                .id("session-details-pinned-toggle")
                .debug_selector(|| "session-details-pinned-toggle".into())
                .tab_index(0)
                .role(gpui::Role::Switch)
                .aria_label("Keep session details open")
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focus_visible({
                    let accent = theme.accent;
                    move |s| s.border_2().border_color(accent)
                })
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |s| {
                        s.session_info_pinned = !on;
                    });
                    cx.refresh_windows();
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_switch_asks_for_the_opposite_of_what_it_shows(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (_replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out, inbound,
        ));
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, _| {
            state.set_test_engine(engine);
            state.sidebar_preferences.settle.on_merge = false;
        });
        let card = cx.new(|cx| SessionSettlingCard::new(state, cx));
        card.update(cx, |card, cx| card.toggle_on_merge(cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["params"]["op"], "setSettleOnMerge");
        assert_eq!(request["params"]["on"], true);

        card.update(cx, |card, cx| card.set_idle_days(7, cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["params"]["op"], "setSettleIdleDays");
        assert_eq!(request["params"]["days"], 7);

        card.update(cx, |card, cx| card.toggle_auto_fix_ci(cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["params"]["op"], "setAutoFixCi");
        assert_eq!(request["params"]["on"], true);
    }

    #[test]
    fn the_periods_read_as_a_person_would_say_them() {
        let labels = IDLE_DAYS_CHOICES.map(idle_days_label);
        assert_eq!(labels, ["Off", "1 day", "3 days", "7 days", "14 days"]);
    }
}
