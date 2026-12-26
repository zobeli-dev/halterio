//! Settings → Notifications → "When a notification fires" (IM38,
//! `halterio_engine::notify_hook`): a command to run and a URL to call each
//! time a desktop notification shows. The engine keeps the hook and runs it,
//! so it works with the window closed. The card always addresses this
//! computer's own engine: the hook can only be set here, never from another
//! device.

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_engine::notify_hook::{NotifyHookSettings, NotifyHookStatus, Outcome, TestReply};
use halterio_rpc::methods;

use super::widgets;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover::{self, Loadable};
use crate::state::AppState;
use crate::theme::Theme;

const SECTION: &str = "When a notification fires";
const COMMAND_TITLE: &str = "Run a command";
const COMMAND_HELP: &str = "Gets the notification as JSON on standard input and in \
                            HALTERIO_NOTIFY_ variables. Runs without a shell, for 30 seconds \
                            at most.";
const URL_TITLE: &str = "Call a URL";
const URL_HELP: &str = "Posts the same JSON. Use https, or http to this computer.";
const FIELD_WIDTH: f32 = 300.0;

#[cfg(windows)]
const COMMAND_PLACEHOLDER: &str = r"C:\Tools\on-notification.exe";
#[cfg(not(windows))]
const COMMAND_PLACEHOLDER: &str = "~/bin/on-notification";

