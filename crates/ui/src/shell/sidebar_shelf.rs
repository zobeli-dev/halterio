//! Working, Snoozed and Settled disclosures docked under the session list.

use super::spaces::{
    ActiveChatRow, SETTLED_BODY_MAX_HEIGHT, SETTLED_HEADER_HEIGHT, SIDEBAR_DISCLOSURE_BODY_INSET,
    sidebar_separator,
};
use super::*;

/// One row on a shelf.
pub(super) struct ShelfRow {
    /// What the row's corner says while its status doesn't.
    pub corner: SharedString,
    pub status: halterio_proto::ChatIndicator,
    pub jump_label: Option<SharedString>,
    pub row: ActiveChatRow,
}

/// Keep the headers and bodies as siblings. Only the bodies should shrink
/// when several shelves are open, and each keeps its own scroll position.
pub(super) type DockedShelf = [AnyElement; 2];

/// On short windows even the first rows may not fit. Let the whole dock
/// scroll above the footer and hint at any shelves hidden beyond its edges.
pub(super) fn dock(
    shelves: [Option<DockedShelf>; 3],
    scroll: &gpui::ScrollHandle,
) -> impl IntoElement {
    let body = div()
        .id("sidebar-shelves")
        .debug_selector(|| "sidebar-shelves".into())
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .flex()
        .flex_col()
        .children(shelves.into_iter().flatten().flatten());
    crate::edge_fade::edge_faded(16.0, true, true, body).fade_overflow_y(scroll)
}

pub(super) fn docked_shelf(
    key: &'static str,
    header: impl IntoElement,
    body: AnyElement,
    first_row_height: Option<f32>,
) -> DockedShelf {
    let id = format!("{key}-sessions");
    // Let each open shelf show at least one complete row, including its
    // branch or pull request. Settled and compact rows take less room.
    let min_height = first_row_height.map_or(0.0, |height| SIDEBAR_DISCLOSURE_BODY_INSET + height);
    [
        div()
            .flex_none()
            .px(px(Theme::SPACE_SM))
            .child(header)
            .into_any_element(),
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .min_h(px(min_height))
            .max_h(px(SETTLED_BODY_MAX_HEIGHT))
            .px(px(Theme::SPACE_SM))
            .overflow_y_scroll()
            .child(body)
            .into_any_element(),
    ]
}

impl Shell {
    #[cfg(feature = "project-palette-fixture")]
    pub fn fixture_scroll_shelves(&mut self, cx: &mut Context<Self>) {
        self.sidebar_shelves_scroll.scroll_to_bottom();
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_sidebar_shelf(
        &mut self,
        key: &'static str,
        label: &'static str,
        open: bool,
        set_open: fn(&mut Shell, bool),
        rows: Vec<ShelfRow>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> DockedShelf {
        let total = rows.len();
        let row_height = |shelf: &ShelfRow| {
            self.sidebar_session_row_height(
                shelf.row.branch.as_deref(),
                shelf.row.change_request.is_some(),
            )
        };
        let first = rows.first().filter(|_| open).map(&row_height);
        let body_height = SIDEBAR_DISCLOSURE_BODY_INSET
            + rows.iter().map(row_height).sum::<f32>()
            + total.saturating_sub(1) as f32 * SIDEBAR_LIST_GAP;
        self.begin_queued_sidebar_reveal(key, open, body_height);
        let chevron = self.sidebar_disclosure_chevron(key, open, theme);
        let toggle = format!("{key}-toggle");
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .h(px(SETTLED_HEADER_HEIGHT))
            .px(px(Theme::SPACE_SM))
            .cursor_pointer()
            .text_size(crate::typography::ui_rems(13.0))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_faint)
                    .child(SharedString::from(total.to_string())),
            )
            .child(sidebar_separator(theme).flex_1())
            .child(chevron)
            .id(SharedString::from(toggle.clone()));
        let header =
            super::sidebar_a11y::disclosure_a11y(theme, header, format!("{label}, {total}"), open)
                .debug_selector(move || toggle)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.begin_sidebar_disclosure_motion(
                        key,
                        if open { body_height } else { 0.0 },
                        if open { 0.0 } else { body_height },
                    );
                    set_open(this, !open);
                    cx.notify();
                }));
        let selected = self.state.read(cx).selected_chat.clone();
        let mut list = div()
            .flex()
            .flex_col()
            .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
            .gap(px(SIDEBAR_LIST_GAP));
        for shelf in rows {
            let ShelfRow {
                corner,
                status,
                jump_label,
                row,
            } = shelf;
            let chat = row.chat;
            let is_selected = selected.as_deref() == Some(chat.id.as_str());
            let harness = self
                .settings
                .sidebar_show_harness
                .then(|| chat.config.as_ref().map(|c| c.harness))
                .flatten();
            list = list.child(
                self.render_chat_row(
                    chat.id.clone(),
                    transcript::single_line(
                        &chat.title.clone().unwrap_or_else(|| "New session".into()),
                    )
                    .into(),
                    corner,
                    row.folder.into(),
                    row.branch.map(SharedString::from),
                    row.change_request,
                    harness,
                    status,
                    is_selected,
                    false,
                    false,
                    None,
                    jump_label,
                    self.settings.sidebar_show_project_icon,
                    None,
                    theme,
                    cx,
                ),
            );
        }
        let body = self.render_sidebar_disclosure_body(
            key,
            open,
            body_height,
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(list)
                .into_any_element(),
        );
        docked_shelf(key, header, body, first)
    }
}
