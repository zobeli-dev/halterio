//! The secret request card (docs/design/secret-requests.md): above the
//! composer while the selected chat's agent waits for a secret only the
//! person can give. The value is typed into a masked field and goes straight
//! to the engine that hosts the agent (`AnswerSecretRequest`): it never
//! enters the composer, a draft, the transcript or the clipboard.

use std::time::Duration;

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_proto::secret_requests::{SecretDelivery, SecretRequest, SecretRequestsSnapshot};
use halterio_rpc::{RpcError, methods};

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::state::AppState;
use crate::theme::Theme;

/// Which chat the card follows, and the device that hosts it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Followed {
    chat_id: String,
    host: Option<String>,
}

/// The masked field for the card on top.
struct Entry {
    request_id: String,
    input: Entity<ComposerInput>,
    _events: Subscription,
}

pub struct SecretRequestCard {
    state: Entity<AppState>,
    followed: Option<Followed>,
    requests: Vec<SecretRequest>,
    entry: Option<Entry>,
    sending: bool,
    error: Option<SharedString>,
    focus_pending: bool,
    /// The engine doesn't know the method (an older host): stop asking.
    unsupported: bool,
    fixture: bool,
    watch_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
}

impl SecretRequestCard {
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            followed: None,
            requests: Vec::new(),
            entry: None,
            sending: false,
            error: None,
            focus_pending: false,
            unsupported: false,
            fixture: false,
            watch_task: None,
            action_task: None,
        }
    }

    /// Fixtures: show `requests` with no engine.
    pub fn fixture(
        state: Entity<AppState>,
        requests: Vec<SecretRequest>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut card = Self::new(state);
        card.fixture = true;
        card.apply(requests, cx);
        card
    }

    /// Fixtures: an error under the field.
    pub fn fixture_error(&mut self, error: &str, cx: &mut Context<Self>) {
        self.error = Some(SharedString::from(error.to_string()));
        cx.notify();
    }

    /// Whether there is a card to show.
    pub fn is_open(&self) -> bool {
        !self.requests.is_empty()
    }

    /// Follow the selected chat (the shell calls this every frame; only a
    /// change restarts the watch).
    pub fn follow(&mut self, chat_id: Option<&str>, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let followed = chat_id.map(|chat_id| {
            let state = self.state.read(cx);
            let host = state
                .chats
                .iter()
                .find(|c| c.id == chat_id)
                .map(|c| c.device_id.clone())
                .filter(|device| state.local_device_id.as_deref() != Some(device.as_str()));
            Followed {
                chat_id: chat_id.to_string(),
                host,
            }
        });
        if followed == self.followed {
            return;
        }
        self.followed = followed;
        self.requests.clear();
        self.entry = None;
        self.error = None;
        self.sending = false;
        self.action_task = None;
        self.watch_task = None;
        if !self.unsupported {
            self.watch(cx);
        }
        cx.notify();
    }

    fn params(followed: &Followed) -> serde_json::Value {
        let mut params = serde_json::json!({ "chatId": followed.chat_id });
        if let Some(host) = &followed.host {
            params["targetDeviceId"] = serde_json::json!(host);
        }
        params
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let (Some(followed), Some(engine)) =
            (self.followed.clone(), self.state.read(cx).engine().cloned())
        else {
            return;
        };
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_SECRET_REQUESTS, Self::params(&followed))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            let Ok(snapshot) =
                                serde_json::from_value::<SecretRequestsSnapshot>(value)
                            else {
                                continue;
                            };
                            if this
                                .update(cx, |card, cx| card.apply(snapshot.requests, cx))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Err(RpcError::UnknownMethod(_)) => {
                        let _ = this.update(cx, |card, cx| {
                            card.unsupported = true;
                            card.apply(Vec::new(), cx);
                        });
                        return;
                    }
                    Err(_) => {}
                }
                // The stream ended (the host restarted, a link dropped):
                // whatever was open closed with it.
                if this.update(cx, |card, cx| card.apply(Vec::new(), cx)).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    fn apply(&mut self, requests: Vec<SecretRequest>, cx: &mut Context<Self>) {
        self.requests = requests;
        let top = self.requests.first().map(|r| r.id.clone());
        if self.entry.as_ref().map(|e| &e.request_id) != top.as_ref() {
            // A new card gets a fresh field; the old one's text goes with it.
            self.entry = top.map(|request_id| self.new_entry(request_id, cx));
            self.error = None;
            self.sending = false;
            self.focus_pending = self.entry.is_some() && !self.fixture;
        }
        cx.notify();
    }

    fn new_entry(&self, request_id: String, cx: &mut Context<Self>) -> Entry {
        let placeholder = self
            .requests
            .first()
            .and_then(|r| r.placeholder.clone())
            .unwrap_or_else(|| "Paste or type it here".into());
        let input = cx.new(|cx| {
            ComposerInput::new(placeholder, cx)
                .with_single_line()
                .with_masked()
        });
        let events = cx.subscribe(&input, |card: &mut Self, _, event, cx| match event {
            ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                card.answer(false, cx);
            }
            ComposerInputEvent::Edited => {
                if card.error.take().is_some() {
                    cx.notify();
                }
            }
            _ => {}
        });
        Entry {
            request_id,
            input,
            _events: events,
        }
    }

    /// Save (`decline: false`) or decline the card on top.
    fn answer(&mut self, decline: bool, cx: &mut Context<Self>) {
        if self.sending || self.fixture {
            return;
        }
        let (Some(followed), Some(entry)) = (self.followed.clone(), self.entry.as_ref()) else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        let mut params = Self::params(&followed);
        params["requestId"] = serde_json::json!(entry.request_id);
        if decline {
            params["decline"] = serde_json::json!(true);
        } else {
            let value = entry.input.read(cx).text().to_string();
            if value.trim().is_empty() {
                self.error = Some("Enter the secret first.".into());
                cx.notify();
                return;
            }
            params["value"] = serde_json::json!(value);
        }
        let input = entry.input.clone();
        self.sending = true;
        self.error = None;
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::ANSWER_SECRET_REQUEST, params)
                .await;
            let _ = this.update(cx, |card, cx| {
                card.sending = false;
                match result {
                    // The watch closes the card; clear the field now.
                    Ok(_) => input.update(cx, |input, cx| input.set_text(String::new(), cx)),
                    Err(error) => card.error = Some(crate::user_error::describe("send the secret", &error).into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for SecretRequestCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(request) = self.requests.first().cloned() else {
            return gpui::Empty.into_any_element();
        };
        let Some(entry) = self.entry.as_ref() else {
            return gpui::Empty.into_any_element();
        };
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&entry.input.focus_handle(cx), cx);
        }
        let theme = Theme::of(cx).clone();
        let more = self.requests.len() - 1;
        let header = if more > 0 {
            format!("Secret requested · {} more", more)
        } else {
            "Secret requested".to_string()
        };
        let delivery_note = match request.delivery {
            SecretDelivery::SecretRef => {
                "Goes only to Halterio on the agent’s computer. The agent never sees it, only a \
                 one-use reference for a Halterio tool."
            }
            SecretDelivery::File => {
                "Saved in a private file on the agent’s computer for 24 hours. The agent’s \
                 commands can read it; the conversation never shows it."
            }
        };
        let sending = self.sending;
        let panel = div()
            .id("secret-request-card")
            .occlude()
            .rounded(px(crate::composer::COMPOSER_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.composer_surface_bg())
            .when(!theme.is_frost(), |el| el.shadow_lg())
            .px(px(16.0))
            .pt(px(16.0))
            .pb(px(14.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::icons::icon(crate::icons::KEY_MINIMALISTIC)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(10.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_faint)
                            .child(SharedString::from(crate::popover::tracked_upper(&header))),
                    ),
            )
            .child(
                div()
                    .mt(px(6.0))
                    .text_size(crate::typography::ui_rems(15.0))
                    .line_height(px(20.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(request.label.clone())),
            )
            .child(
                div()
                    .mt(px(4.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(request.reason.clone())),
            )
            .child(
                div()
                    .mt(px(12.0))
                    .child(crate::popover::dialog_field(entry.input.clone().into_any_element())),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_faint)
                    .child(SharedString::from(delivery_note)),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    div()
                        .mt(px(6.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger_muted.opacity(0.9))
                        .child(error),
                )
            })
            .child(
                div()
                    .mt(px(12.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::popover::btn_ghost(&theme, "Decline", "secret-request-decline")
                            .id("secret-request-decline")
                            .when(sending, |el| el.opacity(0.4))
                            .on_click(cx.listener(|card, _, _, cx| card.answer(true, cx))),
                    )
                    .child(
                        crate::popover::btn_primary(&theme, if sending { "Saving…" } else { "Save" })
                            .id("secret-request-save")
                            .px(px(16.0))
                            .when(sending, |el| el.opacity(0.4))
                            .on_click(cx.listener(|card, _, _, cx| card.answer(false, cx))),
                    ),
            );
        crate::frost::frosted(
            crate::composer::COMPOSER_RADIUS,
            crate::frost::MENU_BLUR,
            panel,
        )
        .into_any_element()
    }
}

