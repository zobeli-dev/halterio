//! Import a CLI session (plan Q10, docs/design/quality-of-life.md §3.3).
//! The dialog lists the sessions Claude Code, Codex and opencode keep on
//! this computer, by project folder, newest first, with the first request
//! as the title. Importing one copies its transcript into a new chat that
//! resumes the same native session, so the terminal and the app stay
//! interchangeable; a session that already is a chat opens that chat.

use halterio_proto::session_import::{
    CliSession, CliSessionSource, ImportCliSessionRequest, ListCliSessionsResponse,
};

use super::*;

/// Height of the scrolling session list.
const LIST_HEIGHT: f32 = 400.0;
/// The fade over rows scrolled past the list's top or bottom edge, so a row
/// the edge cuts through recedes instead of ending in a hard line.
const LIST_FADE: f32 = 28.0;

pub(super) struct ImportSessionsDialog {
    phase: ImportPhase,
    /// The session being imported, while its RPC runs.
    importing: Option<String>,
    error: Option<SharedString>,
    scroll: gpui::ScrollHandle,
    _load: Option<Task<()>>,
}

enum ImportPhase {
    Loading,
    Ready(ListCliSessionsResponse),
    Failed(SharedString),
}

/// Sessions of one folder, newest first; groups ordered by their newest.
#[derive(Debug, PartialEq)]
struct Group<'a> {
    cwd: &'a str,
    sessions: Vec<&'a CliSession>,
}

fn groups(sessions: &[CliSession]) -> Vec<Group<'_>> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    // `sessions` come newest first, so first-seen order is newest-first.
    for session in sessions {
        match groups.iter_mut().find(|g| g.cwd == session.cwd) {
            Some(group) => group.sessions.push(session),
            None => groups.push(Group {
                cwd: &session.cwd,
                sessions: vec![session],
            }),
        }
    }
    groups
}

fn harness_label(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "Claude Code",
        HarnessId::Codex => "Codex",
        HarnessId::Opencode => "OpenCode",
        _ => "Agent",
    }
}

/// The folder's last segment.
fn folder_name(cwd: &str) -> &str {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
}

/// What the empty list says: which stores were looked at.
fn empty_copy(sources: &[CliSessionSource]) -> String {
    let unreadable: Vec<&CliSessionSource> = sources.iter().filter(|s| s.error.is_some()).collect();
    if let Some(source) = unreadable.first() {
        return format!(
            "Couldn’t read {}’s sessions at {}: {}",
            harness_label(source.harness),
            source.path,
            source.error.as_deref().unwrap_or_default()
        );
    }
    let found: Vec<&str> = sources
        .iter()
        .filter(|s| s.found)
        .map(|s| harness_label(s.harness))
        .collect();
    if found.is_empty() {
        "No Claude Code, Codex or OpenCode sessions on this computer yet.".into()
    } else {
        let verb = if found.len() == 1 { "has" } else { "have" };
        format!("{} {verb} no sessions to import yet.", found.join(" and "))
    }
}

/// The local project a session's folder belongs to: the deepest one holding
/// it.
fn project_for<'a>(
    spaces: &'a [halterio_proto::Space],
    device_id: Option<&str>,
    cwd: &str,
) -> Option<&'a halterio_proto::Space> {
    let cwd = std::path::Path::new(cwd);
    spaces
        .iter()
        .filter(|space| device_id.is_none_or(|d| space.device_id == d))
        .filter(|space| cwd.starts_with(&space.path))
        .max_by_key(|space| space.path.len())
}

