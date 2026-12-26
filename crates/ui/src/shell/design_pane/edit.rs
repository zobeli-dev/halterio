//! Writing to the design file and the Design toolbar's overflow menu
//! (docs/design/design-canvas.md §6): edit-text write-back, saving `@tweak`
//! values (`tweaks.rs` draws the strip), PNG/PDF exports into
//! `designs/exports/`, "Implement this" and "Reveal file".
//!
//! Edits read the file right before writing and write with the content hash
//! they read (`WriteWorkspaceFile` refuses a file that changed since), so an
//! agent's write in between is never overwritten: the edit is matched again
//! against the new text, once, and otherwise given up (text edits then go to
//! the agent as a comment). Exports are binary and new files, which
//! `WriteWorkspaceFile` can't write, so they go through `WriteDesignExport`.

use super::*;
use crate::design::source_edit;
use halterio_proto::{
    ReadWorkspaceFileRequest, WorkspaceLineEnding, WorkspaceTextEncoding,
    WorkspaceWritableEncoding, WorkspaceWritableLineEnding, WriteWorkspaceFileOutcome,
    WriteWorkspaceFileRequest,
};

/// Where exports are written.
pub(super) use crate::design::model::EXPORTS_DIR;

/// How the Design surface reads and writes a chat's checkout.
#[derive(Clone)]
pub(super) enum DesignFiles {
    Engine {
        engine: crate::state::EngineHandle,
        context: Box<crate::files::client::FilesRequestContext>,
    },
    /// The fixture's stand-in checkout.
    #[cfg(feature = "design-fixture")]
    Local(PathBuf),
}

/// A design file as read for an edit, with what the write checks against.
pub(super) struct SourceRead {
    pub(super) text: String,
    revision: Revision,
}

enum Revision {
    Engine {
        checkout_id: String,
        hash: String,
        encoding: WorkspaceWritableEncoding,
        line_ending: WorkspaceWritableLineEnding,
    },
    #[cfg(feature = "design-fixture")]
    Local,
}

enum WriteResult {
    Written,
    /// The file changed since it was read.
    Conflict,
    Failed(String),
}

/// What became of an edit.
pub(super) enum Rewrite<E> {
    Written,
    /// The edit changes nothing.
    Unchanged,
    /// The edit doesn't apply to the file's text.
    Refused(E),
    Failed(String),
}

