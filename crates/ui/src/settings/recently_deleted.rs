//! Settings → Recently deleted (docs/design/inbox.md, "Trash"): sessions
//! deleted in the last 30 days, each with the day it will be removed for
//! good, Restore (`Mutate restoreChat`) and Delete now (`Mutate purgeChat`),
//! and Empty for all of them. The list comes with the sidebar preferences
//! (`SidebarPreferencesState.trash`), so it is the same on every device.

use chrono::{DateTime, Datelike, Local, Utc};
use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};

use halterio_proto::session_trash::TrashedSession;
use halterio_rpc::methods;

use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// What the list shows: sessions deleted on their own, newest first. Those
/// that went with another session come and go with it.
pub fn listed(trash: &[TrashedSession]) -> Vec<&TrashedSession> {
    trash
        .iter()
        .filter(|row| row.with_session_id.is_none())
        .collect()
}

/// When a session is removed for good, as its row says it.
pub fn removal_label(purge_at_ms: i64, now: DateTime<Local>) -> String {
    let Some(at) =
        DateTime::<Utc>::from_timestamp_millis(purge_at_ms).map(|at| at.with_timezone(&Local))
    else {
        return String::new();
    };
    let (day, today) = (at.date_naive(), now.date_naive());
    if day <= today {
        "Removed for good today".into()
    } else if Some(day) == today.succ_opt() {
        "Removed for good tomorrow".into()
    } else if day.year() == today.year() {
        format!("Removed for good on {}", at.format("%b %-d"))
    } else {
        format!("Removed for good on {}", at.format("%b %-d, %Y"))
    }
}

/// What the confirmation is about.
#[derive(Clone, Debug, PartialEq)]
enum Confirm {
    /// Delete now, for one session.
    One { chat_id: String, title: String },
    /// Empty.
    All(usize),
}

pub struct RecentlyDeletedPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    error: Option<SharedString>,
    /// A session with an action in flight.
    busy: Option<String>,
    confirm: Option<Confirm>,
    task: Option<Task<()>>,
    _observe: Subscription,
}

