//! A bug's `RULES.md` or `CREW.md` edited by hand in its Overview's file view
//! (docs/design/hive.md §6, `WriteHiveFile` on the bug's host).
//!
//! The edit starts from the text the view shows and sends it as `base`: when
//! the lead wrote the file meanwhile, the host refuses and the person's text
//! stays in the editor until they load the new version. A draft is kept per
//! bug and file while the app runs, so leaving the file view loses nothing.

use super::*;
use crate::composer::{ComposerInput, ComposerInputEvent, TEXT_EDITOR_CONTEXT};
use crate::settings::widgets;
use halterio_proto::hive::{EDIT_CONFLICT, HomeFile, HomeFileContent, edited_text, editable};

/// The editor's height: room for a page of rules.
const EDITOR_HEIGHT: f32 = 320.0;

/// One file being edited.
pub(super) struct FileEdit {
    /// Which edit this is: a save's reply touches only the edit it was sent
    /// from, not one opened again after Cancel.
    id: u64,
    /// The text the edit started from, sent as `base`.
    base: String,
    input: Entity<ComposerInput>,
    saving: bool,
    error: Option<SharedString>,
    /// The host refused because the file changed: offer the new version.
    conflict: bool,
    _edited: Subscription,
}

/// The edits open, by bug and file, and the next edit's id.
#[derive(Default)]
pub(super) struct FileEdits(HashMap<(String, String), FileEdit>, u64);

impl FileEdits {
    fn get(&self, chat_id: &str, file: &str) -> Option<&FileEdit> {
        self.0.get(&(chat_id.to_owned(), file.to_owned()))
    }

    fn get_mut(&mut self, chat_id: &str, file: &str) -> Option<&mut FileEdit> {
        self.0.get_mut(&(chat_id.to_owned(), file.to_owned()))
    }
}

#[cfg(test)]
impl FileEdits {
    /// The editor's text for `file` of `chat_id`, while it is edited.
    pub(super) fn text(&self, chat_id: &str, file: &str, cx: &App) -> Option<String> {
        self.get(chat_id, file)
            .map(|edit| edit.input.read(cx).text().to_owned())
    }

    pub(super) fn error(&self, chat_id: &str, file: &str) -> Option<String> {
        self.get(chat_id, file)?.error.as_ref().map(ToString::to_string)
    }

    pub(super) fn set_text(&self, chat_id: &str, file: &str, text: String, cx: &mut App) {
        if let Some(edit) = self.get(chat_id, file) {
            edit.input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }
}

/// What the editor shows while empty.
pub(super) fn placeholder(file: &str, name: &str) -> String {
    if file == "CREW.md" {
        format!("One rule a line for {name}’s crew. Every brief carries them.")
    } else {
        format!("One rule a line. {name} and its crew follow them all.")
    }
}

/// The line under the editor.
pub(super) fn hint(name: &str) -> String {
    format!("{name} reads the new rules at its next turn. Its crew get them with their next message.")
}

/// A key the open editor takes itself, before the shell sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorKey {
    /// Escape: Cancel. (Left to the shell, Escape could stop the bug's turn.)
    Cancel,
    /// Cmd-Enter (Ctrl-Enter off the Mac): Save.
    Save,
}

/// What `keystroke` does in the editor, if anything.
pub(super) fn editor_key(keystroke: &gpui::Keystroke) -> Option<EditorKey> {
    let m = keystroke.modifiers;
    match keystroke.key.as_str() {
        "escape" if !m.modified() => Some(EditorKey::Cancel),
        "enter" if m.secondary() && !m.alt && !m.shift => Some(EditorKey::Save),
        _ => None,
    }
}

/// What an older host's refusal says: it doesn't know `WriteHiveFile`.
pub(super) fn outdated(computer: &str, name: &str) -> String {
    format!("Update {computer} to edit rules here. Or ask {name} to change them.")
}

