//! Local beside the synced workspace, and work a start left waiting.
//!
//! After a sign-in the next start opens the synced workspace, and what is in
//! Local alone is out of sight. The sidebar says so in a small card, on
//! every start that finds such work: “Import…” brings it over, “Open Local”
//! goes back to it, and × puts the card away until Local has something newer
//! (`halterio_engine::local_import`). “Open Local” neither signs out nor
//! uploads anything, and lasts until “Open synced workspace”
//! (`halterio_engine::workspace_choice`).
//!
//! The same card says why nothing started by itself, for a copied folder or
//! a start without resuming, with the one button that starts it, and which
//! sessions an ordinary start picked back up (`halterio_engine::boot_hold`).
//! One card at a time, in that order of weight.

use std::collections::HashSet;
use std::path::Path;

use halterio_engine::boot_hold::{self, BootAction, BootSession, BootStatus, HoldReason};
use halterio_engine::local_import::{LocalImportStatus, LocalSession};
use halterio_engine::workspace_choice;

use super::settings::widgets::{self, ActionTone};
use super::*;

/// Turns are picked back up a moment after the engine answers: ask again.
const RESUMED_AFTER: Duration = Duration::from_secs(4);
/// Height of the import dialog's scrolling list.
const LIST_HEIGHT: f32 = 300.0;
/// How many resumed sessions the card names.
const NAMED: usize = 3;

#[derive(Default)]
pub(super) struct LocalWork {
    /// The person stays in Local while signed in: the choice on disk, read
    /// once per engine and after each change here.
    stays_local: bool,
    /// There is a Local to open.
    has_local: bool,
    /// The engine `boot` and `local` are from.
    asked: Option<crate::state::EngineHandle>,
    boot: BootStatus,
    local: LocalImportStatus,
    /// The waiting-work card was put away; Settings → General keeps the
    /// button.
    held_away: bool,
    /// “Start fresh” was picked: that is an answer to the card.
    started_fresh: bool,
    dialog: Option<ImportDialog>,
    /// The sessions the import brings; `None` is everything missing.
    picked: Option<Vec<String>>,
    fetch: Option<Task<()>>,
    action: Option<Task<()>>,
}

struct ImportDialog {
    unticked: HashSet<String>,
    scroll: gpui::ScrollHandle,
}

fn counted(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// “3 sessions and 1 project in Local aren’t in this workspace.”
fn missing_line(local: &LocalImportStatus) -> Option<String> {
    let what = match (local.available_chats, local.available_spaces) {
        (0, 0) => return None,
        (chats, 0) => counted(chats, "session"),
        (0, spaces) => counted(spaces, "project"),
        (chats, spaces) => format!(
            "{} and {}",
            counted(chats, "session"),
            counted(spaces, "project")
        ),
    };
    let one = local.available_chats + local.available_spaces == 1;
    Some(format!(
        "{what} in Local {} in this workspace.",
        if one { "isn’t" } else { "aren’t" }
    ))
}

/// Imported before and used in Local since: the import doesn’t touch those.
fn continued_line(local: &LocalImportStatus) -> Option<String> {
    (local.continued_chats > 0).then(|| {
        format!(
            "{} you brought over went on in Local.",
            counted(local.continued_chats, "session")
        )
    })
}

/// Why nothing started by itself: the card's title, its text and its button.
fn held_copy(reason: HoldReason) -> (&'static str, &'static str, &'static str) {
    match reason {
        HoldReason::Copy => (
            "Nothing was started here",
            "Halterio’s data folder was copied or moved, so its agents wait. Two copies would do \
             the same work twice.",
            "This is my Halterio now",
        ),
        HoldReason::Asked => (
            "Opened without resuming",
            "Scheduled messages, retries, goals and automations wait until you start them.",
            "Start waiting work",
        ),
        HoldReason::Local => (
            "Local’s work is waiting",
            "Scheduled messages, retries, goals and automations here wait until you start them.",
            "Start waiting work",
        ),
    }
}

fn interrupted_line(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 session was cut off. Send it a message to continue.".into()),
        n => Some(format!(
            "{n} sessions were cut off. Send one a message to continue it."
        )),
    }
}

/// What the import takes when some rows are unticked: `None` for all of it,
/// which an engine from before the list also understands.
fn picked(sessions: &[LocalSession], unticked: &HashSet<String>) -> Option<Vec<String>> {
    (!unticked.is_empty()).then(|| {
        sessions
            .iter()
            .filter(|session| !unticked.contains(&session.chat_id))
            .map(|session| session.chat_id.clone())
            .collect()
    })
}