impl RecentlyDeletedPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            scroll: widgets::PageScroll::default(),
            error: None,
            busy: None,
            confirm: None,
            task: None,
            _observe: observe,
        }
    }

    /// Escape that reached Settings unclaimed closes the dialog first.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.confirm.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn send(
        &mut self,
        busy: String,
        params: serde_json::Value,
        action: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_some() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.busy = Some(busy);
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                page.busy = None;
                page.task = None;
                if let Err(err) = result {
                    page.error = Some(crate::user_error::rpc(action, &err).into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn restore(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let params = serde_json::json!({ "op": "restoreChat", "chatId": chat_id });
        self.send(chat_id, params, "restore the session", cx);
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        match self.confirm.take() {
            Some(Confirm::One { chat_id, .. }) => {
                let params = serde_json::json!({ "op": "purgeChat", "chatId": chat_id });
                self.send(chat_id, params, "delete the session", cx);
            }
            Some(Confirm::All(_)) => {
                let params = serde_json::json!({ "op": "purgeChat" });
                self.send(String::new(), params, "empty Recently deleted", cx);
            }
            None => {}
        }
    }

    fn render_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let confirm = self.confirm.clone()?;
        let theme = Theme::of(cx).for_popup();
        let (title, body, button) = match &confirm {
            Confirm::One { title, .. } => (
                "Delete now?".to_string(),
                format!(
                    "\u{201C}{title}\u{201D} will be removed for good, with its Cloud machine if it has one. This can\u{2019}t be undone."
                ),
                "Delete now",
            ),
            Confirm::All(count) => (
                "Empty Recently deleted?".to_string(),
                match count {
                    1 => "1 session will be removed for good. This can\u{2019}t be undone."
                        .to_string(),
                    n => format!(
                        "{n} sessions will be removed for good. This can\u{2019}t be undone."
                    ),
                },
                "Empty",
            ),
        };
        let card = popover::dialog_card(&theme)
            .child(popover::dialog_title(&theme, &title))
            .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, body)))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "recently-deleted-cancel")
                            .id("recently-deleted-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_danger(&theme, button)
                            .id("recently-deleted-confirm")
                            .debug_selector(|| "recently-deleted-confirm".into())
                            .on_click(cx.listener(|this, _, _, cx| this.confirmed(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("recently-deleted-dialog", viewport, card))
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// Fixture hook: open the Empty or a Delete now confirmation.
    pub fn fixture_confirm(&mut self, chat_id: Option<String>, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let trash = &state.sidebar_preferences.trash;
        self.confirm = match chat_id {
            Some(chat_id) => {
                let title = trash
                    .iter()
                    .find(|row| row.session_id == chat_id)
                    .and_then(|row| row.title.clone())
                    .unwrap_or_else(|| "Untitled session".into());
                Some(Confirm::One { chat_id, title })
            }
            None => Some(Confirm::All(listed(trash).len())),
        };
        cx.notify();
    }
}

impl popover::ScrollRailHost for RecentlyDeletedPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// One row's data, read out of the state before rendering.
struct Row {
    chat_id: String,
    title: String,
    removal: String,
    deleted: String,
    place: Option<String>,
}

impl Render for RecentlyDeletedPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let dialog = self.render_dialog(window.viewport_size(), cx);
        let theme = Theme::of(cx).for_settings_surface();
        let now = Local::now();
        let rows: Vec<Row> = {
            let state = self.state.read(cx);
            listed(&state.sidebar_preferences.trash)
                .into_iter()
                .map(|row| {
                    let project = row.space_id.as_deref().and_then(|space_id| {
                        state
                            .spaces
                            .iter()
                            .find(|space| space.id == space_id)
                            .map(|space| {
                                space.name.clone().unwrap_or_else(|| {
                                    std::path::Path::new(&space.path)
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| space.path.clone())
                                })
                            })
                    });
                    let device = (!halterio_proto::is_cloud_device(&row.device_id, ""))
                        .then(|| {
                            state
                                .devices
                                .iter()
                                .find(|device| device.id == row.device_id)
                                .map(|device| device.name.clone())
                        })
                        .flatten();
                    let place = match (device, project) {
                        (Some(device), Some(project)) => Some(format!("{device} · {project}")),
                        (device, project) => device.or(project),
                    };
                    let deleted = DateTime::<Utc>::from_timestamp_millis(row.deleted_at_ms)
                        .map(|at| crate::state::format_time_ago(at, Utc::now()))
                        .unwrap_or_default();
                    Row {
                        chat_id: row.session_id.clone(),
                        title: row
                            .title
                            .clone()
                            .unwrap_or_else(|| "Untitled session".into()),
                        removal: removal_label(row.purge_at_ms(), now),
                        deleted,
                        place,
                    }
                })
                .collect()
        };
        let count = rows.len();
        let busy = self.busy.clone();
        let working = self.task.is_some();
        let items: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, row)| {
                let is_busy = busy.as_deref() == Some(row.chat_id.as_str());
                let restore_id = row.chat_id.clone();
                let delete_id = row.chat_id.clone();
                let delete_title = row.title.clone();
                let mut meta = div()
                    .mt(px(2.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_muted)
                    .child(div().flex_none().child(SharedString::from(row.removal)));
                if let Some(place) = row.place {
                    meta = meta
                        .child(SharedString::from("·"))
                        .child(div().min_w_0().truncate().child(SharedString::from(place)));
                }
                widgets::card_row(&theme, ix == 0)
                    .id(("recently-deleted-row", ix))
                    .flex_nowrap()
                    .gap(px(12.0))
                    .child(widgets::row_tile(
                        &theme,
                        crate::icons::TRASH_BIN_MINIMALISTIC,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::typography::ui_rems(13.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(SharedString::from(row.title)),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(crate::typography::ui_rems(11.0))
                                            .text_color(theme.text_muted)
                                            .child(SharedString::from(row.deleted)),
                                    ),
                            )
                            .child(meta),
                    )
                    .child(
                        widgets::action_button(&theme, widgets::ActionTone::QuietDanger)
                            .id(("recently-deleted-delete", ix))
                            .debug_selector(move || format!("recently-deleted-delete-{ix}"))
                            .flex_none()
                            .when(working, |el| el.opacity(0.4).cursor_default())
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.task.is_none() {
                                    this.confirm = Some(Confirm::One {
                                        chat_id: delete_id.clone(),
                                        title: delete_title.clone(),
                                    });
                                    cx.notify();
                                }
                            }))
                            .child(SharedString::from("Delete now")),
                    )
                    .child(
                        widgets::action_button(&theme, widgets::ActionTone::Filled)
                            .id(("recently-deleted-restore", ix))
                            .debug_selector(move || format!("recently-deleted-restore-{ix}"))
                            .flex_none()
                            .when(working, |el| el.opacity(0.4).cursor_default())
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.restore(restore_id.clone(), cx);
                            }))
                            .child(
                                crate::icons::icon(crate::icons::RESTART)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            )
                            .child(SharedString::from(if is_busy {
                                "Restoring…"
                            } else {
                                "Restore"
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let body: AnyElement = if items.is_empty() {
            div()
                .mt(px(96.0))
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .text_color(theme.text_muted)
                .child(
                    crate::icons::icon(crate::icons::TRASH_BIN_MINIMALISTIC)
                        .size(px(28.0))
                        .text_color(theme.text_muted.opacity(0.2)), // contrast-exempt: decorative empty-state glyph
                )
                .child(
                    div()
                        .mt(px(12.0))
                        .text_size(crate::typography::ui_rems(14.0))
                        .child(SharedString::from("Nothing deleted")),
                )
                .child(
                    div()
                        .mt(px(4.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(
                            "Deleted sessions wait here for 30 days.",
                        )),
                )
                .into_any_element()
        } else {
            widgets::section_card(&theme)
                .children(items)
                .into_any_element()
        };

        let empty = (count > 0).then(|| {
            widgets::action_button(&theme, widgets::ActionTone::QuietDanger)
                .id("recently-deleted-empty")
                .debug_selector(|| "recently-deleted-empty".into())
                .flex_none()
                .when(working, |el| el.opacity(0.5).cursor_default())
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.task.is_none() {
                        this.confirm = Some(Confirm::All(count));
                        cx.notify();
                    }
                }))
                .child(
                    crate::icons::icon(crate::icons::TRASH_BIN_MINIMALISTIC)
                        .size(px(16.0))
                        .text_color(theme.text_muted),
                )
                .child(SharedString::from("Empty"))
        });
        let scrollbar = popover::rail(self, "recently-deleted-page-scrollbar", &theme, cx);
        div()
            .id("recently-deleted-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("recently-deleted-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_end()
                                        .gap(px(16.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(widgets::page_header(
                                                    &theme,
                                                    "Recently deleted",
                                                    (count > 0).then_some(count),
                                                ))
                                                .child(widgets::page_subtitle(
                                                    &theme,
                                                    "Deleted sessions stay here for 30 days, then they\u{2019}re removed for good.",
                                                )),
                                        )
                                        .children(empty),
                                )
                                .child(body),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn trashed(id: &str, with: Option<&str>) -> TrashedSession {
        TrashedSession {
            session_id: id.into(),
            title: Some(format!("Title {id}")),
            space_id: None,
            device_id: "mac".into(),
            deleted_at_ms: 0,
            deleted_by: "mac".into(),
            with_session_id: with.map(str::to_owned),
        }
    }

    #[test]
    fn sessions_that_went_with_another_are_not_listed() {
        let trash = [trashed("lead", None), trashed("helper", Some("lead"))];
        let ids: Vec<_> = listed(&trash)
            .iter()
            .map(|row| row.session_id.as_str())
            .collect();
        assert_eq!(ids, ["lead"]);
    }

    #[test]
    fn the_removal_day_reads_naturally() {
        let now = Local.with_ymd_and_hms(2026, 11, 14, 10, 0, 0).unwrap();
        let at = |y, m, d| {
            Local
                .with_ymd_and_hms(y, m, d, 9, 0, 0)
                .unwrap()
                .timestamp_millis()
        };
        assert_eq!(
            removal_label(at(2026, 11, 14), now),
            "Removed for good today"
        );
        assert_eq!(
            removal_label(at(2026, 11, 15), now),
            "Removed for good tomorrow"
        );
        assert_eq!(
            removal_label(at(2026, 12, 14), now),
            "Removed for good on Dec 14"
        );
        assert_eq!(
            removal_label(at(2027, 1, 3), now),
            "Removed for good on Jan 3, 2027"
        );
    }

    fn page(
        cx: &mut gpui::TestAppContext,
    ) -> (
        tempfile::TempDir,
        gpui::WindowHandle<RecentlyDeletedPage>,
        tokio::runtime::Runtime,
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        use gpui::AppContext;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.sidebar_preferences.trash = vec![trashed("a", None), trashed("b", None)];
                state.set_test_engine(engine);
                state
            });
            RecentlyDeletedPage::new(state, cx)
        });
        (dir, window, runtime, requests, replies)
    }

    /// The next Mutate the page sent, answered `ok` (or `err`).
    fn answer(
        cx: &mut gpui::TestAppContext,
        runtime: &tokio::runtime::Runtime,
        requests: &mut tokio::sync::mpsc::Receiver<String>,
        replies: &tokio::sync::mpsc::Sender<String>,
        fail: bool,
    ) -> serde_json::Value {
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&requests.try_recv().expect("a request")).unwrap();
        assert_eq!(request["method"], methods::MUTATE);
        let reply = if fail {
            serde_json::json!({"id": request["id"], "err": "rejected"})
        } else {
            serde_json::json!({"id": request["id"], "ok": {"ok": true}})
        };
        runtime.block_on(async {
            replies.send(reply.to_string()).await.unwrap();
            while replies.capacity() < replies.max_capacity() {
                tokio::task::yield_now().await;
            }
        });
        cx.run_until_parked();
        request["params"].clone()
    }

    #[gpui::test]
    fn restore_delete_now_and_empty_send_their_ops(cx: &mut gpui::TestAppContext) {
        let (_dir, window, runtime, mut requests, replies) = page(cx);
        let _guard = runtime.enter();
        window
            .update(cx, |page, _, cx| page.restore("a".into(), cx))
            .unwrap();
        assert_eq!(
            answer(cx, &runtime, &mut requests, &replies, false),
            serde_json::json!({ "op": "restoreChat", "chatId": "a" })
        );

        // Delete now asks first; Escape takes the question back.
        window
            .update(cx, |page, _, cx| {
                page.fixture_confirm(Some("b".into()), cx);
                assert!(page.dismiss_on_escape(cx));
                assert!(page.confirm.is_none());
                page.fixture_confirm(Some("b".into()), cx);
                page.confirmed(cx);
            })
            .unwrap();
        assert_eq!(
            answer(cx, &runtime, &mut requests, &replies, true),
            serde_json::json!({ "op": "purgeChat", "chatId": "b" })
        );
        window
            .update(cx, |page, _, cx| {
                let notice = page
                    .error
                    .clone()
                    .or_else(|| crate::toast::messages(cx).last().cloned());
                assert!(
                    notice
                        .as_deref()
                        .is_some_and(|n| n.starts_with("Couldn\u{2019}t delete the session")),
                    "{notice:?}"
                );
                page.fixture_confirm(None, cx);
                assert_eq!(page.confirm, Some(Confirm::All(2)));
                page.confirmed(cx);
            })
            .unwrap();
        assert_eq!(
            answer(cx, &runtime, &mut requests, &replies, false),
            serde_json::json!({ "op": "purgeChat" })
        );
    }
}