impl Shell {
    /// The bug's name as its rows show it, for the editor's words.
    fn edit_bug_name(&self, chat_id: &str, cx: &App) -> String {
        self.state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .map_or_else(|| "The bug".into(), bug_name)
    }

    /// Start editing `file` from `text`, or go back to the draft kept for it.
    pub(super) fn edit_hive_file(
        &mut self,
        chat_id: String,
        file: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if !editable(&file) {
            return;
        }
        if self.hive.overview.edits.get(&chat_id, &file).is_some() {
            return;
        }
        let name = self.edit_bug_name(&chat_id, cx);
        let input = cx.new(|cx| {
            ComposerInput::with_context(placeholder(&file, &name), TEXT_EDITOR_CONTEXT, cx)
        });
        input.update(cx, |input, cx| input.set_text(text.clone(), cx));
        let edited = cx.subscribe(&input, |_: &mut Shell, _, _: &ComposerInputEvent, cx| {
            cx.notify()
        });
        let edits = &mut self.hive.overview.edits;
        edits.1 += 1;
        let id = edits.1;
        edits.0.insert(
            (chat_id, file),
            FileEdit {
                id,
                base: text,
                input,
                saving: false,
                error: None,
                conflict: false,
                _edited: edited,
            },
        );
        cx.notify();
    }

    fn cancel_hive_file_edit(&mut self, chat_id: &str, file: &str, cx: &mut Context<Self>) {
        self.hive
            .overview
            .edits
            .0
            .remove(&(chat_id.to_owned(), file.to_owned()));
        cx.notify();
    }

    /// Whether Save does anything: the text differs from what it started
    /// from and nothing is on its way.
    fn hive_file_edit_savable(edit: &FileEdit, cx: &App) -> bool {
        !edit.saving && edited_text(edit.input.read(cx).text()) != edit.base
    }

