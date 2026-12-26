//! "Export session…" (IM7): the session menu row, the format dialog, the save
//! panel, and the export itself, built off the main thread by
//! [`crate::session_export`]. It ends in a toast with "Show in Finder" (or the
//! platform's file manager).
//!
//! Also reached from the command palette and `/export` in the composer.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use futures::StreamExt;
use halterio_doc::{SessionMessageEntry, TranscriptFrame, TranscriptUpdate};

use super::*;
use crate::session_export::{
    AttachmentRef, ExportFormat, ExportHeader, FetchedAttachment, PullRequestInfo,
};

/// Attachments read from their devices at once.
const FETCHES_AT_ONCE: usize = 4;
/// How long the transcript of a session that isn't open may take to arrive.
const TRANSCRIPT_TIMEOUT: Duration = Duration::from_secs(30);

/// The format dialog, while open.
pub(super) struct ExportDialog {
    chat_id: String,
    format: ExportFormat,
    /// Takes Escape and Enter; focused on the first paint.
    focus: FocusHandle,
    focus_pending: bool,
}

/// The shell's export state.
#[derive(Default)]
pub(super) struct SessionExport {
    dialog: Option<ExportDialog>,
    /// Sessions being exported: their menu row reads "Exporting…".
    running: HashSet<String>,
}

/// What an export needs from the app, gathered on the main thread.
struct ExportJob {
    chat_id: String,
    chat: Option<halterio_proto::Chat>,
    header: ExportHeader,
    /// The transcript as this window already holds it, when it is complete.
    loaded: Option<Vec<SessionMessageEntry>>,
    /// The paired computer to read the doc from, as the transcript watch does.
    host: Option<String>,
    session_device: String,
    engine: Option<crate::state::EngineHandle>,
}

