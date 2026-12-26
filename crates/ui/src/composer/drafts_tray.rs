//! Saved drafts above the composer: a tab with their count that opens into a
//! tray of rows (`docs/design/inbox.md`, T8). A row brings its draft back, and its
//! close button deletes it. The list is device-wide, like the store behind it, so
//! every composer shows the same drafts.
//!
//! The tray floats instead of taking layout room, because it sits over a
//! session's transcript as well as above a centered new-session composer.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use gpui::{AnyElement, Image, ImageFormat, img};

use super::draft_store::{DraftSummary, store};
use super::*;
use crate::icons::{self, icon};
use crate::queue::{
    PANEL_PAD_TOP, PANEL_PAD_X, PANEL_RADIUS, QUEUE_ICON_SIZE, QUEUE_TEXT_SIZE, ROW_CONTROL_RADIUS,
    ROW_CONTROL_SIZE, ROW_HEIGHT, ROW_PAD_X, ROW_RADIUS,
};

/// How far the closed tab sits in from the end of the tray it opens into.
const TAB_INSET: f32 = 8.0;
const TAB_PAD_X: f32 = 12.0;
const TAB_ROW_HEIGHT: f32 = 26.0;
const THUMBNAIL_SIZE: f32 = 18.0;
const THUMBNAILS_PER_ROW: usize = 3;

pub(crate) struct DraftThumbnail {
    image: Option<Arc<Image>>,
    // Dropping the entry stops a read still under way.
    _task: Task<()>,
}

/// "just now", "5m ago".
fn draft_age(saved_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match crate::pull_requests::compact_relative_time(saved_at, now).as_str() {
        "now" => "just now".to_owned(),
        age => age.to_owned(),
    }
}

fn load_thumbnail(path: &Path) -> Option<Arc<Image>> {
    let bytes = std::fs::read(path).ok()?;
    attachments::queue_thumbnail_image(&Image::from_bytes(ImageFormat::Png, bytes))
}

/// The glass a menu uses: the tray floats over the transcript, so what it covers
/// must not read through it.
fn tray_glass(theme: &Theme, content: gpui::Div) -> impl IntoElement {
    crate::frost::frosted(
        PANEL_RADIUS,
        crate::frost::MENU_BLUR,
        content
            .occlude()
            .rounded_t(px(PANEL_RADIUS))
            .bg(crate::popover::surface_bg(theme))
            .border_1()
            .border_color(theme.border)
            .when(!theme.is_frost(), |el| el.shadow_lg()),
    )
}

impl Composer {
    pub(super) fn close_drafts_tray(&mut self, cx: &mut Context<Self>) {
        self.drafts_open = false;
        cx.notify();
    }

    /// Keep what the open rows show, and free the rest.
    fn prepare_draft_thumbnails(
        &mut self,
        drafts: &[DraftSummary],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wanted: Vec<PathBuf> = store(cx)
            .filter(|_| self.drafts_open)
            .map(|store| {
                let store = store.read(cx);
                drafts
                    .iter()
                    .flat_map(|draft| store.image_files(draft, THUMBNAILS_PER_ROW))
                    .collect()
            })
            .unwrap_or_default();
        self.draft_thumbnails.retain(|path, thumbnail| {
            let keep = wanted.contains(path);
            if !keep && let Some(image) = thumbnail.image.take() {
                gpui::ImageSource::Image(image).evict(Some(window), cx);
            }
            keep
        });
        for path in wanted {
            if self.draft_thumbnails.contains_key(&path) {
                continue;
            }
            let file = path.clone();
            let key = path.clone();
            let task = cx.spawn(async move |this, cx| {
                let image = cx
                    .background_spawn(async move { load_thumbnail(&file) })
                    .await;
                this.update(cx, |composer, cx| {
                    if let Some(thumbnail) = composer.draft_thumbnails.get_mut(&key) {
                        thumbnail.image = image;
                        cx.notify();
                    }
                })
                .ok();
            });
            self.draft_thumbnails.insert(
                path,
                DraftThumbnail {
                    image: None,
                    _task: task,
                },
            );
        }
    }

