//! Settings → General → Suggestions: whether the provider predicts the next
//! prompt after a turn (docs/design/prompt-suggestions.md). In the synced
//! preferences, so it holds on every device.

use gpui::{Context, Entity, Subscription, Task, div, prelude::*, px};
use halterio_rpc::methods;

use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

pub struct PromptSuggestionsCard {
    state: Entity<AppState>,
    error: Option<String>,
    task: Option<Task<()>>,
    _state: Subscription,
}

impl PromptSuggestionsCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            error: None,
            task: None,
            _state: state_sub,
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let on = !state.sidebar_preferences.prompt_suggestions.on;
        let Some(engine) = state.engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = serde_json::json!({ "op": "setPromptSuggestions", "on": on });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |card, cx| {
                if let Err(error) = result {
                    card.error = Some(crate::user_error::rpc("change this", &error));
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}

impl Render for PromptSuggestionsCard {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let on = self
            .state
            .read(cx)
            .sidebar_preferences
            .prompt_suggestions
            .on;
        let accent = theme.accent;
        let switch = div()
            .id("prompt-suggestions")
            .flex_none()
            .w(px(widgets::SWITCH_WIDTH))
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .role(gpui::Role::Switch)
            .aria_label("Suggest the next prompt")
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .focus_visible(move |style| style.border_2().border_color(accent))
            .cursor_pointer()
            .child(widgets::toggle_switch(&theme, on, "prompt-suggestions"))
            .on_click(cx.listener(|card, _, _, cx| card.toggle(cx)))
            .on_key_down(cx.listener(|card, event: &gpui::KeyDownEvent, _, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    card.toggle(cx);
                }
            }));
        widgets::section(
            &theme,
            "Suggestions",
            widgets::section_card(&theme).mt_0().child(
                widgets::card_row(&theme, false)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(widgets::row_title(&theme, "Suggest the next prompt"))
                            .child(widgets::meta_line(
                                &theme,
                                vec![
                                    div()
                                        .child(
                                            "After a reply, the empty composer shows what \
                                             you might say next. Tab takes it. Works with \
                                             Claude Code and Codex, and each one is a small \
                                             extra request on your plan. Open sessions pick \
                                             up a change once their agent restarts.",
                                        )
                                        .into_any_element(),
                                ],
                            )),
                    )
                    .child(switch),
            ),
        )
    }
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
        state.update(cx, |state, _| state.set_test_engine(engine));
        let card = cx.new(|cx| PromptSuggestionsCard::new(state, cx));
        card.update(cx, |card, cx| card.toggle(cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["params"]["op"], "setPromptSuggestions");
        assert_eq!(request["params"]["on"], false, "on by default");
    }
}