impl DesignFiles {
    pub(super) async fn read(&self, path: &str) -> Result<SourceRead, String> {
        match self {
            Self::Engine { engine, context } => {
                let client = crate::files::client::WorkspaceFilesClient::new(
                    engine.clone(),
                    (**context).clone(),
                );
                let file = client
                    .read_file(ReadWorkspaceFileRequest {
                        target: client.target().clone(),
                        path: path.to_string(),
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                let encoding = match file.encoding {
                    WorkspaceTextEncoding::Utf8 => Some(WorkspaceWritableEncoding::Utf8),
                    WorkspaceTextEncoding::Utf8Bom => Some(WorkspaceWritableEncoding::Utf8Bom),
                    _ => None,
                };
                let line_ending = match file.line_ending {
                    Some(WorkspaceLineEnding::Lf | WorkspaceLineEnding::None) => {
                        Some(WorkspaceWritableLineEnding::Lf)
                    }
                    Some(WorkspaceLineEnding::Crlf) => Some(WorkspaceWritableLineEnding::Crlf),
                    _ => None,
                };
                match (file.text, file.content_hash, encoding, line_ending) {
                    (Some(text), Some(hash), Some(encoding), Some(line_ending))
                        if !file.truncated && file.read_only_reason.is_none() =>
                    {
                        Ok(SourceRead {
                            text: text.replace("\r\n", "\n"),
                            revision: Revision::Engine {
                                checkout_id: file.checkout_id,
                                hash,
                                encoding,
                                line_ending,
                            },
                        })
                    }
                    _ => Err(format!("{path} can’t be edited from here.")),
                }
            }
            #[cfg(feature = "design-fixture")]
            Self::Local(root) => std::fs::read_to_string(root.join(path))
                .map(|text| SourceRead {
                    text,
                    revision: Revision::Local,
                })
                .map_err(|error| error.to_string()),
        }
    }

    async fn write(&self, path: &str, read: &SourceRead, text: String) -> WriteResult {
        match (self, &read.revision) {
            (
                Self::Engine { engine, context },
                Revision::Engine {
                    checkout_id,
                    hash,
                    encoding,
                    line_ending,
                },
            ) => {
                let client = crate::files::client::WorkspaceFilesClient::new(
                    engine.clone(),
                    (**context).clone(),
                );
                let request = WriteWorkspaceFileRequest {
                    expected_checkout_id: checkout_id.clone(),
                    target: client.target().clone(),
                    path: path.to_string(),
                    text: text.replace("\r\n", "\n"),
                    expected_content_hash: hash.clone(),
                    encoding: *encoding,
                    line_ending: *line_ending,
                };
                match client.write_file(request).await {
                    Ok(WriteWorkspaceFileOutcome::Written { .. }) => WriteResult::Written,
                    Ok(WriteWorkspaceFileOutcome::Conflict { .. }) => WriteResult::Conflict,
                    Err(error) => WriteResult::Failed(error.to_string()),
                }
            }
            #[cfg(feature = "design-fixture")]
            (Self::Local(root), Revision::Local) => {
                let file = root.join(path);
                match std::fs::read_to_string(&file) {
                    Ok(current) if current == read.text => match std::fs::write(&file, text) {
                        Ok(()) => WriteResult::Written,
                        Err(error) => WriteResult::Failed(error.to_string()),
                    },
                    Ok(_) => WriteResult::Conflict,
                    Err(error) => WriteResult::Failed(error.to_string()),
                }
            }
            #[allow(unreachable_patterns)]
            _ => WriteResult::Failed("mismatched file revision".into()),
        }
    }

    /// Read `path`, apply `edit` to its text and write the result, checking
    /// the file didn't change in between; on a conflict, once more against
    /// the new text.
    pub(super) async fn rewrite<E>(
        &self,
        path: &str,
        edit: impl Fn(&str) -> Result<Option<String>, E>,
    ) -> Rewrite<E> {
        for _ in 0..2 {
            let read = match self.read(path).await {
                Ok(read) => read,
                Err(error) => return Rewrite::Failed(error),
            };
            let text = match edit(&read.text) {
                Ok(Some(text)) => text,
                Ok(None) => return Rewrite::Unchanged,
                Err(reason) => return Rewrite::Refused(reason),
            };
            match self.write(path, &read, text).await {
                WriteResult::Written => return Rewrite::Written,
                WriteResult::Conflict => continue,
                WriteResult::Failed(error) => return Rewrite::Failed(error),
            }
        }
        Rewrite::Failed(format!("{path} kept changing; try again."))
    }

    /// Write an export (`designs/exports/<name>.png|pdf`).
    async fn write_export(&self, chat_id: &str, path: &str, bytes: Vec<u8>) -> Result<(), String> {
        match self {
            Self::Engine { engine, context } => {
                use base64::Engine as _;
                let mut params = serde_json::json!({
                    "chatId": chat_id,
                    "path": path,
                    "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                });
                if let Some(device) = &context.target_device_id {
                    params["targetDeviceId"] = device.clone().into();
                }
                engine
                    .client()
                    .call(methods::WRITE_DESIGN_EXPORT, params)
                    .await
                    .map(|_| ())
                    .map_err(|error| match error {
                        halterio_rpc::RpcError::UnknownMethod(_) => {
                            "This engine predates design exports: restart Halterio’s engine."
                                .to_string()
                        }
                        other => other.to_string(),
                    })
            }
            #[cfg(feature = "design-fixture")]
            Self::Local(root) => {
                let _ = chat_id;
                let file = root.join(path);
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::write(file, bytes).map_err(|error| error.to_string())
            }
        }
    }
}

/// `designs/canvas.json` as read: its text and content hash.
pub(super) struct CanvasFile {
    pub(super) text: String,
    pub(super) hash: String,
}

/// What became of a canvas write.
pub(super) enum CanvasWriteResult {
    Written {
        hash: Option<String>,
    },
    /// The file isn't what was read; nothing was written.
    Conflict,
}

impl DesignFiles {
    /// The project canvas, `None` when the checkout has none yet.
    pub(super) async fn read_canvas(&self, chat_id: &str) -> Result<Option<CanvasFile>, String> {
        use crate::design::canvas_model::{CANVAS_PATH, MAX_CANVAS_BYTES, content_hash};
        let bytes = match self {
            Self::Engine { engine, context } => {
                use base64::Engine as _;
                let mut params = serde_json::json!({ "chatId": chat_id, "path": CANVAS_PATH });
                if let Some(device) = &context.target_device_id {
                    params["targetDeviceId"] = device.clone().into();
                }
                match engine
                    .client()
                    .call(methods::READ_DESIGN_ASSET, params)
                    .await
                {
                    Ok(value) => {
                        let base64 = value
                            .get("base64")
                            .and_then(|value| value.as_str())
                            .unwrap_or_default();
                        base64::engine::general_purpose::STANDARD
                            .decode(base64)
                            .map_err(|error| error.to_string())?
                    }
                    Err(error) => {
                        let text = error.to_string();
                        if text.contains("does not exist") || text.contains("is not a file") {
                            return Ok(None);
                        }
                        return Err(text);
                    }
                }
            }
            #[cfg(feature = "design-fixture")]
            Self::Local(root) => match std::fs::read(root.join(CANVAS_PATH)) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.to_string()),
            },
        };
        if bytes.len() > MAX_CANVAS_BYTES {
            return Err(format!("{CANVAS_PATH} is larger than 1 MiB"));
        }
        Ok(Some(CanvasFile {
            hash: content_hash(&bytes),
            text: String::from_utf8_lossy(&bytes).into_owned(),
        }))
    }

    /// Write the project canvas if it still has `expected` as its content
    /// hash (`None`: there's no file yet), through `WriteDesignCanvas`.
    pub(super) async fn write_canvas(
        &self,
        chat_id: &str,
        text: &str,
        expected: Option<&str>,
    ) -> Result<CanvasWriteResult, String> {
        match self {
            Self::Engine { engine, context } => {
                let mut params = serde_json::json!({
                    "chatId": chat_id,
                    "text": text,
                    "expectedHash": expected,
                });
                if let Some(device) = &context.target_device_id {
                    params["targetDeviceId"] = device.clone().into();
                }
                let value = engine
                    .client()
                    .call(methods::WRITE_DESIGN_CANVAS, params)
                    .await
                    .map_err(|error| match error {
                        halterio_rpc::RpcError::UnknownMethod(_) => {
                            "This engine predates the design canvas: restart Halterio’s engine."
                                .to_string()
                        }
                        other => other.to_string(),
                    })?;
                if value.get("written").and_then(|v| v.as_bool()) == Some(true) {
                    Ok(CanvasWriteResult::Written {
                        hash: value
                            .get("hash")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned),
                    })
                } else {
                    Ok(CanvasWriteResult::Conflict)
                }
            }
            #[cfg(feature = "design-fixture")]
            Self::Local(root) => {
                use crate::design::canvas_model::{CANVAS_PATH, content_hash};
                let _ = chat_id;
                let file = root.join(CANVAS_PATH);
                let current = match std::fs::read(&file) {
                    Ok(bytes) => Some(content_hash(&bytes)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.to_string()),
                };
                if current.as_deref() != expected {
                    return Ok(CanvasWriteResult::Conflict);
                }
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::write(&file, text).map_err(|error| error.to_string())?;
                Ok(CanvasWriteResult::Written {
                    hash: Some(content_hash(text.as_bytes())),
                })
            }
        }
    }
}

/// `designs/marketing/landing.html` → `designs/exports/marketing-landing.png`.
pub(super) fn export_path(design: &str, extension: &str) -> String {
    let name: String = model::design_label(design)
        .chars()
        .map(|c| match c {
            '/' | '\\' => '-',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let name = name.trim_start_matches('.');
    let name = if name.is_empty() { "design" } else { name };
    format!("{EXPORTS_DIR}/{name}.{extension}")
}

/// The file name of a checkout path, for notices.
pub(super) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The draft "Implement this" puts in the composer.
pub(super) fn implement_prompt(path: &str) -> String {
    format!(
        "Implement the design in `{path}` in this codebase. Use the project's existing \
         components and styles, match the layout, spacing and copy, and keep `designs/` \
         unchanged."
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Export {
    Png,
    Pdf,
}

impl Shell {
    /// How this chat's checkout is read and written, if it can be.
    pub(super) fn design_files(&self, chat_id: &str, cx: &App) -> Option<DesignFiles> {
        #[cfg(feature = "design-fixture")]
        if let Some(root) = self.fixture_checkout(chat_id, cx) {
            return Some(DesignFiles::Local(root));
        }
        let state = self.state.read(cx);
        let engine = state.engine().cloned()?;
        let context = crate::files::client::FilesRequestContext::for_chat(state, chat_id)?;
        Some(DesignFiles::Engine {
            engine,
            context: Box::new(context),
        })
    }

    // ---- edit text ------------------------------------------------------------

    /// A text edit the user committed in place (a trusted event): write it
    /// into the design file when the old text is there exactly once,
    /// otherwise stage it as a design comment for the agent.
    pub(super) fn apply_design_text_edit(
        &mut self,
        chat_id: &str,
        edit: design::TextEditMessage,
        cx: &mut Context<Self>,
    ) {
        // Off a design (the page followed a link to an asset), there's no
        // file the edit belongs to.
        let Some(path) = self
            .design_view(chat_id)
            .and_then(|view| view.read(cx).design_path().map(str::to_owned))
        else {
            return;
        };
        // Text too long to arrive whole is never written back cut short.
        if edit.truncated {
            self.stage_text_edit_comment(chat_id, &path, &edit, cx);
            return;
        }
        let Some(files) = self.design_files(chat_id, cx) else {
            self.stage_text_edit_comment(chat_id, &path, &edit, cx);
            return;
        };
        let key = chat_id.to_string();
        cx.spawn(async move |this, cx| {
            let outcome = files
                .rewrite(&path, |source| {
                    source_edit::apply_text_edit(source, &edit.before, &edit.after)
                })
                .await;
            let _ = this.update(cx, |this, cx| match outcome {
                Rewrite::Written => {
                    tracing::info!(chat = %key, %path, "design text written back");
                    crate::toast::success(cx, format!("Saved to {}", file_name(&path)));
                }
                Rewrite::Unchanged => {}
                Rewrite::Refused(reason) => {
                    tracing::info!(chat = %key, ?reason, "design text edit sent as a comment");
                    this.stage_text_edit_comment(&key, &path, &edit, cx);
                }
                Rewrite::Failed(error) => {
                    tracing::warn!(chat = %key, %error, "design text edit couldn't be written");
                    this.stage_text_edit_comment(&key, &path, &edit, cx);
                }
            });
        })
        .detach();
    }

    fn stage_text_edit_comment(
        &mut self,
        chat_id: &str,
        path: &str,
        edit: &design::TextEditMessage,
        cx: &mut Context<Self>,
    ) {
        let body = source_edit::edit_comment(&edit.before, &edit.after);
        let staged = ReviewComment::design(path.to_string(), edit.selector.clone(), body);
        self.state.update(cx, |state, cx| {
            state.add_review_comment(chat_id, staged);
            cx.notify();
        });
        crate::toast::info(cx, "Added to your next message as a comment for the agent");
    }

    // ---- overflow menu ----------------------------------------------------------

    pub(super) fn close_design_overflow(&mut self, cx: &mut Context<Self>) {
        if self.design.overflow.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.design.overflow);
            cx.notify();
        }
    }

    fn export_design(&mut self, chat_id: &str, export: Export, cx: &mut Context<Self>) {
        let Some(view) = self.design_view(chat_id).cloned() else {
            return;
        };
        let Some(path) = view.read(cx).design_path().map(str::to_owned) else {
            return;
        };
        let Some(files) = self.design_files(chat_id, cx) else {
            crate::toast::error(cx, "Halterio isn’t connected to this chat’s device.");
            return;
        };
        let (target, render) = match export {
            Export::Png => {
                let shot = view.update(cx, |view, cx| view.snapshot(true, cx));
                (
                    export_path(&path, "png"),
                    cx.background_spawn(async move { shot.await.map(|shot| shot.png) }),
                )
            }
            Export::Pdf => (
                export_path(&path, "pdf"),
                view.update(cx, |view, cx| view.pdf(cx)),
            ),
        };
        let chat = chat_id.to_string();
        cx.spawn(async move |_, cx| {
            let result = match render.await {
                Ok(bytes) => files.write_export(&chat, &target, bytes).await,
                Err(error) => Err(error),
            };
            cx.update(|cx| match result {
                Ok(()) => crate::toast::success(cx, format!("Exported {target}")),
                Err(error) => {
                    crate::toast::error(cx, crate::user_error::describe("export the design", &error))
                }
            });
        })
        .detach();
    }

    /// Put "implement this design" in the composer's draft, after whatever
    /// is already there, without sending it.
    fn implement_design(&mut self, chat_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .design_view(chat_id)
            .and_then(|view| view.read(cx).design_path().map(str::to_owned))
        else {
            return;
        };
        self.implement_design_path(&path, window, cx);
    }

    /// "Implement this" for `path` (the overflow menu, a canvas frame).
    pub(super) fn implement_design_path(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = implement_prompt(path);
        self.composer.update(cx, |composer, cx| {
            composer.input.update(cx, |input, cx| {
                let draft = input.text().trim_end();
                let text = if draft.is_empty() {
                    prompt
                } else {
                    format!("{draft}\n\n{prompt}")
                };
                input.set_text(text, cx)
            });
        });
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Open the design file in the pane's editor.
    fn reveal_design_file(&mut self, chat_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .design_view(chat_id)
            .and_then(|view| view.read(cx).design_path().map(str::to_owned))
        else {
            return;
        };
        match self.link_owner(chat_id, cx) {
            Some(owner) if self.files_available(cx) => {
                self.add_file_surface_at(owner, path, None, window, cx)
            }
            _ => crate::toast::error(cx, "This chat’s files aren’t available here."),
        }
    }

    /// The "⋯" button and its menu.
    pub(super) fn render_design_overflow(
        &mut self,
        key: &str,
        has_design: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::of(cx).clone();
        let muted = theme.text_muted;
        let open = self.design.overflow.get().is_some_and(|owner| owner == key);
        let owner = key.to_string();
        let mut button = div()
            .id("design-overflow")
            .size(px(crate::surface_chrome::CONTROL_SIZE))
            .flex_none()
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label("More design actions")
            .hover(|s| s.bg(crate::theme::wash(0.10)))
            .when(open, |el| el.bg(crate::theme::wash(0.10)))
            .when(!open, |el| {
                el.tooltip(crate::settings::widgets::text_tooltip("More"))
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.design.overflow.note_trigger_press();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if this.design.overflow.take_press_was_open() {
                    this.close_design_overflow(cx);
                } else {
                    this.design.overflow.open(owner.clone());
                    cx.notify();
                }
            }))
            .child(
                icon(icons::MORE_HORIZONTAL)
                    .size(px(crate::surface_chrome::ICON_SIZE))
                    .text_color(muted),
            );
        if open {
            let closing = self.design.overflow.closing_since();
            let row = |id: &'static str, glyph: &'static str, label: &'static str| {
                popover::menu_row(&theme, false, id)
                    .id(id)
                    .when(!has_design, |el| el.opacity(0.45).cursor_default())
                    .child(icon(glyph).size(px(13.0)).text_color(muted))
                    .child(SharedString::from(label))
            };
            let on = |action: fn(&mut Shell, &str, &mut Window, &mut Context<Shell>)| {
                let owner = key.to_string();
                cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| {
                    this.close_design_overflow(cx);
                    if has_design {
                        action(this, &owner, window, cx);
                    }
                })
            };
            // Opaque, like the comment box: it hangs over the native page.
            let menu = popover::popover_card(&theme)
                .bg(gpui::Hsla {
                    a: 1.0,
                    ..popover::surface_bg(&theme)
                })
                .w(px(200.0))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_design_overflow(cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            row("design-export-png", icons::FILE_IMAGE, "Export PNG").on_click(on(
                                |this, key, _, cx| this.export_design(key, Export::Png, cx),
                            )),
                        )
                        .child(
                            row("design-export-pdf", icons::DOCUMENT, "Export PDF").on_click(on(
                                |this, key, _, cx| this.export_design(key, Export::Pdf, cx),
                            )),
                        )
                        .when(self.simple_ui(), |el| {
                            let target = self.design_view(key).cloned();
                            el.child(row("design-reload-menu", icons::REFRESH, "Reload").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.close_design_overflow(cx);
                                    if let Some(view) = target.as_ref() {
                                        view.update(cx, |view, cx| view.reload(cx));
                                    }
                                }),
                            ))
                        })
                        .child(popover::menu_separator())
                        .child(
                            row("design-implement", icons::MAGIC_STICK_3, "Implement this")
                                .on_click(on(|this, key, window, cx| {
                                    this.implement_design(key, window, cx)
                                })),
                        )
                        .child(
                            row("design-reveal", icons::FILE_CODE, "Reveal file").on_click(on(
                                |this, key, window, cx| this.reveal_design_file(key, window, cx),
                            )),
                        ),
                )
                .into_any_element();
            button = button.relative().child(popover::anchored_menu_below_end(
                "design-overflow-menu",
                menu,
                closing,
            ));
        }
        button
    }
}