impl Shell {
    pub(super) fn render_export_session_row(
        &self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.session_export.running.contains(chat_id);
        let id = chat_id.to_owned();
        popover::menu_row(theme, false, format!("chat-menu-export-{chat_id}"))
            .id("chat-menu-export")
            .debug_selector(|| "chat-menu-export".into())
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_export_session(id.clone(), cx);
            }))
            .child(
                icon(icons::DOWNLOAD)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            )
            .child(SharedString::from(if busy {
                "Exporting…"
            } else {
                "Export session…"
            }))
            .into_any_element()
    }

    /// Open the format dialog for `chat_id` (menu, palette, `/export`).
    pub(super) fn open_export_session(&mut self, chat_id: String, cx: &mut Context<Self>) {
        self.close_chat_menu(cx);
        if chat_id.is_empty() || self.session_export.running.contains(&chat_id) {
            return;
        }
        self.session_export.dialog = Some(ExportDialog {
            chat_id,
            format: ExportFormat::default(),
            focus: cx.focus_handle(),
            focus_pending: true,
        });
        cx.notify();
    }

    fn close_export_dialog(&mut self, cx: &mut Context<Self>) {
        self.session_export.dialog = None;
        cx.notify();
    }

    fn set_export_format(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.session_export.dialog {
            dialog.format = format;
            cx.notify();
        }
    }

    pub(super) fn render_session_export_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.session_export.dialog.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.focus, cx);
        }
        let focus = dialog.focus.clone();
        let theme = Theme::of(cx).for_popup();
        let chosen = dialog.format;
        let title = self
            .state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == dialog.chat_id)
            .and_then(|chat| chat.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Untitled session".into());
        let choice = |format: ExportFormat, label: &str, detail: &str, cx: &mut Context<Self>| {
            let selected = format == chosen;
            let key = format!("session-export-format-{}", format.extension());
            popover::menu_row(&theme, selected, key.clone())
                .id(SharedString::from(key.clone()))
                .debug_selector(move || key.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.set_export_format(format, cx)))
                .child(div().w(px(16.0)).flex_none().when(selected, |el| {
                    el.child(icon(icons::CHECK).size(px(16.0)).text_color(theme.text))
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(SharedString::from(label.to_owned()))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(detail.to_owned())),
                        ),
                )
        };
        let markdown = choice(
            ExportFormat::Markdown,
            "Markdown",
            "One readable transcript (.md)",
            cx,
        );
        let zip = choice(
            ExportFormat::Zip,
            "ZIP archive",
            "Transcript, session data and attachments (.zip)",
            cx,
        );
        let card = popover::dialog_card(&theme)
            .id("session-export-dialog")
            .debug_selector(|| "session-export-dialog".into())
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.close_export_dialog(cx),
                    "enter" => this.choose_export_path(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(popover::dialog_title(&theme, "Export session"))
            .child(div().mt(px(6.0)).child(popover::dialog_body(
                &theme,
                format!("“{title}”, without its side chats and child sessions."),
            )))
            .child(
                div()
                    .mt(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(markdown)
                    .child(zip),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "session-export-cancel")
                            .id("session-export-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_export_dialog(cx))),
                    )
                    .child(
                        popover::btn_primary(&theme, "Export…")
                            .id("session-export-save")
                            .debug_selector(|| "session-export-save".into())
                            .on_click(cx.listener(|this, _, _, cx| this.choose_export_path(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("session-export-modal", viewport, card))
    }

    /// Close the dialog and ask where to save; the export starts once a path
    /// is chosen.
    fn choose_export_path(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.session_export.dialog.take() else {
            return;
        };
        cx.notify();
        let job = self.export_job(&dialog.chat_id, cx);
        let local = chrono::Local::now();
        let now = local.with_timezone(local.offset());
        let name = crate::session_export::default_file_name(&job.header.title, now, dialog.format);
        let picked = cx.prompt_for_new_path(&default_export_dir(), Some(&name));
        let chosen = dialog.format;
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    this.update(cx, |this, cx| {
                        let message = crate::user_error::describe("open the save panel", err);
                        this.show_notice(crate::toast::ToastKind::Error, message, cx);
                    })
                    .ok();
                    return;
                }
            };
            let (path, format) = resolve_format(path, chosen);
            this.update(cx, |this, cx| this.run_export(job, path, format, cx))
                .ok();
        })
        .detach();
    }

    /// Fixture and test hook: export `chat_id` straight to `path`.
    pub fn export_session_to(
        &mut self,
        chat_id: &str,
        path: PathBuf,
        format: ExportFormat,
        cx: &mut Context<Self>,
    ) {
        let job = self.export_job(chat_id, cx);
        self.run_export(job, path, format, cx);
    }

    /// Fixture hook: `dialog` / `zip` open the format dialog with that format
    /// picked; `done` / `missing` show the toast an export ends with.
    pub fn fixture_session_export(&mut self, what: &str, chat_id: String, cx: &mut Context<Self>) {
        match what {
            "dialog" | "zip" => {
                self.open_export_session(chat_id, cx);
                if what == "zip" {
                    self.set_export_format(ExportFormat::Zip, cx);
                }
            }
            _ => finish_toast(
                Path::new("Fix the login flow 2026-11-14.md"),
                ExportReport {
                    missing: usize::from(what == "missing"),
                },
                cx,
            ),
        }
    }

    fn export_job(&self, chat_id: &str, cx: &App) -> ExportJob {
        let state = self.state.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == chat_id).cloned();
        let header = export_header(state, chat.as_ref(), chat_id);
        let loaded = (state.selected_chat.as_deref() == Some(chat_id) && state.transcript_replayed)
            .then(|| state.transcript.clone());
        ExportJob {
            chat_id: chat_id.to_owned(),
            session_device: chat
                .as_ref()
                .map(|chat| chat.device_id.clone())
                .unwrap_or_default(),
            host: state.paired_chat_host(chat_id),
            chat,
            header,
            loaded,
            engine: state.engine().cloned(),
        }
    }

    fn run_export(
        &mut self,
        job: ExportJob,
        path: PathBuf,
        format: ExportFormat,
        cx: &mut Context<Self>,
    ) {
        if !self.session_export.running.insert(job.chat_id.clone()) {
            return;
        }
        cx.notify();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let chat_id = job.chat_id.clone();
            let result = export(job, path.clone(), format, executor).await;
            this.update(cx, |this, cx| {
                this.session_export.running.remove(&chat_id);
                cx.notify();
                match result {
                    Ok(report) => finish_toast(&path, report, cx),
                    Err(err) => {
                        let message = crate::user_error::describe("export the session", err);
                        this.show_notice(crate::toast::ToastKind::Error, message, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

/// What a finished export says in its toast.
struct ExportReport {
    missing: usize,
}

fn finish_toast(path: &Path, report: ExportReport, cx: &mut App) {
    let message = match report.missing {
        0 => "Session exported".to_owned(),
        1 => "Session exported without 1 attachment".to_owned(),
        n => format!("Session exported without {n} attachments"),
    };
    let label = format!(
        "Show in {}",
        crate::external_apps::OpenApp::FileManager.label()
    );
    let path = path.to_owned();
    crate::toast::show_with_action(
        cx,
        crate::toast::ToastKind::Success,
        message,
        label,
        move |_, cx| cx.reveal_path(&path),
    );
}

/// The header's facts, from the session's row and the app's state.
fn export_header(
    state: &crate::state::AppState,
    chat: Option<&halterio_proto::Chat>,
    chat_id: &str,
) -> ExportHeader {
    let title = chat
        .and_then(|chat| chat.title.clone())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "Untitled session".into());
    let project = chat
        .and_then(|chat| chat.space_id.as_deref())
        .and_then(|space_id| state.space_row(space_id))
        .map(|space| space.display_name().to_owned());
    let branch = chat.and_then(|chat| {
        chat.source_context
            .as_ref()
            .map(|context| context.branch.clone())
            .or_else(|| chat.branch.clone())
            .filter(|branch| !branch.trim().is_empty())
    });
    let device = chat
        .filter(|chat| state.local_device_id.as_deref() != Some(chat.device_id.as_str()))
        .and_then(|chat| state.device_name(&chat.device_id))
        .map(str::to_owned);
    let config = chat.and_then(|chat| chat.config.as_ref());
    let pull_request = chat
        .and_then(|chat| state.change_request_for_chat(chat))
        .map(|pr| PullRequestInfo {
            number: pr.number,
            title: pr.title.clone(),
            url: pr.url.clone(),
            state: format!("{:?}", pr.state).to_lowercase(),
        });
    let related_sessions = state
        .chats
        .iter()
        .filter(|other| other.parent_chat_id.as_deref() == Some(chat_id))
        .map(|other| other.title.clone().unwrap_or_default())
        .collect();
    let now = chrono::Local::now();
    ExportHeader {
        title,
        project,
        branch,
        device,
        agent: config.map(|config| crate::automations::harness_label(config.harness).to_owned()),
        model: config.and_then(|config| config.model.clone()),
        created_at: chat.map(|chat| chat.created_at),
        last_activity_at: chat.and_then(|chat| chat.last_message_at),
        pull_request,
        related_sessions,
        exported_at: now.with_timezone(&Utc),
        utc_offset: *now.offset(),
    }
}

/// The folder the save panel opens in: Downloads, else home.
fn default_export_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

/// The format the chosen name asks for. A name without a known extension
/// gets the dialog's choice added.
fn resolve_format(mut path: PathBuf, chosen: ExportFormat) -> (PathBuf, ExportFormat) {
    let asked = path
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(ExportFormat::from_extension);
    match asked {
        Some(format) => (path, format),
        None => {
            let mut name = path
                .file_name()
                .map(|n| n.to_os_string())
                .unwrap_or_default();
            name.push(".");
            name.push(chosen.extension());
            path.set_file_name(name);
            (path, chosen)
        }
    }
}

/// Read the transcript and attachments, then build and write the file off
/// the main thread.
async fn export(
    job: ExportJob,
    path: PathBuf,
    format: ExportFormat,
    executor: gpui::BackgroundExecutor,
) -> anyhow::Result<ExportReport> {
    let started = Instant::now();
    let entries = match job.loaded {
        Some(entries) => entries,
        None => {
            let engine = job
                .engine
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("engine not connected"))?;
            read_transcript(engine, &executor, &job.chat_id, job.host.as_deref()).await?
        }
    };
    let (fetched, missing) = match format {
        ExportFormat::Markdown => (Vec::new(), Vec::new()),
        ExportFormat::Zip => {
            let wanted = crate::session_export::collect_attachments(&entries, &job.session_device);
            fetch_attachments(job.engine.as_ref(), &executor, wanted).await
        }
    };
    let missing_count = missing.len();
    let entry_count = entries.len();
    let header = job.header;
    let chat = job.chat;
    executor
        .spawn(async move {
            write_export(
                &path,
                format,
                &header,
                chat.as_ref(),
                &entries,
                &fetched,
                &missing,
            )
        })
        .await?;
    tracing::info!(
        entries = entry_count,
        missing = missing_count,
        ms = started.elapsed().as_millis() as u64,
        "session exported"
    );
    Ok(ExportReport {
        missing: missing_count,
    })
}

/// Build the file and write it next to its destination first, so a failure
/// never leaves half a file under the chosen name.
pub(crate) fn write_export(
    path: &Path,
    format: ExportFormat,
    header: &ExportHeader,
    chat: Option<&halterio_proto::Chat>,
    entries: &[SessionMessageEntry],
    fetched: &[FetchedAttachment],
    missing: &[AttachmentRef],
) -> anyhow::Result<()> {
    use crate::session_export::{AttachmentLinks, render_markdown};
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    let partial = path.with_file_name(format!(".{file_name}.partial"));
    let written = (|| -> anyhow::Result<()> {
        match format {
            ExportFormat::Markdown => {
                let markdown = render_markdown(header, entries, &AttachmentLinks::Named);
                std::fs::write(&partial, markdown)?;
            }
            ExportFormat::Zip => {
                let names: std::collections::HashMap<String, String> = fetched
                    .iter()
                    .map(|f| (f.path.clone(), f.file_name.clone()))
                    .collect();
                let markdown = render_markdown(header, entries, &AttachmentLinks::Archive(&names));
                let json = crate::session_export::session_json(chat, entries, header.exported_at)?;
                let file = std::fs::File::create(&partial)?;
                let writer = std::io::BufWriter::new(file);
                let mut writer =
                    crate::session_export::build_zip(writer, &markdown, &json, fetched, missing)?;
                std::io::Write::flush(&mut writer)?;
            }
        }
        std::fs::rename(&partial, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// The whole transcript of a session this window doesn't hold: one reset
/// frame of `WatchDocMessages`, then the watch is dropped. The prompt
/// library reads a sent message's uploads through it too.
pub(crate) async fn read_transcript(
    engine: &crate::state::EngineHandle,
    executor: &gpui::BackgroundExecutor,
    chat_id: &str,
    host: Option<&str>,
) -> anyhow::Result<Vec<SessionMessageEntry>> {
    let mut params = serde_json::json!({ "chatId": chat_id });
    if let Some(host) = host {
        params["targetDeviceId"] = serde_json::json!(host);
    }
    // The export writes "Proposed a new bug: …" for a proposal.
    params[halterio_doc::hive_proposal::KNOWN_PARTS_PARAM] =
        serde_json::json!([halterio_doc::hive_proposal::KIND]);
    let mut rx = engine
        .client()
        .subscribe_checked(methods::WATCH_DOC_MESSAGES, params)
        .await?;
    let read = async {
        while let Some(value) = rx.recv().await {
            if value
                .get("historyPending")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                continue;
            }
            let decoded = executor
                .spawn(async move { serde_json::from_value::<TranscriptUpdate>(value) })
                .await?;
            if let TranscriptFrame::Reset { reset } = decoded.frame {
                return Ok(reset);
            }
        }
        anyhow::bail!("the transcript stream ended before its first frame")
    };
    let timeout = executor.timer(TRANSCRIPT_TIMEOUT);
    futures::pin_mut!(read);
    match futures::future::select(read, timeout).await {
        futures::future::Either::Left((result, _)) => result,
        futures::future::Either::Right(_) => anyhow::bail!("timed out reading the transcript"),
    }
}

/// Read each attachment from the first of its devices that has it. The ones
/// none has come back as missing, for the archive's README.
async fn fetch_attachments(
    engine: Option<&crate::state::EngineHandle>,
    executor: &gpui::BackgroundExecutor,
    wanted: Vec<AttachmentRef>,
) -> (Vec<FetchedAttachment>, Vec<AttachmentRef>) {
    let Some(engine) = engine else {
        return (Vec::new(), wanted);
    };
    let results: Vec<(AttachmentRef, Option<Vec<u8>>)> = futures::stream::iter(wanted)
        .map(|attachment| async move {
            let mut bytes = None;
            for device in &attachment.devices {
                if let Some((_, _, read)) = crate::attachments::read_attachment_bytes(
                    engine,
                    executor,
                    Some(device),
                    &attachment.path,
                    None,
                )
                .await
                {
                    bytes = Some(read);
                    break;
                }
            }
            (attachment, bytes)
        })
        .buffered(FETCHES_AT_ONCE)
        .collect()
        .await;
    let mut fetched = Vec::new();
    let mut missing = Vec::new();
    for (attachment, bytes) in results {
        match bytes {
            Some(bytes) => fetched.push(FetchedAttachment {
                path: attachment.path,
                file_name: attachment.file_name,
                bytes,
            }),
            None => missing.push(attachment),
        }
    }
    (fetched, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_name_decides_the_format() {
        let (path, format) = resolve_format(
            PathBuf::from("/tmp/Fix login 2026-11-14.zip"),
            ExportFormat::Markdown,
        );
        assert_eq!(format, ExportFormat::Zip);
        assert_eq!(path, PathBuf::from("/tmp/Fix login 2026-11-14.zip"));
        let (path, format) = resolve_format(
            PathBuf::from("/tmp/Fix login 2026-11-14"),
            ExportFormat::Zip,
        );
        assert_eq!(format, ExportFormat::Zip);
        assert_eq!(path, PathBuf::from("/tmp/Fix login 2026-11-14.zip"));
        let (path, format) = resolve_format(PathBuf::from("/tmp/notes.v2"), ExportFormat::Markdown);
        assert_eq!(format, ExportFormat::Markdown);
        assert_eq!(path, PathBuf::from("/tmp/notes.v2.md"));
    }
}