impl Shell {
    pub(super) fn open_import_sessions(&mut self, cx: &mut Context<Self>) {
        self.command_palette = None;
        let load = self.state.read(cx).engine().cloned().map(|engine| {
            cx.spawn(async move |this, cx| {
                let reply = engine
                    .client()
                    .call_as::<ListCliSessionsResponse>(
                        methods::LIST_CLI_SESSIONS,
                        serde_json::json!({}),
                    )
                    .await;
                this.update(cx, |this, cx| {
                    if let Some(dialog) = this.import_sessions.as_mut() {
                        dialog.phase = match reply {
                            Ok(listed) => ImportPhase::Ready(listed),
                            Err(error) => ImportPhase::Failed(error.to_string().into()),
                        };
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        self.import_sessions = Some(ImportSessionsDialog {
            phase: if load.is_some() {
                ImportPhase::Loading
            } else {
                ImportPhase::Failed(crate::user_error::engine_unavailable(self.state.read(cx)).into())
            },
            importing: None,
            error: None,
            scroll: gpui::ScrollHandle::new(),
            _load: load,
        });
        cx.notify();
    }

    pub(super) fn close_import_sessions(&mut self, cx: &mut Context<Self>) {
        self.import_sessions = None;
        cx.notify();
    }

    fn import_cli_session(&mut self, session: CliSession, cx: &mut Context<Self>) {
        let Some(dialog) = self.import_sessions.as_mut() else {
            return;
        };
        if dialog.importing.is_some() {
            return;
        }
        // Already a chat: open it.
        if let Some(chat_id) = session.chat_id.clone()
            && self.state.read(cx).chats.iter().any(|c| c.id == chat_id)
        {
            self.import_sessions = None;
            self.open_chat(chat_id, cx);
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            dialog.error = Some(crate::user_error::engine_unavailable(state).into());
            cx.notify();
            return;
        };
        let space_id = project_for(
            &state.spaces,
            state.local_device_id.as_deref(),
            &session.cwd,
        )
        .map(|space| space.id.clone());
        let Ok(params) = serde_json::to_value(ImportCliSessionRequest {
            chat_id: uuid::Uuid::new_v4().to_string(),
            harness: session.harness,
            session_id: session.session_id.clone(),
            space_id,
        }) else {
            return;
        };
        dialog.importing = Some(session.session_id.clone());
        dialog.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = engine
                .client()
                .call_as::<halterio_proto::Chat>(methods::IMPORT_CLI_SESSION, params)
                .await;
            this.update(cx, |this, cx| match reply {
                Ok(chat) => {
                    this.import_sessions = None;
                    let id = chat.id.clone();
                    // Selectable before the registry watch delivers the row.
                    this.state.update(cx, |state, _| {
                        if !state.chats.iter().any(|c| c.id == id) {
                            let mut chats = state.chats.clone();
                            chats.push(chat);
                            state.apply_chats(chats);
                        }
                    });
                    this.open_chat(id, cx);
                }
                Err(error) => {
                    if let Some(dialog) = this.import_sessions.as_mut() {
                        dialog.importing = None;
                        dialog.error =
                            Some(crate::user_error::describe("import the session", &error).into());
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_import_sessions(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.import_sessions.as_ref()?;
        let now = Utc::now();
        let (spaces, local) = {
            let state = self.state.read(cx);
            (state.spaces.clone(), state.local_device_id.clone())
        };
        let muted = |copy: SharedString| {
            div()
                .py(px(24.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child(copy)
                .into_any_element()
        };
        let body: AnyElement = match &dialog.phase {
            ImportPhase::Loading => muted("Looking for sessions…".into()),
            ImportPhase::Failed(error) => muted(error.clone()),
            ImportPhase::Ready(listed) if listed.sessions.is_empty() => {
                muted(empty_copy(&listed.sources).into())
            }
            ImportPhase::Ready(listed) => {
                let mut list = div()
                    .id("import-sessions-list")
                    .h(px(LIST_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&dialog.scroll)
                    .flex()
                    .flex_col()
                    .gap(px(2.0));
                for group in groups(&listed.sessions) {
                    let project = project_for(&spaces, local.as_deref(), group.cwd);
                    let name = project
                        .and_then(|p| p.name.clone())
                        .unwrap_or_else(|| folder_name(group.cwd).to_owned());
                    list = list.child(
                        div()
                            .pt(px(10.0))
                            .pb(px(4.0))
                            .px(px(8.0))
                            .flex()
                            .items_baseline()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(11.0))
                                    .text_color(theme.text_faint)
                                    .child(group.cwd.to_owned()),
                            ),
                    );
                    for session in group.sessions {
                        list = list.child(self.session_row(session, dialog, now, &theme, cx));
                    }
                }
                crate::edge_fade::edge_faded(LIST_FADE, true, true, list)
                    .fade_overflow_y(&dialog.scroll)
                    .into_any_element()
            }
        };
        let card = popover::dialog_card(&theme)
            .w(px(600.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_import_sessions(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Import a CLI session"))
            .child(div().mt(px(4.0)).child(popover::dialog_body(
                &theme,
                "Sessions Claude Code, Codex and OpenCode keep on this computer. \
                 Importing copies the conversation into a chat that continues the same \
                 session, so you can still resume it in the terminal.",
            )))
            .child(div().mt(px(8.0)).child(body))
            .children(dialog.error.clone().map(|error| {
                div()
                    .mt(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                div().mt(px(14.0)).flex().justify_end().child(
                    popover::btn_ghost(&theme, "Close", "import-sessions-close")
                        .id("import-sessions-close")
                        .on_click(cx.listener(|this, _, _, cx| this.close_import_sessions(cx))),
                ),
            )
            .into_any_element();
        Some(popover::modal("import-sessions", viewport, card))
    }

    fn session_row(
        &self,
        session: &CliSession,
        dialog: &ImportSessionsDialog,
        now: DateTime<Utc>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon_path, tint) = crate::pickers::harness_brand_icon(session.harness);
        let importing = dialog.importing.as_deref() == Some(session.session_id.as_str());
        let busy = dialog.importing.is_some();
        let when = DateTime::from_timestamp_millis(session.updated_at)
            .map(|at| crate::pull_requests::relative_time(at, now))
            .unwrap_or_default();
        let mut meta = format!("{} · {when}", harness_label(session.harness));
        if let Some(branch) = &session.branch {
            meta.push_str(&format!(" · {branch}"));
        }
        let action = if importing {
            "Importing…"
        } else if session.chat_id.is_some() {
            "Open"
        } else {
            "Import"
        };
        let id = SharedString::from(format!("import-session-{}", session.session_id));
        let target = session.clone();
        popover::menu_row(theme, false, id.clone())
            .id(gpui::ElementId::Name(id))
            .w_full()
            .min_w_0()
            .when(busy && !importing, |row| row.opacity(0.5))
            .when(!busy, |row| {
                row.on_click(
                    cx.listener(move |this, _, _, cx| this.import_cli_session(target.clone(), cx)),
                )
            })
            .child(
                crate::icons::icon(icon_path)
                    .size(px(15.0))
                    .flex_none()
                    .text_color(tint.unwrap_or(theme.text_muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().min_w_0().truncate().child(session.title.clone()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(11.0))
                            .text_color(theme.text_muted)
                            .child(meta),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(crate::theme::hairline(0.12))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(if session.chat_id.is_some() {
                        theme.text_muted
                    } else {
                        theme.text
                    })
                    .child(action),
            )
            .into_any_element()
    }

    /// Fixture hook: open the dialog, which lists the engine's stores.
    pub fn fixture_open_import_sessions(&mut self, cx: &mut Context<Self>) {
        self.open_import_sessions(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(harness: HarnessId, id: &str, cwd: &str, at: i64) -> CliSession {
        CliSession {
            harness,
            session_id: id.into(),
            cwd: cwd.into(),
            title: id.into(),
            updated_at: at,
            branch: None,
            chat_id: None,
        }
    }

    #[test]
    fn sessions_group_by_folder_newest_first() {
        let sessions = vec![
            session(HarnessId::Codex, "c", "/w/app", 30),
            session(HarnessId::ClaudeCode, "a", "/w/api", 20),
            session(HarnessId::Opencode, "o", "/w/app", 10),
        ];
        let grouped = groups(&sessions);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].cwd, "/w/app");
        assert_eq!(
            grouped[0]
                .sessions
                .iter()
                .map(|s| s.session_id.as_str())
                .collect::<Vec<_>>(),
            ["c", "o"]
        );
        assert_eq!(folder_name("/w/app/"), "app");
        assert_eq!(folder_name(r"C:\w\api"), "api");
    }

    #[test]
    fn a_session_joins_the_deepest_local_project_holding_it() {
        let space = |id: &str, device: &str, path: &str| -> halterio_proto::Space {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": device, "path": path, "createdAt": "2026-11-09T00:00:00Z"
            }))
            .unwrap()
        };
        let spaces = vec![
            space("root", "mac", "/w"),
            space("app", "mac", "/w/app"),
            space("remote", "pc", "/w/app/sub"),
        ];
        let found = |cwd| project_for(&spaces, Some("mac"), cwd).map(|s| s.id.as_str());
        assert_eq!(found("/w/app/sub"), Some("app"));
        assert_eq!(found("/w/apple"), Some("root"));
        assert_eq!(found("/elsewhere"), None);
    }

    #[test]
    fn the_empty_list_names_what_was_looked_at() {
        let source = |harness, found, error: Option<&str>| CliSessionSource {
            harness,
            path: "/p".into(),
            found,
            error: error.map(str::to_owned),
        };
        assert_eq!(
            empty_copy(&[source(HarnessId::ClaudeCode, false, None)]),
            "No Claude Code, Codex or OpenCode sessions on this computer yet."
        );
        assert_eq!(
            empty_copy(&[
                source(HarnessId::ClaudeCode, true, None),
                source(HarnessId::Codex, true, None)
            ]),
            "Claude Code and Codex have no sessions to import yet."
        );
        assert!(
            empty_copy(&[source(HarnessId::Opencode, true, Some("locked"))])
                .contains("OpenCode’s sessions at /p: locked")
        );
    }
}