    /// The tab or the open tray, or `None` with no drafts. `chips_over_pill`: a
    /// new session keeps its project and device chips at the pill's right end, so
    /// the closed tab takes the free left end, and the open tray covers them.
    pub(super) fn render_drafts_tray(
        &mut self,
        chips_over_pill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.draft_events.is_none()
            && let Some(store) = store(cx)
        {
            self.draft_events = Some(cx.observe(&store, |_, _, cx| cx.notify()));
        }
        let drafts = saved_drafts(cx);
        // Deleting the last row leaves nothing to come back to; the toast's Undo
        // brings the tab back, closed.
        self.drafts_open &= !drafts.is_empty();
        self.prepare_draft_thumbnails(&drafts, window, cx);
        if drafts.is_empty() {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let content = if self.drafts_open {
            self.render_open_drafts(&drafts, &theme, window, cx)
        } else {
            self.render_drafts_tab(drafts.len(), chips_over_pill, &theme, cx)
        };
        // A zero-height anchor at the top of the stack: the column gap is taken
        // back, and whatever comes next paints over the overlap.
        Some(
            div()
                .relative()
                .h_0()
                .mb(px(-Theme::SPACE_SM))
                .child(
                    div()
                        .absolute()
                        .left(px(QUEUE_SIDE_INSET))
                        .right(px(QUEUE_SIDE_INSET))
                        .bottom(px(-QUEUE_COMPOSER_OVERLAP))
                        .child(content),
                )
                .into_any_element(),
        )
    }

    fn render_drafts_tab(
        &self,
        count: usize,
        at_start: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label_color = theme.text_muted;
        let tab = div()
            .id("composer-drafts-tab")
            .debug_selector(|| "composer-drafts-tab".into())
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("Saved drafts: {count}. Open.")))
            .tab_index(0)
            .cursor_pointer()
            .pt(px(PANEL_PAD_TOP))
            .pb(px(QUEUE_COMPOSER_OVERLAP))
            .px(px(TAB_PAD_X))
            .text_color(label_color)
            .hover(|style| style.text_color(theme.text))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.drafts_open = true;
                this.focus_pending = true;
                cx.notify();
            }))
            .child(
                div()
                    .h(px(TAB_ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(QUEUE_TEXT_SIZE))
                    .child(
                        icon(icons::AUTOMATION_BOOKMARK)
                            .size(px(QUEUE_ICON_SIZE))
                            .text_color(label_color),
                    )
                    .child("Drafts")
                    .child(div().pl(px(8.0)).child(count.to_string())),
            );
        div()
            .flex()
            .when(at_start, |el| el.justify_start().pl(px(TAB_INSET)))
            .when(!at_start, |el| el.justify_end().pr(px(TAB_INSET)))
            .child(tray_glass(theme, div().child(tab)))
            .into_any_element()
    }

    fn render_open_drafts(
        &self,
        drafts: &[DraftSummary],
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = Utc::now();
        let header = div()
            .id("composer-drafts-close")
            .debug_selector(|| "composer-drafts-close".into())
            .role(gpui::Role::Button)
            .aria_label("Close saved drafts")
            .tab_index(0)
            .cursor_pointer()
            .h(px(ROW_HEIGHT))
            .px(px(ROW_PAD_X))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .text_size(px(QUEUE_TEXT_SIZE))
            .text_color(theme.text_muted)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.close_drafts_tray(cx)))
            .child(
                icon(icons::AUTOMATION_BOOKMARK)
                    .size(px(QUEUE_ICON_SIZE))
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().child("Drafts"))
            .child(drafts.len().to_string())
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(QUEUE_ICON_SIZE))
                    .text_color(theme.text_muted),
            );
        let rows = div()
            .id("composer-drafts-list")
            .debug_selector(|| "composer-drafts-list".into())
            .max_h(window.viewport_size().height * 0.3)
            .overflow_y_scroll()
            .track_scroll(&self.drafts_scroll)
            .flex()
            .flex_col()
            .children(
                drafts
                    .iter()
                    .map(|draft| self.render_draft_row(draft, now, theme, cx)),
            );
        div()
            .debug_selector(|| "composer-drafts-tray".into())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_drafts_tray(cx)))
            .child(tray_glass(
                theme,
                div()
                    .flex()
                    .flex_col()
                    .px(px(PANEL_PAD_X))
                    .pt(px(PANEL_PAD_TOP))
                    .pb(px(QUEUE_COMPOSER_OVERLAP + PANEL_PAD_TOP))
                    .child(header)
                    .child(rows),
            ))
            .into_any_element()
    }

    fn render_draft_row(
        &self,
        draft: &DraftSummary,
        now: DateTime<Utc>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = draft.id.clone();
        let title = draft.title();
        let selector: SharedString = format!("composer-draft-{id}").into();
        let thumbnails: Vec<Arc<Image>> = store(cx)
            .map(|store| store.read(cx).image_files(draft, THUMBNAILS_PER_ROW))
            .unwrap_or_default()
            .iter()
            .filter_map(|path| self.draft_thumbnails.get(path)?.image.clone())
            .collect();
        let delete_id = id.clone();
        let delete = div()
            .id(SharedString::from(format!("{selector}-delete")))
            .debug_selector({
                let selector = format!("{selector}-delete");
                move || selector.clone()
            })
            .role(gpui::Role::Button)
            .aria_label("Delete draft")
            .tab_index(0)
            .size(px(ROW_CONTROL_SIZE))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(ROW_CONTROL_RADIUS))
            .cursor_pointer()
            .opacity(0.72)
            .hover(|style| style.opacity(1.0).bg(crate::theme::ink(0.07)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                delete_draft(&delete_id, cx);
            }))
            .child(
                icon(icons::QUEUE_CLOSE)
                    .size(px(QUEUE_ICON_SIZE))
                    .text_color(theme.text_muted),
            );
        div()
            .id(selector.clone())
            .debug_selector({
                let selector = selector.to_string();
                move || selector.clone()
            })
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("Apply draft: {title}")))
            .tab_index(0)
            .h(px(ROW_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(ROW_PAD_X))
            .pr(px(PANEL_PAD_X))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.04)))
            .text_size(px(QUEUE_TEXT_SIZE))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.drafts_open = false;
                this.apply_draft(&id, cx);
            }))
            .child(
                icon(icons::DOCUMENT)
                    .size(px(QUEUE_ICON_SIZE))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text.opacity(0.9))
                    .child(title),
            )
            .children(thumbnails.into_iter().map(|image| {
                img(image)
                    .size(px(THUMBNAIL_SIZE))
                    .flex_none()
                    .rounded(px(4.0))
                    .object_fit(gpui::ObjectFit::Cover)
            }))
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(draft_age(draft.saved_at, now)),
            )
            .child(delete)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_draft_reads_just_now() {
        let now = Utc::now();
        assert_eq!(draft_age(now, now), "just now");
        assert_eq!(draft_age(now - chrono::Duration::minutes(5), now), "5m ago");
    }
}