/// `method`'s answer; the default from an engine that doesn't know it.
async fn ask<T: serde::de::DeserializeOwned + Default>(
    engine: &crate::state::EngineHandle,
    method: &str,
) -> T {
    match engine.client().call(method, serde_json::json!({})).await {
        Ok(value) => serde_json::from_value(value).unwrap_or_default(),
        Err(error) => {
            tracing::debug!(%error, method, "no answer about local work");
            T::default()
        }
    }
}

impl Shell {
    pub(super) fn new_local_work(data_dir: &Path) -> LocalWork {
        LocalWork {
            stays_local: workspace_choice::stays_local(data_dir),
            ..LocalWork::default()
        }
    }

    /// Ask a newly attached engine what it left alone.
    pub(super) fn follow_local_work(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            if self.local_work.asked.take().is_some() {
                self.local_work.fetch = None;
                self.local_work.boot = BootStatus::default();
                self.local_work.local = LocalImportStatus::default();
                self.local_work.dialog = None;
            }
            return;
        };
        if self.local_work.stays_local && matches!(state.auth, Some(AuthState::SignedOut)) {
            self.local_work.stays_local = workspace_choice::stays_local(&self.data_dir);
        }
        if state.workspace_scope.is_none()
            || !matches!(state.connection, ConnectionStatus::Ready)
            || self
                .local_work
                .asked
                .as_ref()
                .is_some_and(|asked| asked.same_connection(&engine))
        {
            return;
        }
        self.local_work.asked = Some(engine);
        self.local_work.held_away = false;
        self.local_work.stays_local = workspace_choice::stays_local(&self.data_dir);
        self.local_work.has_local = self.data_dir.join("profiles/local/docs.sqlite3").is_file();
        self.load_local_work(cx);
    }

    pub(super) fn load_local_work(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.local_work.asked.clone() else {
            return;
        };
        let synced = self.state.read(cx).workspace_scope == Some(WorkspaceScope::Synced);
        let started_fresh = synced && std::mem::take(&mut self.local_work.started_fresh);
        let remote = matches!(engine.mode(), EngineMode::Remote { .. });
        self.local_work.fetch = Some(cx.spawn(async move |this, cx| {
            let boot: BootStatus = ask(&engine, methods::BOOT_STATUS).await;
            this.update(cx, |shell, cx| {
                // `--no-resume` came too late for an engine that ran already.
                if remote && boot.held.is_none() && boot_hold::asked(&shell.data_dir) {
                    boot_hold::forget_ask(&shell.data_dir);
                    shell.show_notice(
                        crate::toast::ToastKind::Info,
                        "Halterio was already running, so its work goes on. To start without \
                         resuming, use Settings → General → Restart without resuming.",
                        cx,
                    );
                }
                shell.local_work.boot = boot;
                cx.notify();
            })
            .ok();
            if synced {
                if started_fresh {
                    let _: serde_json::Value = ask(&engine, methods::DISMISS_LOCAL_WORK).await;
                }
                let local: LocalImportStatus = ask(&engine, methods::LOCAL_IMPORT_STATUS).await;
                this.update(cx, |shell, cx| {
                    shell.local_work.local = local;
                    cx.notify();
                })
                .ok();
            }
            cx.background_executor().timer(RESUMED_AFTER).await;
            let boot: BootStatus = ask(&engine, methods::BOOT_STATUS).await;
            this.update(cx, |shell, cx| {
                if shell.local_work.boot != boot {
                    shell.local_work.boot = boot;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Signed in, and in Local by choice.
    pub(super) fn staying_in_local(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        self.local_work.stays_local
            && state.signed_in()
            && state.workspace_scope == Some(WorkspaceScope::Local)
            && self.sync_flow == SyncFlow::Idle
    }

    /// [`sync_flow_after_auth`], but Local by choice is not a switch on its
    /// way: nothing offers one until the person opens the synced workspace.
    pub(super) fn next_sync_flow(
        &self,
        scope: Option<WorkspaceScope>,
        auth: Option<&AuthState>,
    ) -> SyncFlow {
        match sync_flow_after_auth(self.sync_flow, scope, auth) {
            SyncFlow::SwitchOffer { .. }
                if self.sync_flow == SyncFlow::Idle && self.chose_local() =>
            {
                SyncFlow::Idle
            }
            next => next,
        }
    }

    pub(super) fn chose_local(&self) -> bool {
        self.local_work.stays_local
    }

    /// Why this start starts nothing by itself, for Settings → General.
    pub(super) fn held_work(&self) -> Option<HoldReason> {
        self.local_work.boot.held
    }

    /// The sign-in opens the synced workspace again: the switch is on its
    /// way. `false`, with a toast, when the choice can't be changed.
    pub(super) fn leave_local(&mut self, import: bool, cx: &mut Context<Self>) -> bool {
        if let Err(error) = workspace_choice::forget(&self.data_dir) {
            let message = crate::user_error::describe("open the synced workspace", &error);
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return false;
        }
        self.local_work.stays_local = false;
        self.local_work.picked = None;
        self.local_work.started_fresh = !import;
        true
    }

    /// The import's parameters: what the dialog left ticked.
    pub(super) fn local_import_params(&self) -> serde_json::Value {
        match &self.local_work.picked {
            Some(ids) => serde_json::json!({ "chatIds": ids }),
            None => serde_json::json!({}),
        }
    }

    // ---- actions ----

    /// “Open Local”: restart into Local, signed in, with nothing uploaded.
    fn open_local_workspace(&mut self, cx: &mut Context<Self>) {
        self.close_user_menu(cx);
        if self.restart_engine_after("open Local", workspace_choice::open_local, cx) {
            self.local_work.stays_local = true;
        }
    }

    /// “Stay in Local”, before the switch ever happened: nothing restarts.
    fn stay_in_local(&mut self, cx: &mut Context<Self>) {
        self.close_user_menu(cx);
        if let Err(error) = workspace_choice::stay_local(&self.data_dir) {
            let message = crate::user_error::describe("save this choice", &error);
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        }
        self.local_work.stays_local = true;
        self.sync_flow = SyncFlow::Idle;
        cx.notify();
    }

    pub(super) fn open_synced_workspace(&mut self, cx: &mut Context<Self>) {
        self.close_user_menu(cx);
        // The page that asks whether to bring Local's work.
        self.sync_flow = SyncFlow::SwitchOffer { notice_open: true };
        cx.notify();
    }

    fn sign_out_in_local(&mut self, cx: &mut Context<Self>) {
        self.close_user_menu(cx);
        self.call_local_work("sign out", methods::SIGN_OUT, serde_json::json!({}), cx);
    }

    pub(super) fn restart_without_resuming(&mut self, cx: &mut Context<Self>) {
        self.restart_engine_after(
            "restart Halterio",
            |dir| boot_hold::keep(dir, HoldReason::Asked),
            cx,
        );
    }

    /// Write `choose` down, then stop the engine and start it again: both of
    /// these choices are read when it starts.
    fn restart_engine_after(
        &mut self,
        doing: &'static str,
        choose: impl FnOnce(&Path) -> std::io::Result<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.runtime_change_task.is_some() {
            return false;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return false;
        };
        if let Err(error) = choose(&self.data_dir) {
            let message = crate::user_error::describe(doing, &error);
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return false;
        }
        self.state.update(cx, |state, _| state.expect_engine_exit());
        let (ipc_port, data_dir) = (self.boot.ipc_port, self.data_dir.clone());
        let stop = Tokio::spawn(cx, async move {
            stop_synced_runtime(engine, ipc_port, &data_dir).await
        });
        let (state, boot) = (self.state.clone(), self.boot.clone());
        self.runtime_change_task = Some(cx.spawn(async move |this, cx| {
            let result = match stop.await {
                Ok(result) => result,
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |shell, cx| {
                shell.runtime_change_task = None;
                if let Err(error) = result {
                    let message = crate::user_error::describe(doing, error);
                    shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                }
                // Either way: an engine that wouldn't stop is attached again,
                // and its next start follows the choice.
                shell.org = None;
                shell.space_boot_applied = false;
                state.update(cx, |state, cx| state.prepare_runtime_replacement(cx));
                AppState::bootstrap(state.clone(), boot, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
        true
    }

    /// “Start waiting work” and “This is my Halterio now”.
    pub(super) fn release_held_work(&mut self, cx: &mut Context<Self>) {
        // An engine this window starts later isn't held either.
        boot_hold::forget_ask(&self.data_dir);
        self.call_local_work(
            "start the waiting work",
            methods::BOOT_ACT,
            serde_json::json!({ "action": BootAction::Release }),
            cx,
        );
    }

    fn resumed_seen(&mut self, cx: &mut Context<Self>) {
        self.local_work.boot.resumed.clear();
        self.call_local_work(
            "put this away",
            methods::BOOT_ACT,
            serde_json::json!({ "action": BootAction::Seen }),
            cx,
        );
    }

    fn dismiss_local_work(&mut self, cx: &mut Context<Self>) {
        self.local_work.local.dismissed = true;
        self.call_local_work(
            "put this away",
            methods::DISMISS_LOCAL_WORK,
            serde_json::json!({}),
            cx,
        );
    }

    /// Call `method` and take over what a `BootAct` answers.
    fn call_local_work(
        &mut self,
        doing: &'static str,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.local_work.action = Some(cx.spawn(async move |this, cx| {
            let reply = engine.client().call(method, params).await;
            this.update(cx, |shell, cx| {
                match reply {
                    Ok(value) if method == methods::BOOT_ACT => {
                        shell.local_work.boot = serde_json::from_value(value).unwrap_or_default();
                    }
                    Ok(_) => {}
                    Err(error) => {
                        let message = crate::user_error::rpc(doing, &error);
                        shell.show_notice(crate::toast::ToastKind::Error, message, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- the card ----

    pub(super) fn render_local_work_card(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let work = &self.local_work;
        let busy = self.runtime_change_task.is_some();
        if let Some(reason) = work.boot.held.filter(|_| !work.held_away) {
            let (title, body, button) = held_copy(reason);
            let cut_off = interrupted_line(work.boot.interrupted.len());
            return Some(
                card(theme, "held-work", title)
                    .child(line(theme, body))
                    .children(cut_off.map(|text| line(theme, text)))
                    .child(
                        div().flex().child(
                            widgets::text_action(theme, ActionTone::Filled, button)
                                .id("held-work-start")
                                .debug_selector(|| "held-work-start".into())
                                .on_click(cx.listener(|this, _, _, cx| this.release_held_work(cx))),
                        ),
                    )
                    .child(close(theme, "held-work-close").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.local_work.held_away = true;
                            cx.notify();
                        },
                    )))
                    .into_any_element(),
            );
        }
        let synced = self.state.read(cx).workspace_scope == Some(WorkspaceScope::Synced);
        if synced && work.local.any() && !work.local.dismissed {
            let importable = work.local.available_chats + work.local.available_spaces > 0;
            return Some(
                card(theme, "local-work", "You have work in Local")
                    .children(missing_line(&work.local).map(|text| line(theme, text)))
                    .children(continued_line(&work.local).map(|text| line(theme, text)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .when(busy, |row| row.opacity(0.5))
                            .when(importable, |row| {
                                row.child(
                                    widgets::text_action(theme, ActionTone::Filled, "Import…")
                                        .id("local-work-import")
                                        .debug_selector(|| "local-work-import".into())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.open_local_import(cx)
                                            }),
                                        ),
                                )
                            })
                            .child(
                                widgets::text_action(theme, ActionTone::Quiet, "Open Local")
                                    .id("local-work-open")
                                    .debug_selector(|| "local-work-open".into())
                                    .tooltip(widgets::text_tooltip(
                                        "Restarts Halterio into Local. Anything running now is \
                                         interrupted. You stay signed in and nothing is uploaded.",
                                    ))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_local_workspace(cx)),
                                    ),
                            ),
                    )
                    .child(
                        close(theme, "local-work-close")
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_local_work(cx))),
                    )
                    .into_any_element(),
            );
        }
        let resumed = work.boot.resumed.clone();
        if resumed.is_empty() {
            return None;
        }
        let title = match resumed.len() {
            1 => "Picked 1 session back up".to_owned(),
            n => format!("Picked {n} sessions back up"),
        };
        let more = resumed.len().saturating_sub(NAMED);
        Some(
            card(theme, "resumed-work", title)
                .child(
                    div().flex().flex_col().children(
                        resumed
                            .into_iter()
                            .take(NAMED)
                            .map(|session| self.resumed_row(session, theme, cx)),
                    ),
                )
                .when(more > 0, |card| {
                    card.child(line(theme, format!("and {more} more")))
                })
                .child(
                    close(theme, "resumed-work-close")
                        .on_click(cx.listener(|this, _, _, cx| this.resumed_seen(cx))),
                )
                .into_any_element(),
        )
    }

    fn resumed_row(
        &self,
        session: BootSession,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("resumed-{}", session.chat_id));
        let title = session.title.unwrap_or_else(|| "New session".into());
        div()
            .id(gpui::ElementId::Name(id))
            .py(px(2.0))
            .min_w_0()
            .truncate()
            .role(gpui::Role::Button)
            .aria_label(format!("Open {title}"))
            .tab_index(0)
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|s| s.text_color(theme.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_chat(session.chat_id.clone(), cx);
            }))
            .child(title)
            .into_any_element()
    }

    // ---- the account menu ----

    /// The account menu's line about where the next start goes.
    pub(super) fn local_work_menu_note(&self, cx: &App) -> Option<SharedString> {
        if self.staying_in_local(cx) {
            let email = self
                .state
                .read(cx)
                .auth_user()
                .map(|user| format!("Signed in as {}. ", user.email))
                .unwrap_or_default();
            return Some(
                format!("{email}Halterio opens Local until you open the synced workspace.").into(),
            );
        }
        let pending = self.state.read(cx).workspace_scope == Some(WorkspaceScope::Local)
            && matches!(
                self.sync_flow,
                SyncFlow::SwitchOffer { .. } | SyncFlow::RestartPending { .. }
            );
        pending.then_some(
            "The next start opens your synced workspace. The sessions here stay in Local, on this \
             computer, until you import them."
                .into(),
        )
    }

    pub(super) fn local_work_menu_rows(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        type Act = fn(&mut Shell, &mut Context<Shell>);
        let mut rows: Vec<(&'static str, &'static str, &'static str, Act)> = Vec::new();
        let scope = self.state.read(cx).workspace_scope;
        if self.staying_in_local(cx) {
            rows.push((
                "user-menu-open-synced",
                icons::GLOBAL,
                "Open synced workspace",
                Self::open_synced_workspace,
            ));
            rows.push((
                "user-menu-signout-local",
                icons::LOGOUT_2,
                "Sign out",
                Self::sign_out_in_local,
            ));
        } else if scope == Some(WorkspaceScope::Local)
            && matches!(self.sync_flow, SyncFlow::SwitchOffer { .. })
        {
            rows.push((
                "user-menu-stay-local",
                icons::LAPTOP,
                "Stay in Local",
                Self::stay_in_local,
            ));
        } else if scope == Some(WorkspaceScope::Synced) && self.sync_flow == SyncFlow::Idle {
            let local = &self.local_work.local;
            if local.available_chats + local.available_spaces > 0 {
                rows.push((
                    "user-menu-import-local",
                    icons::DOWNLOAD,
                    "Import from Local…",
                    Self::open_local_import,
                ));
            }
            if self.local_work.has_local && self.runtime_change_task.is_none() {
                rows.push((
                    "user-menu-open-local",
                    icons::LAPTOP,
                    "Open Local",
                    Self::open_local_workspace,
                ));
            }
        }
        rows.into_iter()
            .map(|(id, glyph, label, act)| {
                popover::menu_row(theme, false, id)
                    .id(id)
                    .debug_selector(move || id.into())
                    .on_click(cx.listener(move |this, _, _, cx| act(this, cx)))
                    .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
                    .child(SharedString::from(label))
                    .into_any_element()
            })
            .collect()
    }

    // ---- the import dialog ----

    pub(super) fn open_local_import(&mut self, cx: &mut Context<Self>) {
        self.close_user_menu(cx);
        self.local_work.dialog = Some(ImportDialog {
            unticked: HashSet::new(),
            scroll: gpui::ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(super) fn close_local_import(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.local_work.dialog.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    fn start_local_import(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.local_work.dialog.take() else {
            return;
        };
        self.local_work.picked = picked(&self.local_work.local.sessions, &dialog.unticked);
        self.spawn_local_import(cx);
    }

    pub(super) fn render_local_import(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.local_work.dialog.as_ref()?;
        let local = &self.local_work.local;
        let now = Utc::now();
        let ticked = local
            .sessions
            .iter()
            .filter(|session| !dialog.unticked.contains(&session.chat_id))
            .count();
        // Only projects are missing, or the engine is from before the list.
        let unlisted = local.sessions.is_empty();
        let label = match (unlisted, ticked) {
            (true, _) => "Import".to_owned(),
            (false, 0) => "Import sessions".to_owned(),
            (false, n) => format!("Import {}", counted(n, "session")),
        };
        let enabled = unlisted || ticked > 0;
        let mut list = div()
            .id("local-import-list")
            .max_h(px(LIST_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&dialog.scroll)
            .flex()
            .flex_col()
            .gap(px(2.0));
        for session in &local.sessions {
            let on = !dialog.unticked.contains(&session.chat_id);
            list = list.child(import_row(session, on, now, &theme, cx));
        }
        let card = popover::dialog_card(&theme)
            .w(px(520.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_local_import(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Import from Local"))
            .child(div().mt(px(4.0)).child(popover::dialog_body(
                &theme,
                format!(
                    "{} Importing copies them here, where they sync to your other devices. \
                     Local keeps its own copy.",
                    missing_line(local).unwrap_or_default()
                ),
            )))
            .when(!unlisted, |card| card.child(div().mt(px(10.0)).child(list)))
            .child(
                div()
                    .mt(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(line(
                        &theme,
                        "Comes along: messages, side chats and projects, and for a bug in the \
                         Hive also its crew, its notes and its files. Attachments open from \
                         where they are.",
                    ))
                    .child(line(
                        &theme,
                        "Stays in Local: automations, timers and watchers, goals, the Hive’s \
                         outcomes and templates, connectors, and project variables and actions.",
                    )),
            )
            .child(
                div()
                    .mt(px(14.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "local-import-cancel")
                            .id("local-import-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_local_import(cx);
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, &label)
                            .id("local-import-start")
                            .debug_selector(|| "local-import-start".into())
                            .when(!enabled, |button| button.opacity(0.35).cursor_default())
                            .when(enabled, |button| {
                                button.on_click(
                                    cx.listener(|this, _, _, cx| this.start_local_import(cx)),
                                )
                            }),
                    ),
            )
            .into_any_element();
        Some(popover::modal("local-import", viewport, card))
    }

    // ---- fixtures ----

    /// Fixture hook: what the engine would have answered.
    pub fn fixture_local_work(
        &mut self,
        boot: BootStatus,
        local: LocalImportStatus,
        cx: &mut Context<Self>,
    ) {
        self.local_work.asked = self.state.read(cx).engine().cloned();
        self.local_work.fetch = None;
        self.local_work.has_local = true;
        self.local_work.boot = boot;
        self.local_work.local = local;
        cx.notify();
    }

    /// Fixture hook: the import dialog, with `unticked` left out.
    pub fn fixture_local_import(&mut self, unticked: &[&str], cx: &mut Context<Self>) {
        self.open_local_import(cx);
        if let Some(dialog) = self.local_work.dialog.as_mut() {
            dialog.unticked = unticked.iter().map(|id| (*id).to_owned()).collect();
        }
    }

    /// Fixture hook: the account menu, while sync waits for the next start
    /// or (`staying`) with Local chosen over it.
    pub fn fixture_account_menu(&mut self, staying: bool, cx: &mut Context<Self>) {
        self.local_work.stays_local = staying;
        self.sync_flow = match self.state.read(cx).workspace_scope {
            Some(WorkspaceScope::Local) if !staying => SyncFlow::SwitchOffer { notice_open: false },
            _ => SyncFlow::Idle,
        };
        self.user_menu.open(());
        cx.notify();
    }
}

fn import_row(
    session: &LocalSession,
    on: bool,
    now: DateTime<Utc>,
    theme: &Theme,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let title = session
        .title
        .clone()
        .unwrap_or_else(|| "New session".into());
    let mut meta: Vec<String> = Vec::new();
    meta.extend(session.project.clone());
    if session.hive {
        meta.push("Hive".into());
    }
    if session.side_chats > 0 {
        meta.push(counted(session.side_chats, "side chat"));
    }
    if let Some(at) = DateTime::from_timestamp_millis(session.last_active_ms) {
        meta.push(crate::pull_requests::relative_time(at, now));
    }
    let id = SharedString::from(format!("local-import-{}", session.chat_id));
    let chat_id = session.chat_id.clone();
    popover::menu_row(theme, false, id.clone())
        .id(gpui::ElementId::Name(id))
        .w_full()
        .min_w_0()
        .role(gpui::Role::CheckBox)
        .aria_label(title.clone())
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(dialog) = this.local_work.dialog.as_mut() {
                if !dialog.unticked.remove(&chat_id) {
                    dialog.unticked.insert(chat_id.clone());
                }
                cx.notify();
            }
        }))
        .child(hive::check_box(theme, on))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().min_w_0().truncate().child(title))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::typography::ui_rems(11.0))
                        .text_color(theme.text_muted)
                        .child(meta.join(" · ")),
                ),
        )
        .into_any_element()
}

/// The sidebar's card: a title, then what the caller adds.
fn card(
    theme: &Theme,
    id: &'static str,
    title: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .relative()
        .flex_none()
        .mx(px(Theme::SPACE_SM))
        .p(px(10.0))
        .rounded(px(Theme::CONTROL_RADIUS))
        .bg(theme.wash(0.05))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .pr(px(20.0))
                .text_size(crate::typography::ui_rems(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title.into()),
        )
}

fn line(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(11.5))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

fn close(theme: &Theme, id: &'static str) -> gpui::Stateful<gpui::Div> {
    popover::keyboard_button(div(), theme)
        .id(id)
        .debug_selector(move || id.into())
        .aria_label("Dismiss")
        .absolute()
        .top(px(6.0))
        .right(px(6.0))
        .size(px(20.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(theme.glass_hover()))
        .child(
            icon(icons::CLOSE)
                .size(px(12.0))
                .text_color(theme.text_muted),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    use gpui::TestAppContext;

    const SESSION: &str =
        r#"{"refreshToken":"r","user":{"id":"user_1","email":"u@example.com"},"orgId":"org_1"}"#;

    fn boot(dir: &Path, ipc_port: u16) -> EngineBootConfig {
        EngineBootConfig {
            data_dir: dir.to_path_buf(),
            ipc_port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: Some("client_test".into()),
            default_harness: halterio_proto::HarnessId::Mock,
        }
    }

    /// The restart behind “Open Local” and back, over real engines.
    #[tokio::test]
    async fn open_local_keeps_the_sign_in_and_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");
        std::fs::write(&session, SESSION).unwrap();
        let port = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            listener.local_addr().unwrap().port()
        };
        let start = || crate::state::EngineHandle::bootstrap(boot(dir.path(), port));

        let synced = start().await.unwrap();
        assert_eq!(synced.engine_info().workspace_scope, WorkspaceScope::Synced);
        workspace_choice::open_local(dir.path()).unwrap();
        stop_synced_runtime(synced, port, dir.path()).await.unwrap();

        let local = start().await.unwrap();
        assert_eq!(local.engine_info().workspace_scope, WorkspaceScope::Local);
        assert!(session.exists(), "still signed in");
        let status: BootStatus = ask(&local, methods::BOOT_STATUS).await;
        assert_eq!(status.held, Some(HoldReason::Local));
        workspace_choice::forget(dir.path()).unwrap();
        stop_synced_runtime(local, port, dir.path()).await.unwrap();

        let synced = start().await.unwrap();
        assert_eq!(synced.engine_info().workspace_scope, WorkspaceScope::Synced);
        let status: BootStatus = ask(&synced, methods::BOOT_STATUS).await;
        assert_eq!(status.held, None);
        synced.shutdown().await;
    }

    fn signed_in(scope: WorkspaceScope, state: &mut AppState) {
        state.workspace_scope = Some(scope);
        state.connection = ConnectionStatus::Ready;
        state.auth = Some(AuthState::SignedIn {
            user: halterio_proto::UserProfile {
                id: "user_1".into(),
                email: "u@example.com".into(),
                name: None,
            },
            org_id: Some("org_1".into()),
        });
    }

    fn shell(
        dir: &Path,
        cx: &mut TestAppContext,
    ) -> (Entity<Shell>, Entity<AppState>, gpui::VisualTestContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        let state = cx.new(|_| AppState::new());
        let window = cx.add_window(|_, cx| Shell::new(state.clone(), boot(dir, 0), cx));
        let shell = window.root(cx).unwrap();
        (
            shell,
            state,
            gpui::VisualTestContext::from_window(window.into(), cx),
        )
    }

    #[gpui::test]
    fn local_by_choice_offers_no_switch(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        workspace_choice::open_local(dir.path()).unwrap();
        let (shell, state, mut cx) = shell(dir.path(), cx);
        state.update(&mut cx, |state, cx| {
            signed_in(WorkspaceScope::Local, state);
            cx.notify();
        });
        cx.run_until_parked();
        shell.update(&mut cx, |shell, cx| {
            assert!(shell.staying_in_local(cx));
            // Back to the page that asks about Local's work, and away again.
            shell.open_synced_workspace(cx);
            assert_eq!(shell.sync_flow, SyncFlow::SwitchOffer { notice_open: true });
            assert!(!shell.staying_in_local(cx));
            shell.postpone_sync_restart(cx);
            assert!(shell.staying_in_local(cx));
            // Remote access says so, instead of asking to finish the setup.
            let page = shell.remote_access_page(cx);
            assert!(page.read(cx).local_by_choice());
            // So does whatever else asks to finish the sync setup.
            shell.reopen_sync_notice(cx);
            assert_eq!(shell.sync_flow, SyncFlow::SwitchOffer { notice_open: true });
            // Going there ends the choice.
            assert!(shell.leave_local(true, cx));
        });
        assert!(!workspace_choice::stays_local(dir.path()));
    }

    #[gpui::test]
    fn a_pending_switch_says_where_the_next_start_goes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (shell, state, mut cx) = shell(dir.path(), cx);
        state.update(&mut cx, |state, cx| {
            signed_in(WorkspaceScope::Local, state);
            cx.notify();
        });
        cx.run_until_parked();
        shell.update(&mut cx, |shell, cx| {
            shell.postpone_sync_restart(cx);
            let note = shell.local_work_menu_note(cx).unwrap();
            assert!(note.contains("next start opens your synced workspace"));
            assert!(note.contains("stay in Local"));
            shell.stay_in_local(cx);
            assert!(shell.staying_in_local(cx));
        });
        assert!(workspace_choice::stays_local(dir.path()));
        assert_eq!(boot_hold::kept(dir.path()), None, "nothing was interrupted");
    }

    #[gpui::test]
    fn one_card_at_a_time_and_none_once_put_away(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (shell, state, mut cx) = shell(dir.path(), cx);
        state.update(&mut cx, |state, cx| {
            signed_in(WorkspaceScope::Synced, state);
            cx.notify();
        });
        cx.run_until_parked();
        let card = |shell: &mut Shell, cx: &mut Context<Shell>| {
            let theme = Theme::of(cx).clone();
            shell.render_local_work_card(&theme, cx).is_some()
        };
        shell.update(&mut cx, |shell, cx| {
            assert!(!card(shell, cx));
            shell.local_work.local = LocalImportStatus {
                // Imported once already: what came later counts all the same.
                imported_before: true,
                ..status(2, 0, 0)
            };
            assert!(card(shell, cx));
            shell.local_work.local.dismissed = true;
            assert!(!card(shell, cx));
            shell.local_work.boot.held = Some(HoldReason::Copy);
            assert!(card(shell, cx));
            shell.local_work.held_away = true;
            assert!(!card(shell, cx));
            assert_eq!(shell.held_work(), Some(HoldReason::Copy), "Settings has it");
        });
    }

    fn status(chats: usize, spaces: usize, continued: usize) -> LocalImportStatus {
        LocalImportStatus {
            available_chats: chats,
            available_spaces: spaces,
            continued_chats: continued,
            ..LocalImportStatus::default()
        }
    }

    #[test]
    fn the_card_counts_what_is_only_in_local() {
        assert_eq!(
            missing_line(&status(1, 0, 0)).unwrap(),
            "1 session in Local isn’t in this workspace."
        );
        assert_eq!(
            missing_line(&status(3, 1, 0)).unwrap(),
            "3 sessions and 1 project in Local aren’t in this workspace."
        );
        assert_eq!(missing_line(&status(0, 0, 2)), None);
        assert_eq!(
            continued_line(&status(0, 0, 2)).unwrap(),
            "2 sessions you brought over went on in Local."
        );
    }

    #[test]
    fn unticked_sessions_stay_out_of_the_import() {
        let session = |id: &str| LocalSession {
            chat_id: id.into(),
            title: None,
            project: None,
            last_active_ms: 0,
            hive: false,
            side_chats: 0,
        };
        let sessions = [session("a"), session("b")];
        assert_eq!(picked(&sessions, &HashSet::new()), None);
        assert_eq!(
            picked(&sessions, &HashSet::from(["a".to_owned()])),
            Some(vec!["b".to_owned()])
        );
    }
}
