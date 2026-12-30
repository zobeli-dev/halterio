//! The links between a session and the one its work went on in, on another
//! computer (DAN-130, docs/design/continue-on-another-computer.md): the line
//! above the original's composer. The seam in the new session is
//! [`crate::fork_marker`]'s, and the session card has a row on both sides
//! (`shell/session_continued.rs`).
//!
//! The other session may be in no list of this app: deleted, or on a
//! computer that isn't connected here. Then its name is text, not a link.

use chrono::Utc;
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use halterio_proto::chat_continuation::went_on;
use halterio_proto::{Chat, ChatLink};
use halterio_rpc::methods;

use crate::composer::Composer;
use crate::rail::truncate_preview;
use crate::state::AppState;
use crate::theme::Theme;

/// Longest a title is in a line or a dialog.
const TITLE_CHARS: usize = 60;
/// Longest a computer's name is.
const NAME_CHARS: usize = 40;

/// Over a name that isn't a link.
pub(crate) const UNKNOWN_SESSION: &str =
    "That session isn’t in this app. It may be deleted, or its computer isn’t connected here.";

/// A session's title on one line, clipped; a session without one is new.
pub(crate) fn title_or_new(title: &str) -> String {
    match truncate_preview(title, TITLE_CHARS) {
        title if title.is_empty() => "New session".into(),
        title => title,
    }
}

/// A computer's name on one line, clipped.
pub(crate) fn computer_or_another(name: &str) -> String {
    match truncate_preview(name, NAME_CHARS) {
        name if name.is_empty() => "another computer".into(),
        name => name,
    }
}

/// The session at the other end of a link, as this app knows it now, and as
/// the link remembers it when it doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OtherSession {
    pub chat_id: String,
    pub title: String,
    pub computer: String,
    /// It is in this app's lists, so it can be opened.
    pub known: bool,
}

pub(crate) fn other_session(
    state: &AppState,
    chat_id: &str,
    device_id: &str,
    device_name: &str,
    title: &str,
) -> OtherSession {
    let row = state.chats.iter().find(|chat| chat.id == chat_id);
    let live = row
        .and_then(|chat| chat.title.as_deref())
        .filter(|title| !title.trim().is_empty());
    OtherSession {
        chat_id: chat_id.to_owned(),
        title: title_or_new(live.unwrap_or(title)),
        computer: computer_or_another(state.device_name(device_id).unwrap_or(device_name)),
        known: row.is_some(),
    }
}

pub(crate) fn linked_session(state: &AppState, link: &ChatLink) -> OtherSession {
    other_session(
        state,
        &link.chat_id,
        &link.device_id,
        &link.device_name,
        &link.title,
    )
}

/// Where `chat`'s work went on, while the person hasn't dismissed the line.
fn shown_link(state: &AppState, chat: &Chat) -> Option<ChatLink> {
    went_on(chat, &state.chats, |device| {
        state.device_name(device).map(str::to_owned)
    })
}

/// The same for the session card, which keeps saying it: only the line is
/// dismissed.
pub(crate) fn kept_link(state: &AppState, chat: &Chat) -> Option<ChatLink> {
    chat.continued_to
        .clone()
        .or_else(|| shown_link(state, chat))
}