pub struct NotifyHookCard {
    state: Entity<AppState>,
    status: Loadable<NotifyHookStatus>,
    command: Entity<ComposerInput>,
    url: Entity<ComposerInput>,
    saving: bool,
    testing: bool,
    /// What the last "Send test" found.
    tested: Option<(bool, String)>,
    error: Option<String>,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl NotifyHookCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let command = cx.new(|cx| ComposerInput::new(COMMAND_PLACEHOLDER, cx).with_single_line());
        let url =
            cx.new(|cx| ComposerInput::new("https://example.com/hook", cx).with_single_line());
        let on_input = |card: &mut Self,
                        _: Entity<ComposerInput>,
                        event: &ComposerInputEvent,
                        cx: &mut Context<Self>| {
            match event {
                ComposerInputEvent::Submitted => card.save(cx),
                ComposerInputEvent::Edited => cx.notify(),
                _ => {}
            }
        };
        let subscriptions = vec![
            cx.subscribe(&command, on_input),
            cx.subscribe(&url, on_input),
            // Settings can open before the engine connects: load once it does.
            cx.observe(&state, |card: &mut Self, _, cx| {
                if matches!(card.status, Loadable::Idle) && card.state.read(cx).engine().is_some() {
                    card.load(cx);
                }
            }),
        ];
        let mut card = Self {
            state,
            status: Loadable::Idle,
            command,
            url,
            saving: false,
            testing: false,
            tested: None,
            error: None,
            task: None,
            _subscriptions: subscriptions,
        };
        if card.state.read(cx).engine().is_some() {
            card.load(cx);
        }
        card
    }

    /// For fixtures: show `status` as the engine's reply.
    #[doc(hidden)]
    pub fn show_status(&mut self, status: NotifyHookStatus, cx: &mut Context<Self>) {
        self.task = None;
        self.apply(Ok(status), cx);
    }

    /// For fixtures: show `reply` as a test's result.
    #[doc(hidden)]
    pub fn show_test(&mut self, reply: TestReply, cx: &mut Context<Self>) {
        self.tested = Some(test_summary(&reply));
        cx.notify();
    }

    /// For fixtures: type `command` without saving it.
    #[doc(hidden)]
    pub fn fixture_type_command(&mut self, command: &str, cx: &mut Context<Self>) {
        let command = command.to_owned();
        self.command
            .update(cx, |input, cx| input.set_text(command, cx));
        cx.notify();
    }

    fn engine(&self, cx: &Context<Self>) -> Option<crate::state::EngineHandle> {
        self.state.read(cx).engine().cloned()
    }

    /// The message for an engine older than the app, which doesn't know the
    /// hook yet.
    fn behind(&self, cx: &Context<Self>) -> Option<String> {
        self.state.read(cx).engine_behind().map(|_| {
            self.state
                .read(cx)
                .engine_behind_message("it can’t run a command when a notification fires")
        })
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        if !matches!(self.status, Loadable::Ready(_)) {
            self.status = Loadable::Loading;
        }
        let behind = self.behind(cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = call::<NotifyHookStatus>(
                &engine,
                methods::GET_NOTIFY_HOOK,
                serde_json::json!({}),
                "load the notification hook",
                behind,
            )
            .await;
            this.update(cx, |card, cx| card.apply(result, cx)).ok();
        }));
        cx.notify();
    }

    /// Take the engine's reply: fill the fields from what it saved.
    fn apply(&mut self, result: Result<NotifyHookStatus, String>, cx: &mut Context<Self>) {
        let saving = std::mem::take(&mut self.saving);
        match result {
            Ok(status) => {
                let (command, url) = (status.settings.command.clone(), status.settings.url.clone());
                self.command
                    .update(cx, |input, cx| input.set_text(command, cx));
                self.url.update(cx, |input, cx| input.set_text(url, cx));
                self.status = Loadable::Ready(status);
            }
            Err(error) if saving => self.error = Some(error),
            Err(error) => self.status = Loadable::Error(error),
        }
        cx.notify();
    }

    /// What the fields say now.
    fn typed(&self, cx: &Context<Self>) -> NotifyHookSettings {
        NotifyHookSettings {
            command: self.command.read(cx).text().trim().to_owned(),
            url: self.url.read(cx).text().trim().to_owned(),
        }
    }

    /// The fields differ from what the engine saved.
    fn edited(&self, cx: &Context<Self>) -> bool {
        self.status
            .ready()
            .is_some_and(|status| status.settings != self.typed(cx))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving || !self.edited(cx) {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = serde_json::to_value(self.typed(cx)).unwrap_or_default();
        self.saving = true;
        self.tested = None;
        let behind = self.behind(cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = call::<NotifyHookStatus>(
                &engine,
                methods::SET_NOTIFY_HOOK,
                params,
                "save the notification hook",
                behind,
            )
            .await;
            this.update(cx, |card, cx| card.apply(result, cx)).ok();
        }));
        cx.notify();
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        if self.testing || self.saving {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.testing = true;
        self.tested = None;
        let behind = self.behind(cx);
        // Its own task: a save or load doesn't cancel it.
        cx.spawn(async move |this, cx| {
            let result = call::<TestReply>(
                &engine,
                methods::TEST_NOTIFY_HOOK,
                serde_json::json!({}),
                "test the notification hook",
                behind,
            )
            .await;
            this.update(cx, |card, cx| {
                card.testing = false;
                match result {
                    Ok(reply) => card.tested = Some(test_summary(&reply)),
                    Err(error) => card.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

async fn call<T: serde::de::DeserializeOwned>(
    engine: &crate::state::EngineHandle,
    method: &str,
    params: serde_json::Value,
    action: &'static str,
    behind: Option<String>,
) -> Result<T, String> {
    engine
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
            serde_json::from_value::<T>(value)
                .map_err(|error| crate::user_error::describe(action, error))
        })
}

/// One line on how a test went, and whether all of it worked.
fn test_summary(reply: &TestReply) -> (bool, String) {
    let first_line = |text: &str| text.lines().next().unwrap_or_default().trim().to_owned();
    let say = |what: &str, outcome: &Outcome| -> String {
        if outcome.ok {
            return match (what, outcome.code) {
                ("command", _) => "The command ran.".into(),
                (_, Some(code)) => format!("The URL answered {code}."),
                _ => "The URL answered.".into(),
            };
        }
        let detail = match (&outcome.error, outcome.code) {
            (Some(error), _) => first_line(error),
            (None, Some(code)) => format!("it exited with {code}"),
            (None, None) => "it stopped".into(),
        };
        let output = first_line(&outcome.output);
        let detail = if output.is_empty() || outcome.timed_out {
            detail
        } else {
            format!("{detail}: {output}")
        };
        format!("The {what} failed ({}).", detail.trim_end_matches('.'))
    };
    let mut ok = true;
    let mut parts = Vec::new();
    for (what, outcome) in [("command", &reply.command), ("URL", &reply.url)] {
        if let Some(outcome) = outcome {
            ok &= outcome.ok;
            parts.push(say(what, outcome));
        }
    }
    (ok, parts.join(" "))
}

/// A row's text column: its title, then `help`.
fn row_text(theme: &Theme, title: gpui::Div, help: &'static str) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(160.0))
        .flex()
        .flex_col()
        .child(title)
        .child(widgets::meta_line(
            theme,
            vec![div().child(SharedString::from(help)).into_any_element()],
        ))
}

fn field(input: &Entity<ComposerInput>, dim: bool) -> AnyElement {
    div()
        .flex_none()
        .w(px(FIELD_WIDTH))
        .when(dim, |el| el.opacity(0.5))
        .child(popover::dialog_field(input.clone().into_any_element()))
        .into_any_element()
}

impl Render for NotifyHookCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        // A computer that shows no notifications (a Cloud computer) runs no hook.
        if self.status.ready().is_some_and(|s| !s.supported)
            || matches!(self.status, Loadable::Idle)
        {
            return div().into_any_element();
        }
        let theme = Theme::of(cx).for_settings_surface();
        let ready = self.status.ready().cloned();
        let edited = self.edited(cx);
        let busy = self.saving || ready.is_none();

        let mut card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .flex_wrap()
                    .child(row_text(
                        &theme,
                        widgets::row_title(&theme, COMMAND_TITLE),
                        COMMAND_HELP,
                    ))
                    .child(field(&self.command, busy)),
            )
            .child(
                widgets::card_row(&theme, false)
                    .flex_wrap()
                    .child(row_text(
                        &theme,
                        widgets::row_title(&theme, URL_TITLE),
                        URL_HELP,
                    ))
                    .child(field(&self.url, busy)),
            );

        if let Loadable::Error(error) = &self.status {
            card = card.child(
                div()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        widgets::error_strip(&theme, error.clone())
                            .mt(px(8.0))
                            .flex_1(),
                    )
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Quiet, "Retry")
                            .id("notify-hook-retry")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|card, _, _, cx| card.load(cx))),
                    ),
            );
        } else if let Some(status) = ready {
            let saved_something = !status.settings.is_off();
            let (tone, note): (_, SharedString) = match (&self.tested, self.testing) {
                (_, true) => (theme.text_muted, "Sending a test notification…".into()),
                (Some((true, text)), _) => (theme.text_muted, text.clone().into()),
                (Some((false, text)), _) => (theme.danger_muted, text.clone().into()),
                (None, _) if edited => (theme.text_muted, "Not saved yet.".into()),
                (None, _) if saved_something => (
                    theme.text_muted,
                    "Runs on this computer only, never on one that paired with it.".into(),
                ),
                (None, _) => (
                    theme.text_muted,
                    "Off. Add a command, a URL or both.".into(),
                ),
            };
            let mut actions = div().flex_none().flex().items_center().gap(px(8.0));
            if saved_something && !edited {
                actions = actions.child(
                    widgets::text_action(&theme, widgets::ActionTone::Quiet, "Send test")
                        .id("notify-hook-test")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .when(self.testing, |el| el.opacity(0.5))
                        .on_click(cx.listener(|card, _, _, cx| card.test(cx))),
                );
            }
            if edited {
                actions = actions.child(
                    widgets::text_action(&theme, widgets::ActionTone::Solid, "Save")
                        .id("notify-hook-save")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .when(self.saving, |el| el.opacity(0.5))
                        .on_click(cx.listener(|card, _, _, cx| card.save(cx))),
                );
            }
            card = card.child(
                widgets::card_row(&theme, false)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(crate::typography::ui_rems(16.0))
                            .text_color(tone)
                            .child(note),
                    )
                    .child(actions),
            );
        }
        widgets::section(&theme, SECTION, card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_engine::notify_hook::Outcome;

    #[test]
    fn a_test_reads_as_one_line() {
        let ran = Outcome {
            ok: true,
            code: Some(0),
            ..Default::default()
        };
        let answered = Outcome {
            ok: true,
            code: Some(204),
            ..Default::default()
        };
        assert_eq!(
            test_summary(&TestReply {
                command: Some(ran),
                url: Some(answered),
            }),
            (true, "The command ran. The URL answered 204.".into())
        );
        let failed = Outcome {
            ok: false,
            code: Some(3),
            output: "no such sound\nmore".into(),
            ..Default::default()
        };
        assert_eq!(
            test_summary(&TestReply {
                command: Some(failed),
                url: None,
            }),
            (
                false,
                "The command failed (it exited with 3: no such sound).".into()
            )
        );
        let missing = Outcome {
            error: Some("Couldn’t start ~/bin/x: No such file or directory (os error 2)".into()),
            ..Default::default()
        };
        assert_eq!(
            test_summary(&TestReply {
                command: Some(missing),
                url: None,
            })
            .1,
            "The command failed (Couldn’t start ~/bin/x: No such file or directory (os error 2))."
        );
    }

    #[gpui::test]
    fn the_card_reads_saves_and_tests_this_computers_hook(cx: &mut gpui::TestAppContext) {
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
        let card = cx.new(|cx| NotifyHookCard::new(state, cx));
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["method"], methods::GET_NOTIFY_HOOK);
        assert!(
            request["params"].get("targetDeviceId").is_none(),
            "always this computer"
        );

        card.update(cx, |card, cx| {
            card.show_status(
                NotifyHookStatus {
                    settings: NotifyHookSettings::default(),
                    supported: true,
                },
                cx,
            );
            card.save(cx);
        });
        cx.run_until_parked();
        assert!(requests.try_recv().is_err(), "nothing typed, nothing sent");

        card.update(cx, |card, cx| {
            card.fixture_type_command("  say done ", cx);
            assert!(card.edited(cx));
            card.save(cx);
        });
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["method"], methods::SET_NOTIFY_HOOK);
        assert_eq!(
            request["params"],
            serde_json::json!({ "command": "say done", "url": "" })
        );
        assert!(request["params"].get("targetDeviceId").is_none());

        // The engine's reply: saved, so the test can go.
        card.update(cx, |card, cx| {
            card.show_status(
                NotifyHookStatus {
                    settings: NotifyHookSettings {
                        command: "say done".into(),
                        url: String::new(),
                    },
                    supported: true,
                },
                cx,
            );
            assert!(!card.edited(cx));
            card.test(cx);
        });
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().unwrap()).unwrap();
        assert_eq!(request["method"], methods::TEST_NOTIFY_HOOK);
    }
}