    pub(super) fn save_hive_file_edit(&mut self, chat_id: &str, file: &str, cx: &mut Context<Self>) {
        let Some(edit) = self.hive.overview.edits.get(chat_id, file) else {
            return;
        };
        if !Self::hive_file_edit_savable(edit, cx) {
            return;
        }
        let (content, base, id) = (edit.input.read(cx).text().to_string(), edit.base.clone(), edit.id);
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            if let Some(edit) = self.hive.overview.edits.get_mut(chat_id, file) {
                edit.error = Some(message.into());
            }
            cx.notify();
            return;
        };
        let mut params = self.hive_files_params(chat_id, Some(file), cx);
        params["content"] = content.clone().into();
        params["base"] = base.into();
        let computer = self.edit_computer(chat_id, cx);
        let name = self.edit_bug_name(chat_id, cx);
        if let Some(edit) = self.hive.overview.edits.get_mut(chat_id, file) {
            edit.saving = true;
            edit.error = None;
        }
        cx.notify();
        let (chat_id, file) = (chat_id.to_owned(), file.to_owned());
        cx.spawn(async move |this, cx| {
            let saved = engine
                .client()
                .call_as::<HomeFile>(methods::WRITE_HIVE_FILE, params)
                .await;
            this.update(cx, |shell, cx| {
                let saved_text = edited_text(&content);
                // Only the edit this save was sent from: one opened again
                // after Cancel started from its own text.
                let edit = shell
                    .hive
                    .overview
                    .edits
                    .get_mut(&chat_id, &file)
                    .filter(|edit| edit.id == id);
                match saved {
                    Ok(_) => {
                        if let Some(edit) = edit {
                            if edit.input.read(cx).text() == content {
                                shell.cancel_hive_file_edit(&chat_id, &file, cx);
                            } else {
                                // Typed on while it was on its way: what was
                                // sent is saved, the rest stays a draft.
                                edit.base = saved_text.clone();
                                edit.saving = false;
                                edit.error = None;
                                edit.conflict = false;
                            }
                        }
                        shell.show_hive_file_text(&chat_id, &file, saved_text, cx);
                    }
                    Err(error) => {
                        let outdated_host = crate::user_error::classify_rpc(&error)
                            == crate::user_error::Cause::Outdated;
                        let message = if outdated_host {
                            crate::user_error::log("save the rules", &error);
                            outdated(&computer, &name)
                        } else {
                            crate::user_error::rpc("save the rules", &error)
                        };
                        if let Some(edit) = edit {
                            edit.saving = false;
                            edit.conflict = error.to_string().contains(EDIT_CONFLICT);
                            edit.error = Some(message.into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The file as its host has it now, in place of the person's draft:
    /// their text goes only by their click.
    fn load_new_hive_file(&mut self, chat_id: &str, file: &str, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = self.hive_files_params(chat_id, Some(file), cx);
        let (chat_id, file) = (chat_id.to_owned(), file.to_owned());
        cx.spawn(async move |this, cx| {
            let read = engine
                .client()
                .call_as::<HomeFileContent>(methods::HIVE_FILES, params)
                .await;
            this.update(cx, |shell, cx| {
                match read {
                    Ok(content) => {
                        if let Some(edit) = shell.hive.overview.edits.get_mut(&chat_id, &file) {
                            edit.base = content.content.clone();
                            edit.conflict = false;
                            edit.error = None;
                            let input = edit.input.clone();
                            input.update(cx, |input, cx| {
                                input.set_text(content.content.clone(), cx)
                            });
                        }
                        shell.show_hive_file_text(&chat_id, &file, content.content, cx);
                    }
                    Err(error) => {
                        if let Some(edit) = shell.hive.overview.edits.get_mut(&chat_id, &file) {
                            edit.error =
                                Some(crate::user_error::rpc("read the rules", &error).into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What the computer a bug lives on is called, for an older host's line.
    fn edit_computer(&self, chat_id: &str, cx: &App) -> String {
        let state = self.state.read(cx);
        let device = state
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .map(|chat| chat.device_id.clone())
            .unwrap_or_default();
        host_line::place(state, &device)
    }

    /// The header's "Edit", for the two rule files once their text is read
    /// and while no edit is open.
    pub(super) fn render_hive_file_edit_button(
        &self,
        chat_id: &str,
        file: &str,
        text: Option<&str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let text = text?;
        if !editable(file) || self.hive.overview.edits.get(chat_id, file).is_some() {
            return None;
        }
        let (chat_id, file, text) = (chat_id.to_owned(), file.to_owned(), text.to_owned());
        Some(
            widgets::text_action(theme, widgets::ActionTone::Quiet, "Edit")
                .id("hive-file-edit")
                .debug_selector(|| "hive-file-edit".into())
                .ml_auto()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.edit_hive_file(chat_id.clone(), file.clone(), text.clone(), cx);
                    if let Some(edit) = this.hive.overview.edits.get(&chat_id, &file) {
                        window.focus(&edit.input.focus_handle(cx), cx);
                    }
                }))
                .into_any_element(),
        )
    }

    /// The editor in place of the file's text, while `file` is edited.
    pub(super) fn render_hive_file_editor(
        &mut self,
        chat_id: &str,
        file: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let name = self.edit_bug_name(chat_id, cx);
        let edit = self.hive.overview.edits.get(chat_id, file)?;
        let savable = Self::hive_file_edit_savable(edit, cx);
        let (save_chat, save_file) = (chat_id.to_owned(), file.to_owned());
        let (cancel_chat, cancel_file) = (chat_id.to_owned(), file.to_owned());
        let (load_chat, load_file) = (chat_id.to_owned(), file.to_owned());
        let (key_chat, key_file) = (chat_id.to_owned(), file.to_owned());
        let save = widgets::text_action(
            theme,
            widgets::ActionTone::Filled,
            if edit.saving { "Saving…" } else { "Save" },
        )
        .id("hive-file-save")
        .debug_selector(|| "hive-file-save".into());
        let save = if savable {
            save.on_click(cx.listener(move |this, _, _, cx| {
                this.save_hive_file_edit(&save_chat, &save_file, cx);
            }))
        } else {
            save.opacity(0.5).cursor_default()
        };
        Some(
            div()
                .id("hive-file-editor")
                .debug_selector(|| "hive-file-editor".into())
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                    match editor_key(&event.keystroke) {
                        Some(EditorKey::Cancel) => {
                            this.cancel_hive_file_edit(&key_chat, &key_file, cx);
                        }
                        Some(EditorKey::Save) => {
                            this.save_hive_file_edit(&key_chat, &key_file, cx);
                        }
                        None => return,
                    }
                    cx.stop_propagation();
                }))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(crate::popover::dialog_field(
                    div()
                        .h(px(EDITOR_HEIGHT))
                        .overflow_hidden()
                        .child(edit.input.clone())
                        .into_any_element(),
                ))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(hint(&name))),
                )
                .when_some(edit.error.clone(), |el, error| {
                    el.child(
                        div()
                            .id("hive-file-edit-error")
                            .debug_selector(|| "hive-file-edit-error".into())
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.danger)
                            .child(error)
                            .when(edit.conflict, |el| {
                                el.child(
                                    widgets::text_link(theme, "Load the new version")
                                        .id("hive-file-load-new")
                                        .debug_selector(|| "hive-file-load-new".into())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_new_hive_file(&load_chat, &load_file, cx);
                                        })),
                                )
                            }),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                                .id("hive-file-cancel")
                                .debug_selector(|| "hive-file-cancel".into())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_hive_file_edit(&cancel_chat, &cancel_file, cx);
                                })),
                        )
                        .child(save),
                )
                .into_any_element(),
        )
    }

    /// The sidebar fixture: `RULES.md` of `chat_id` open with its editor up,
    /// a rule added; with `conflict`, as when the lead wrote it meanwhile.
    pub fn fixture_edit_hive_file(
        &mut self,
        chat_id: String,
        text: String,
        conflict: bool,
        cx: &mut Context<Self>,
    ) {
        let file = "RULES.md".to_owned();
        self.edit_hive_file(chat_id.clone(), file.clone(), text.clone(), cx);
        let draft = format!("{}- Keep the cart page under 200 ms.\n", edited_text(&text));
        if let Some(edit) = self.hive.overview.edits.get_mut(&chat_id, &file) {
            let input = edit.input.clone();
            input.update(cx, |input, cx| input.set_text(draft, cx));
            if conflict {
                edit.conflict = true;
                edit.error = Some(
                    format!("Couldn’t save the rules. {EDIT_CONFLICT}").into(),
                );
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_cancels_and_cmd_enter_saves() {
        let key = |text: &str| editor_key(&gpui::Keystroke::parse(text).unwrap());
        assert_eq!(key("escape"), Some(EditorKey::Cancel));
        assert_eq!(key("secondary-enter"), Some(EditorKey::Save));
        assert_eq!(key("enter"), None, "a new line");
        assert_eq!(key("shift-escape"), None);
        assert_eq!(key("tab"), None);
    }

    #[test]
    fn the_editor_speaks_of_the_bug_by_name() {
        assert_eq!(
            placeholder("RULES.md", "Checkout"),
            "One rule a line. Checkout and its crew follow them all."
        );
        assert_eq!(
            placeholder("CREW.md", "Checkout"),
            "One rule a line for Checkout’s crew. Every brief carries them."
        );
        assert_eq!(
            hint("Checkout"),
            "Checkout reads the new rules at its next turn. Its crew get them with their next message."
        );
        assert_eq!(
            outdated("Studio", "Checkout"),
            "Update Studio to edit rules here. Or ask Checkout to change them."
        );
        assert_eq!(
            outdated("the Cloud computer", "Checkout"),
            "Update the Cloud computer to edit rules here. Or ask Checkout to change them."
        );
    }
}