#[cfg(feature = "design-fixture")]
impl Shell {
    pub fn fixture_open_design_overflow(&mut self, cx: &mut Context<Self>) {
        self.design.overflow.open(self.active_chat.clone());
        cx.notify();
    }

    pub fn fixture_close_design_overflow(&mut self, cx: &mut Context<Self>) {
        self.close_design_overflow(cx);
    }

    /// The overflow menu's Export PNG / Export PDF.
    pub fn fixture_export_design(&mut self, pdf: bool, cx: &mut Context<Self>) {
        let key = self.active_chat.clone();
        self.export_design(&key, if pdf { Export::Pdf } else { Export::Png }, cx);
    }

    /// The overflow menu's Implement this.
    pub fn fixture_implement_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.active_chat.clone();
        self.implement_design(&key, window, cx);
    }

    pub fn fixture_composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).input.read(cx).text().to_string()
    }

    /// Type into the chat's composer (focused), as the user would.
    pub fn fixture_set_composer_text(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.to_string();
        self.composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx))
        });
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Commit an in-place text edit as the helper's `textEdit` would.
    pub fn fixture_design_text_edit(
        &mut self,
        selector: &str,
        before: &str,
        after: &str,
        cx: &mut Context<Self>,
    ) {
        let key = self.active_chat.clone();
        self.apply_design_text_edit(
            &key,
            design::TextEditMessage {
                selector: selector.into(),
                before: before.into(),
                after: after.into(),
                truncated: false,
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_are_named_after_the_design() {
        assert_eq!(
            export_path("designs/landing.html", "png"),
            "designs/exports/landing.png"
        );
        assert_eq!(
            export_path("designs/marketing/Pricing.htm", "pdf"),
            "designs/exports/marketing-Pricing.pdf"
        );
    }

    #[test]
    fn the_implement_prompt_names_the_design() {
        let prompt = implement_prompt("designs/landing.html");
        assert!(prompt.starts_with("Implement the design in `designs/landing.html`"));
        assert!(prompt.contains("keep `designs/` unchanged"));
    }
}