impl Composer {
    /// Dismiss: written where the session is, on the link that shows, so one
    /// found through the other session doesn't come back.
    fn dismiss_continuation(&mut self, chat_id: &str, link: ChatLink, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let mut params = serde_json::json!({
            "op": "setChatContinuedTo",
            "chatId": chat_id,
            "to": link.dismissed(Utc::now()),
        });
        if let Some(host) = self.state.read(cx).paired_chat_host(chat_id) {
            params["targetDeviceId"] = host.into();
        }
        let chat_id = chat_id.to_owned();
        cx.spawn(async move |this, cx| {
            if let Err(error) = engine.client().call(methods::MUTATE, params).await {
                let message = crate::user_error::rpc("dismiss the line", &error);
                this.update(cx, |composer, cx| {
                    composer.failure = Some(message.into());
                    composer.failure_key = Some(chat_id);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// `This work went on in “Fix login (continued)” on Studio · Dismiss`,
    /// in the waiting line's style. The person can still send messages here.
    pub(crate) fn render_continued_line(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (chat_id, link, other) = {
            let state = self.state.read(cx);
            let chat = state.selected_chat_row()?;
            let link = shown_link(state, chat)?;
            let other = linked_session(state, &link);
            (chat.id.clone(), link, other)
        };
        let theme = Theme::of(cx).clone();
        let title = SharedString::from(format!("“{}”", other.title));
        let what = div()
            .id("continued-line-what")
            .debug_selector(|| "continued-line-what".into())
            .min_w_0()
            .truncate()
            .child(title.clone());
        let what = if other.known {
            what.text_color(theme.accent)
                .cursor_pointer()
                .role(gpui::Role::Link)
                .aria_label(title)
                .tab_index(0)
                .hover(|style| style.underline())
                .focus_visible(|style| style.underline())
                .tooltip(crate::settings::widgets::text_tooltip("Open that session"))
                .on_click(cx.listener(move |_, _, window, cx| {
                    if let Some(Some(shell)) = window.root::<crate::shell::Shell>() {
                        let chat_id = other.chat_id.clone();
                        // Opening a session updates this composer.
                        cx.defer(move |cx| {
                            shell.update(cx, |shell, cx| shell.open_chat(chat_id, cx));
                        });
                    }
                }))
        } else {
            what.text_color(theme.text)
                .tooltip(crate::settings::widgets::text_tooltip(UNKNOWN_SESSION))
        };
        let muted = theme.text_muted;
        let words = |copy: SharedString, color| div().flex_none().text_color(color).child(copy);
        Some(
            div()
                .debug_selector(|| "continued-line".into())
                .w_full()
                .px(px(24.0))
                .pb(px(6.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .items_center()
                .gap_x(px(5.0))
                .gap_y(px(2.0))
                .text_size(crate::typography::ui_rems(13.0))
                .child(words("This work went on in".into(), theme.text_muted))
                .child(what)
                .child(words(
                    format!("on {}", other.computer).into(),
                    theme.text_muted,
                ))
                .child(words("\u{b7}".into(), theme.text_faint))
                .child(
                    div()
                        .id("continued-line-dismiss")
                        .debug_selector(|| "continued-line-dismiss".into())
                        .flex_none()
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .text_color(theme.text_faint)
                        .hover(move |style| style.text_color(muted))
                        .focus_visible(|style| style.underline())
                        .child("Dismiss")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dismiss_continuation(&chat_id, link.clone(), cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(value: serde_json::Value) -> Chat {
        let mut row = serde_json::json!({
            "id": "main", "deviceId": "mini", "archived": false, "createdAt": "2026-12-01T00:00:00Z",
        });
        for (key, value) in value.as_object().unwrap() {
            row[key] = value.clone();
        }
        serde_json::from_value(row).unwrap()
    }

    fn link(chat_id: &str, dismissed: bool) -> serde_json::Value {
        let mut link = serde_json::json!({
            "chatId": chat_id, "deviceId": "studio", "deviceName": "Studio",
            "title": "Fix login (continued)", "at": "2026-12-02T00:00:00Z",
        });
        if dismissed {
            link["dismissedAt"] = "2026-12-03T00:00:00Z".into();
        }
        link
    }

    fn state(chats: Vec<Chat>) -> AppState {
        let mut state = AppState::default();
        state.chats = chats;
        state
    }

    #[test]
    fn the_other_session_is_named_as_it_is_now() {
        let there = chat(serde_json::json!({
            "id": "there", "deviceId": "studio", "title": "Fix login for good",
        }));
        let original = chat(serde_json::json!({ "continuedTo": link("there", false) }));
        let mut known = state(vec![original.clone(), there]);
        known.devices = vec![
            serde_json::from_value(serde_json::json!({
                "id": "studio", "name": "Studio upstairs", "platform": "macos",
            }))
            .unwrap(),
        ];
        let shown = shown_link(&known, &original).unwrap();
        let other = linked_session(&known, &shown);
        assert_eq!(other.title, "Fix login for good");
        assert_eq!(other.computer, "Studio upstairs");
        assert!(other.known);

        // Deleted, or out of reach: what the link remembers, and no link.
        let alone = state(vec![original.clone()]);
        let other = linked_session(&alone, &shown_link(&alone, &original).unwrap());
        assert_eq!(other.title, "Fix login (continued)");
        assert_eq!(other.computer, "Studio");
        assert!(!other.known);
    }

    #[test]
    fn a_dismissed_line_stays_gone_and_the_card_keeps_the_session() {
        // Never marked: found through the session that continues it.
        let there = chat(serde_json::json!({
            "id": "there", "deviceId": "studio", "title": "Fix login (continued)",
            "continuedFrom": link("main", false),
        }));
        let original = chat(serde_json::json!({}));
        let unmarked = state(vec![original.clone(), there.clone()]);
        let derived = shown_link(&unmarked, &original).unwrap();
        assert_eq!(derived.chat_id, "there");

        let mut dismissed = original;
        dismissed.continued_to = Some(derived.dismissed(Utc::now()));
        let after = state(vec![dismissed.clone(), there]);
        assert_eq!(shown_link(&after, &dismissed), None);
        assert_eq!(kept_link(&after, &dismissed).unwrap().chat_id, "there");
    }

    #[test]
    fn names_are_one_line_and_never_empty() {
        assert_eq!(title_or_new("  "), "New session");
        assert_eq!(title_or_new("a\nb"), "a b");
        assert_eq!(title_or_new(&"x".repeat(200)).chars().count(), 60);
        assert_eq!(computer_or_another(""), "another computer");
    }
}
