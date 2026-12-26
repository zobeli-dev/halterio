//! Settings → About → Release notes: every release up to this build,
//! newest first, one row each. A row opens to its changelog section; the
//! newest is open to begin with. Only open sections are laid out, so a long
//! history costs what is open, not all of it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::changelog::{self, Release, Version};
use crate::markdown::render::RenderCache;
use crate::settings::widgets;
use crate::theme::Theme;

pub struct ReleaseNotes {
    releases: Vec<&'static Release>,
    open: Vec<bool>,
    /// Parsed on first open.
    trees: HashMap<usize, crate::markdown::BlockTree>,
    cache: Rc<RefCell<RenderCache>>,
    /// The page that scrolls, to bring a release opened from the dialog
    /// into view.
    page_scroll: Option<ScrollHandle>,
    /// A release to scroll to on the next paint.
    scroll_to: Option<(usize, Rc<Cell<bool>>)>,
}

impl ReleaseNotes {
    pub fn new(page_scroll: Option<ScrollHandle>) -> Self {
        Self::with_releases(
            changelog::history(changelog::bundled(), &Version::running()),
            page_scroll,
        )
    }

    pub fn with_releases(
        releases: Vec<&'static Release>,
        page_scroll: Option<ScrollHandle>,
    ) -> Self {
        let mut open = vec![false; releases.len()];
        if let Some(first) = open.first_mut() {
            *first = true;
        }
        Self {
            releases,
            open,
            trees: HashMap::new(),
            cache: Rc::default(),
            page_scroll,
            scroll_to: None,
        }
    }

    /// Open `version`'s section and scroll the page to it.
    pub fn open_at(&mut self, version: &Version) {
        let Some(ix) = self.releases.iter().position(|r| &r.version == version) else {
            return;
        };
        self.open[ix] = true;
        self.scroll_to = Some((ix, Rc::new(Cell::new(true))));
    }

    /// Open every section (fixtures measure the worst case).
    pub fn open_all(&mut self) {
        self.open.fill(true);
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(open) = self.open.get_mut(ix) {
            *open = !*open;
            cx.notify();
        }
    }

    fn tree(&mut self, ix: usize) -> &crate::markdown::BlockTree {
        let release = self.releases[ix];
        self.trees
            .entry(ix)
            .or_insert_with(|| crate::markdown::parse_full(&release.body))
    }
}

impl Render for ReleaseNotes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(version) = super::take_focus(cx) {
            self.open_at(&version);
        }
        let theme = Theme::of(cx).for_settings_surface();
        let running = Version::running();
        let mut card = widgets::section_card(&theme).mt_0();
        if self.releases.is_empty() {
            return card
                .child(widgets::card_row(&theme, true).child(widgets::meta_line(
                    &theme,
                    vec![div().child("No release notes in this build.").into_any_element()],
                )))
                .into_any_element();
        }
        for ix in 0..self.releases.len() {
            let release = self.releases[ix];
            let open = self.open[ix];
            let label = widgets::halterio_version(&release.version.to_string());
            let mut tags: Vec<AnyElement> = Vec::new();
            if release.version == running {
                tags.push(widgets::badge(&theme, "This version").into_any_element());
            }
            if let Some(note) = &release.note {
                let note = note.trim_matches(|c| c == '(' || c == ')');
                tags.push(widgets::badge(&theme, sentence_case(note)).into_any_element());
            }
            let header = div()
                .id(("release-notes-row", ix))
                .debug_selector(move || format!("release-notes-{ix}"))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!(
                    "{} release notes, {}",
                    label,
                    if open { "shown" } else { "hidden" }
                )))
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(theme.accent))
                .cursor_pointer()
                .px(px(16.0))
                .py(px(12.0))
                .min_h(px(48.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    crate::icons::icon(if open {
                        crate::icons::ALT_ARROW_DOWN
                    } else {
                        crate::icons::ALT_ARROW_RIGHT
                    })
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
                )
                .child(div().flex_1().child(widgets::row_title(&theme, label)))
                .children(tags)
                .on_click(cx.listener(move |notes, _, _, cx| notes.toggle(ix, cx)))
                .on_key_down(
                    cx.listener(move |notes, event: &gpui::KeyDownEvent, _, cx| {
                        if !event.is_held
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                            notes.toggle(ix, cx);
                        }
                    }),
                );
            let marker = self
                .scroll_to
                .as_ref()
                .filter(|(target, _)| *target == ix)
                .and_then(|(_, pending)| {
                    let scroll = self.page_scroll.clone()?;
                    Some(scroll_marker(scroll, pending.clone()))
                });
            let mut row = div()
                .relative()
                .flex()
                .flex_col()
                .when(ix > 0, |el| {
                    el.child(
                        div()
                            .mx(px(16.0))
                            .h(px(1.0))
                            .bg(widgets::row_divider(&theme)),
                    )
                })
                .children(marker)
                .child(header);
            if open {
                let cache = self.cache.clone();
                let key = format!("release-notes-{}", release.version);
                let body = super::render_markdown(self.tree(ix), &key, &cache, &theme, window);
                row = row.child(div().pl(px(40.0)).pr(px(20.0)).pb(px(16.0)).child(body));
            }
            card = card.child(row);
        }
        card.into_any_element()
    }
}

/// "not released" → "Not released".
fn sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A zero-size mark at the top of a release: on its first prepaint it
/// scrolls the page so the release sits at the top of the view.
fn scroll_marker(scroll: ScrollHandle, pending: Rc<Cell<bool>>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            if !pending.replace(false) {
                return;
            }
            let viewport = scroll.bounds();
            let offset = scroll.offset();
            let max = scroll.max_offset();
            // Room above for the section's label when it's the first release.
            let target = offset.y - (bounds.top() - viewport.top()) + px(44.0);
            let target = target.min(px(0.0)).max(-max.y);
            if target != offset.y {
                scroll.set_offset(gpui::point(offset.x, target));
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .w(px(0.0))
    .h(px(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_release_starts_open_and_the_dialog_opens_another() {
        let mut notes = ReleaseNotes::new(None);
        assert!(!notes.releases.is_empty());
        assert!(notes.releases[0].version <= Version::running());
        assert_eq!(notes.open.iter().filter(|open| **open).count(), 1);
        assert!(notes.open[0]);
        let older = notes.releases[1].version.clone();
        notes.open_at(&older);
        assert!(notes.open[1]);
        assert_eq!(notes.scroll_to.as_ref().map(|(ix, _)| *ix), Some(1));
        // A version not in the history changes nothing.
        notes.open_at(&Version::parse("99.0.0").unwrap());
        assert_eq!(notes.scroll_to.as_ref().map(|(ix, _)| *ix), Some(1));
    }

    #[test]
    fn sentence_case_capitalizes_the_note() {
        assert_eq!(sentence_case("not released"), "Not released");
    }
}
