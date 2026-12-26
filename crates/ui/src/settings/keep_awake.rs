//! Settings → General → Power: keep this computer awake while agents work
//! (IM2, `halterio_engine::keep_awake`). The engine holds the sleep hold and
//! keeps the choice, so it holds after the window closes. The card always
//! addresses this computer's own engine.

use gpui::{Context, Entity, Render, Subscription, Task, Window, div, prelude::*, px};
use halterio_engine::keep_awake::{KeepAwakeMode, KeepAwakeStatus};
use halterio_rpc::methods;

use super::widgets;
use crate::popover::Loadable;
use crate::state::AppState;
use crate::theme::Theme;

const TITLE: &str = "Keep this computer awake";
const HELP: &str = "Holds off idle sleep, on battery too. The display can still turn \
                    off, and closing a laptop’s lid still puts it to sleep.";

pub struct KeepAwakeCard {
    state: Entity<AppState>,
    select: widgets::SelectState,
    status: Loadable<KeepAwakeStatus>,
    saving: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    _state: Subscription,
}

impl KeepAwakeCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        // Load once an engine is there (the page can open before it is).
        let subscription = cx.observe(&state, |card, _, cx| {
            if matches!(card.status, Loadable::Idle) && card.state.read(cx).engine().is_some() {
                card.request(None, cx);
            }
        });
        let mut card = Self {
            state,
            select: widgets::SelectState::default(),
            status: Loadable::Idle,
            saving: false,
            error: None,
            task: None,
            _state: subscription,
        };
        if card.state.read(cx).engine().is_some() {
            card.request(None, cx);
        }
        card
    }

    /// For fixtures: show `status` as the engine's reply.
    #[doc(hidden)]
    pub fn show_status(&mut self, status: KeepAwakeStatus, cx: &mut Context<Self>) {
        self.task = None;
        self.saving = false;
        self.status = Loadable::Ready(status);
        cx.notify();
    }

    /// For fixtures: the menu open on the current choice.
    #[doc(hidden)]
    pub fn fixture_open_menu(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .status
            .ready()
            .and_then(|s| KeepAwakeMode::ALL.iter().position(|m| *m == s.mode))
            .unwrap_or(0);
        self.select.open(selected);
        cx.notify();
    }

    /// Read (or, with `save`, set) this computer's setting.
    fn request(&mut self, save: Option<KeepAwakeMode>, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            if save.is_some() {
                crate::user_error::toast_engine_unavailable(&self.state, cx);
            }
            return;
        };
        if save.is_none() && !matches!(self.status, Loadable::Ready(_)) {
            self.status = Loadable::Loading;
        }
        self.saving = save.is_some();
        self.error = None;
        let (method, params) = match save {
            Some(mode) => (methods::SET_KEEP_AWAKE, serde_json::json!({ "mode": mode })),
            None => (methods::GET_KEEP_AWAKE, serde_json::json!({})),
        };
        let action = if save.is_some() {
            "change whether this computer stays awake"
        } else {
            "load the keep-awake setting"
        };
        // An engine older than the app (an update it hasn't restarted into)
        // doesn't know the setting: say that, not "needs an update".
        let behind = self.state.read(cx).engine_behind().map(|_| {
            self.state
                .read(cx)
                .engine_behind_message("it can’t keep this computer awake")
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| match (&error, behind) {
                    (halterio_rpc::RpcError::UnknownMethod(_), Some(message)) => {
                        crate::user_error::log(action, &error);
                        message
                    }
                    _ => crate::user_error::rpc(action, &error),
                })
                .and_then(|value| {
                    serde_json::from_value::<KeepAwakeStatus>(value)
                        .map_err(|error| crate::user_error::describe(action, error))
                });
            this.update(cx, |card, cx| {
                let saving = std::mem::take(&mut card.saving);
                match result {
                    Ok(status) => card.status = Loadable::Ready(status),
                    Err(error) if saving => card.error = Some(error),
                    Err(error) => card.status = Loadable::Error(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn choose(&mut self, mode: KeepAwakeMode, cx: &mut Context<Self>) {
        let Some(status) = self.status.ready() else {
            return;
        };
        if self.saving || !status.supported || status.mode == mode {
            return;
        }
        self.request(Some(mode), cx);
    }
}

impl Render for KeepAwakeCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        // A computer without a sleep hold (a Cloud machine) has nothing to set.
        if self.status.ready().is_some_and(|s| !s.supported)
            || matches!(self.status, Loadable::Idle)
        {
            return div().into_any_element();
        }
        let theme = Theme::of(cx).for_settings_surface();
        let mode = self.status.ready().map(|s| s.mode).unwrap_or_default();
        let selected = KeepAwakeMode::ALL
            .iter()
            .position(|m| *m == mode)
            .unwrap_or(0);
        let picker = widgets::select("keep-awake", TITLE, &theme, |card: &mut Self| {
            &mut card.select
        })
        .options(
            KeepAwakeMode::ALL
                .iter()
                .map(|mode| widgets::SelectOption::new(mode.label())),
            selected,
        )
        .width(176.0)
        .on_select(|card, ix, _, cx| {
            if let Some(&mode) = KeepAwakeMode::ALL.get(ix) {
                card.choose(mode, cx);
            }
        })
        .render(&self.select, cx);
        let interactive = self.status.ready().is_some() && !self.saving;

        let mut controls = div().flex_none().flex().items_center().gap(px(8.0));
        if let Loadable::Error(_) = self.status {
            controls = controls.child(
                widgets::text_action(&theme, widgets::ActionTone::Quiet, "Retry")
                    .id("keep-awake-retry")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|card, _, _, cx| card.request(None, cx))),
            );
        } else {
            controls = controls.child(if interactive {
                picker.into_any_element()
            } else {
                div().opacity(0.5).child(picker).into_any_element()
            });
        }

        let card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(widgets::row_title(&theme, TITLE))
                            .child(widgets::meta_line(
                                &theme,
                                vec![div().child(HELP).into_any_element()],
                            )),
                    )
                    .child(controls),
            )
            .when_some(self.status.error().map(str::to_owned), |card, error| {
                card.child(
                    div()
                        .px(px(16.0))
                        .pb(px(16.0))
                        .child(widgets::error_strip(&theme, error).mt(px(8.0))),
                )
            });
        widgets::section(&theme, "Power", card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_card_reads_then_sets_this_computers_mode(cx: &mut gpui::TestAppContext) {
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
        let card = cx.new(|cx| KeepAwakeCard::new(state, cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["method"], methods::GET_KEEP_AWAKE);
        assert!(
            request["params"].get("targetDeviceId").is_none(),
            "always this computer"
        );

        card.update(cx, |card, cx| {
            card.show_status(
                KeepAwakeStatus {
                    mode: KeepAwakeMode::Off,
                    supported: true,
                    holding: false,
                },
                cx,
            );
            card.choose(KeepAwakeMode::Off, cx);
        });
        cx.run_until_parked();
        assert!(requests.try_recv().is_err(), "the same mode sends nothing");

        card.update(cx, |card, cx| card.choose(KeepAwakeMode::WhileWorking, cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["method"], methods::SET_KEEP_AWAKE);
        assert_eq!(request["params"]["mode"], "whileWorking");
    }
}
