//! The open agent dialog (docs/design/agent-dialogs.md): one at a time, over
//! the whole window, and only because the person opened it.

use std::sync::Arc;

use super::*;
use crate::agent_dialog::{AskedDialog, DialogWindow, DialogWindowEvent};

#[derive(Default)]
pub(super) struct DialogHost {
    window: Option<(Entity<DialogWindow>, gpui::Subscription)>,
    /// A dialog picked where its chat wasn't open (the Hive page): it opens
    /// once that chat's transcript has it. `(chat, dialog)`.
    wanted: Option<(String, String)>,
}

impl DialogHost {
    pub(super) fn is_open(&self) -> bool {
        self.window.is_some()
    }
}

impl Shell {
    /// Show `asked`. `state` is the one its chat's transcript is in: a side
    /// chat has its own.
    pub(crate) fn open_agent_dialog(
        &mut self,
        state: Entity<AppState>,
        asked: AskedDialog,
        cx: &mut Context<Self>,
    ) {
        self.agent_dialog.wanted = None;
        let window = cx.new(|cx| DialogWindow::new(state, asked, cx));
        let events = cx.subscribe(&window, |this, _, event, cx| match event {
            DialogWindowEvent::Close => this.close_agent_dialog(cx),
        });
        self.agent_dialog.window = Some((window, events));
        cx.notify();
    }

    /// Open the session, then its dialog as soon as it is there.
    pub(super) fn open_chat_dialog(
        &mut self,
        chat_id: String,
        dialog_id: String,
        cx: &mut Context<Self>,
    ) {
        self.open_chat(chat_id.clone(), cx);
        self.agent_dialog.wanted = Some((chat_id, dialog_id));
        cx.notify();
    }

    /// Fixture hook: dialog `id` of the open session, as its card opens it.
    #[cfg(feature = "agent-dialog-fixture")]
    pub fn fixture_open_dialog(&mut self, id: &str, changing: bool, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let asked = {
            let state = state.read(cx);
            state.selected_chat.clone().and_then(|chat_id| {
                Some(AskedDialog {
                    chat_id,
                    dialog_id: id.to_owned(),
                    dialog: Arc::new(
                        halterio_doc::dialog::find_dialog(&state.transcript, id)?.clone(),
                    ),
                })
            })
        };
        let Some(asked) = asked else { return };
        self.open_agent_dialog(state, asked, cx);
        if let Some((window, _)) = &self.agent_dialog.window {
            window.update(cx, |window, cx| window.fixture_fill(changing, cx));
        }
    }

    /// Fixture hook: Send on the open dialog.
    #[cfg(feature = "agent-dialog-fixture")]
    pub fn fixture_submit_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some((dialog, _)) = &self.agent_dialog.window {
            dialog.update(cx, |dialog, cx| dialog.fixture_submit(cx));
        }
    }

    /// Fixture hook: the open dialog's first picture at full size.
    #[cfg(feature = "agent-dialog-fixture")]
    pub fn fixture_enlarge_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((dialog, _)) = &self.agent_dialog.window {
            dialog.update(cx, |dialog, cx| dialog.fixture_enlarge(window, cx));
        }
    }

    /// Pick the first option of these questions.
    #[cfg(test)]
    pub(super) fn fill_agent_dialog(&mut self, questions: &[usize], cx: &mut Context<Self>) {
        let (dialog, _) = self.agent_dialog.window.as_ref().expect("an open dialog");
        dialog.update(cx, |dialog, cx| {
            for at in questions {
                dialog.pick(*at, 0, cx);
            }
        });
    }

    fn close_agent_dialog(&mut self, cx: &mut Context<Self>) {
        if self.agent_dialog.window.take().is_some() {
            self.focus_composer(cx);
            cx.notify();
        }
    }

    /// Escape, when the dialog didn't have the keyboard itself.
    pub(super) fn dismiss_agent_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((window, _)) = &self.agent_dialog.window else {
            return false;
        };
        window.clone().update(cx, |window, cx| window.dismiss(cx));
        true
    }

    fn open_wanted_dialog(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, dialog_id)) = self.agent_dialog.wanted.clone() else {
            return;
        };
        let (gone, asked) = {
            let state = self.state.read(cx);
            // They went elsewhere, or it ended meanwhile.
            let gone = state.selected_chat.as_deref() != Some(chat_id.as_str())
                || !state.session_for(&chat_id).is_some_and(|session| {
                    session.open_dialogs.iter().any(|open| open.id == dialog_id)
                });
            let asked =
                halterio_doc::dialog::find_dialog(&state.transcript, &dialog_id).map(|dialog| {
                    AskedDialog {
                        chat_id,
                        dialog_id,
                        dialog: Arc::new(dialog.clone()),
                    }
                });
            (gone, asked)
        };
        if gone {
            self.agent_dialog.wanted = None;
        } else if let Some(asked) = asked {
            self.open_agent_dialog(self.state.clone(), asked, cx);
        }
    }

    pub(super) fn render_agent_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.open_wanted_dialog(cx);
        let (window, _) = self.agent_dialog.window.as_ref()?;
        Some(window.clone().into_any_element())
    }
}
