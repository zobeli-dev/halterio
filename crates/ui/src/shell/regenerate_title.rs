//! Regenerate title in the session menu (docs/design/inbox.md, T9), and on a
//! selection of sessions (T7). The session's host writes it with the model from
//! Settings → General → Thread naming. Its row dims until the reply, and the
//! toast's Undo puts the old title back.

use futures::StreamExt;
use halterio_engine::{RegeneratedTitle, TITLE_ALREADY_RUNNING};
use halterio_rpc::RpcError;

use super::sidebar_undo::{Retitle, UndoAction};
use super::*;

/// How many titles a selection writes at once: each one is a model run on the
/// session's host.
const TITLES_AT_ONCE: usize = 3;

impl Shell {
    pub(super) fn render_regenerate_title_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.regenerating_titles.contains(chat_id);
        let id = chat_id.to_owned();
        popover::menu_row(
            theme,
            false,
            format!("chat-menu-regenerate-title-{chat_id}"),
        )
        .id("chat-menu-regenerate-title")
        .debug_selector(|| "chat-menu-regenerate-title".into())
        .when(busy, |row| row.opacity(0.4).cursor_default())
        .on_click(cx.listener(move |this, _, _, cx| {
            this.regenerate_title(id.clone(), cx);
        }))
        .child(
            icon(icons::MAGIC_STICK_3)
                .size(px(16.0))
                .text_color(theme.text_muted),
        )
        .child(SharedString::from("Regenerate title"))
        .into_any_element()
    }

    pub(super) fn regenerate_title(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.regenerate_titles(vec![chat_id], cx);
    }

    /// Regenerate the titles of `ids`, past any already on their way. One toast
    /// covers them all once the last reply is in.
    pub(super) fn regenerate_titles(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| !self.regenerating_titles.contains(id))
            .collect();
        if ids.is_empty() {
            return;
        }
        self.close_chat_menu(cx);
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            cx.notify();
            return;
        };
        let calls: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let mut params = serde_json::json!({ "chatId": id });
                if let Some(chat) = state.chats.iter().find(|chat| chat.id == id) {
                    params["targetDeviceId"] = chat.device_id.clone().into();
                }
                (id, params)
            })
            .collect();
        self.regenerating_titles
            .extend(calls.iter().map(|(id, _)| id.clone()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let engine_ref = &engine;
            let mut runs = futures::stream::iter(calls)
                .map(|(id, params)| async move {
                    let reply = engine_ref
                        .client()
                        .call_as::<RegeneratedTitle>(methods::REGENERATE_CHAT_TITLE, params)
                        .await;
                    (id, reply)
                })
                .buffer_unordered(TITLES_AT_ONCE);
            let mut replies = Vec::new();
            while let Some((id, reply)) = runs.next().await {
                this.update(cx, |this, cx| {
                    this.regenerating_titles.remove(&id);
                    cx.notify();
                })
                .ok();
                replies.push((id, reply));
            }
            drop(runs);
            this.update(cx, |this, cx| {
                let current = this.state.read(cx).engine();
                if current.is_some_and(|current| current.same_connection(&engine)) {
                    this.finish_regenerating_titles(replies, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn finish_regenerating_titles(
        &mut self,
        replies: Vec<(String, Result<RegeneratedTitle, RpcError>)>,
        cx: &mut Context<Self>,
    ) {
        use crate::toast::ToastKind;
        let several = replies.len() > 1;
        let (mut changed, mut same) = (0, 0);
        let (mut undoable, mut errors) = (Vec::new(), Vec::new());
        for (chat_id, reply) in replies {
            match reply {
                Ok(RegeneratedTitle { title, previous }) => {
                    if previous.as_deref() == Some(title.as_str()) {
                        same += 1;
                        continue;
                    }
                    changed += 1;
                    // A blank title isn't one to go back to: the next turn would
                    // write another anyway.
                    if let Some(previous) = previous.filter(|old| !old.trim().is_empty()) {
                        undoable.push(Retitle {
                            chat_id,
                            title,
                            previous,
                        });
                    }
                }
                // Its automatic title is being written, so it's getting a new
                // one either way.
                Err(err) if several && err.to_string().contains(TITLE_ALREADY_RUNNING) => {}
                Err(err) => errors.push(crate::user_error::describe("regenerate the title", &err)),
            }
        }
        let message = match changed {
            1 => "Title regenerated".to_owned(),
            count => format!("{count} titles regenerated"),
        };
        if !undoable.is_empty() {
            self.offer_undo_saying(UndoAction::Retitled(undoable), message, cx);
        } else if changed > 0 {
            self.show_notice(ToastKind::Info, message, cx);
        } else if same > 0 && errors.is_empty() {
            let message = if same == 1 {
                "The new title came out the same"
            } else {
                "The new titles came out the same"
            };
            self.show_notice(ToastKind::Info, message, cx);
        }
        match errors.as_slice() {
            [] => {}
            [error] => self.show_notice(ToastKind::Error, error.clone(), cx),
            errors => self.show_notice(
                ToastKind::Error,
                format!("Couldn’t regenerate {} titles. Try again.", errors.len()),
                cx,
            ),
        }
    }

    /// Fixture hook: `waiting`'s title is on its way, and `done`'s can be undone.
    pub fn fixture_regenerate_title(
        &mut self,
        waiting: String,
        done: String,
        cx: &mut Context<Self>,
    ) {
        self.regenerating_titles.insert(waiting);
        self.offer_undo(
            UndoAction::Retitled(vec![Retitle {
                chat_id: done,
                title: "Fix Login Flow".into(),
                previous: "Look at the login page".into(),
            }]),
            cx,
        );
    }
}
