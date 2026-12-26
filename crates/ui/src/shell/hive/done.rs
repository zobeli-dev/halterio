//! "Done" in a bug's Overview (H9, docs/design/hive.md §6): its settled crew
//! sessions, the newest first, each with the first line of the report it
//! left in the bug's `reports/` and its pull request. Five show, then
//! "Show more". A row opens the session beside the bug.
//!
//! Settled crew are archived chats whose parent is the bug: every device
//! has them already. Their reports come with the listing the Overview reads
//! for "Hive’s mind", so nothing more is asked of the host.

use super::*;
use halterio_proto::ChangeRequestState;
use halterio_proto::hive::HomeFiles;
use halterio_proto::hive_done::{DONE_SHOWN, report_for, report_line, report_pull_request};

/// One settled crew session as the block draws it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct DoneRow {
    pub chat_id: String,
    pub title: SharedString,
    /// The first line of its report; `None` when no report was kept.
    pub line: Option<String>,
    /// Its pull request: the URL and the chip's text ("#412 · merged").
    pub pull_request: Option<(String, SharedString)>,
    pub time_ago: SharedString,
    pub activity: DateTime<Utc>,
}

/// The chip's text for pull request `number` in `state`: an open one is
/// just its number.
fn chip(number: u64, state: Option<ChangeRequestState>) -> SharedString {
    match state {
        Some(ChangeRequestState::Merged) => format!("#{number} · merged"),
        Some(ChangeRequestState::Closed) => format!("#{number} · closed"),
        _ => format!("#{number}"),
    }
    .into()
}

/// `bug`'s settled crew, the newest first, with what `files` (its home's
/// listing, when read) says of each. Pure.
pub(super) fn done_rows(
    state: &AppState,
    bug: &str,
    files: Option<&HomeFiles>,
    now: DateTime<Utc>,
) -> Vec<DoneRow> {
    // H13: the crew a conversation of the bug started is the bug's crew too
    // (Crew lists it), and its report is kept in the bug's home; a settled
    // conversation's crew included, as nothing else lists it.
    let threads: HashSet<&str> = state
        .sidebar_preferences
        .hive_threads
        .iter()
        .filter(|thread| thread.bug_id == bug)
        .map(|thread| thread.session_id.as_str())
        .collect();
    let mut rows: Vec<DoneRow> = state
        .chats
        .iter()
        .filter(|chat| {
            chat.archived
                && chat
                    .parent_chat_id
                    .as_deref()
                    .is_some_and(|parent| parent == bug || threads.contains(parent))
        })
        .map(|chat| {
            let activity = chat.last_message_at.unwrap_or(chat.created_at);
            let report = files
                .and_then(|files| report_for(&files.files, &chat.id))
                .map(|file| file.preview.as_str());
            let pull_request = match state.change_request_for_chat(chat) {
                Some(pr) => Some((pr.url.clone(), chip(pr.number, Some(pr.state)))),
                None => report.and_then(report_pull_request).map(|(url, number)| {
                    let label = match number {
                        Some(number) => chip(number, None),
                        None => "Pull request".into(),
                    };
                    (url, label)
                }),
            };
            DoneRow {
                chat_id: chat.id.clone(),
                title: crate::shell::session_lanes::child_chat_title(chat).into(),
                line: report.and_then(report_line),
                pull_request,
                time_ago: halterio_proto::view::format_time_ago(activity, now).into(),
                activity,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.activity
            .cmp(&a.activity)
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
    rows
}

/// A row's second line: its report's line, else "No report kept" once the
/// home's listing was read (`listed`), else nothing: while the bug's
/// computer is asleep or away, or before the first read, no one knows.
pub(super) fn report_text(line: Option<&str>, listed: bool) -> Option<&str> {
    match line {
        Some(line) => Some(line),
        None => listed.then_some("No report kept"),
    }
}

impl Shell {
    /// The Done block, under Crew: nothing at all while nothing is settled.
    pub(super) fn render_overview_done(
        &mut self,
        chat_id: &str,
        files: Option<&HomeFiles>,
        now: DateTime<Utc>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = done_rows(self.state.read(cx), chat_id, files, now);
        if rows.is_empty() {
            return None;
        }
        let total = rows.len();
        let open = self.hive.overview.done_open.contains(chat_id);
        let shown = if open { total } else { total.min(DONE_SHOWN) };
        let mut block = div().flex().flex_col().child(
            div()
                .mt(px(20.0))
                .mb(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(crate::typography::ui_rems(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child("Done")
                .child(
                    div()
                        .text_color(theme.text_faint)
                        .child(SharedString::from(total.to_string())),
                ),
        );
        for row in rows.iter().take(shown) {
            block = block.child(self.render_done_row(row, files.is_some(), theme, cx));
        }
        if total > DONE_SHOWN {
            let label = if open {
                "Show fewer".to_owned()
            } else {
                format!("Show {} more", total - DONE_SHOWN)
            };
            let bug = chat_id.to_owned();
            block = block.child(
                div()
                    .id("hive-overview-done-more")
                    .debug_selector(|| "hive-overview-done-more".into())
                    .h(px(28.0))
                    .px(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|el| el.bg(crate::theme::ink(0.06)))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let done_open = &mut this.hive.overview.done_open;
                        if !done_open.remove(&bug) {
                            done_open.insert(bug.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        Some(block.into_any_element())
    }

    /// One settled crew session: the check, its title over its report's
    /// line, its pull request and when it last did something.
    fn render_done_row(
        &self,
        row: &DoneRow,
        listed: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (open_id, selector) = (row.chat_id.clone(), row.chat_id.clone());
        let hover = theme.glass_hover();
        let line = report_text(row.line.as_deref(), listed).map(|text| {
            let color = if row.line.is_some() {
                theme.text_muted
            } else {
                theme.text_faint
            };
            div()
                .text_color(color)
                .child(SharedString::from(text.to_owned()))
                .truncate()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(px(16.0))
        });
        let pull_request = row.pull_request.clone().map(|(url, label)| {
            let id = row.chat_id.clone();
            div()
                .id(SharedString::from(format!(
                    "hive-overview-done-pr-{}",
                    row.chat_id
                )))
                .debug_selector(move || format!("hive-overview-done-pr-{id}"))
                .flex_none()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|el| el.underline())
                .child(label)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
        });
        div()
            .id(SharedString::from(format!(
                "hive-overview-done-{}",
                row.chat_id
            )))
            .debug_selector(move || format!("hive-overview-done-{selector}"))
            .aria_label(SharedString::from(format!("Open {}", row.title)))
            .py(px(6.0))
            .px(px(8.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_start()
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |el| el.bg(hover))
            .child(
                div().flex_none().h(px(18.0)).flex().items_center().child(
                    icon(icons::CHECK)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text.opacity(0.9))
                            .child(row.title.clone()),
                    )
                    .children(line),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .children(pull_request)
                    .child(
                        div()
                            .text_color(theme.text_faint)
                            .child(row.time_ago.clone()),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_child_chat_tab(&open_id, cx);
            }))
            .into_any_element()
    }
}
