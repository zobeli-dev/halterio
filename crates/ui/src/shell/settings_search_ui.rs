//! Search in Settings (IM18), the shell's half: the field above the Settings
//! sidebar's page list, the results that replace the list while there is a
//! query, and `/` to focus the field. Matching and the index are in
//! [`crate::settings_search`].

use super::*;
use crate::settings_search::{self as search, PageHits, Visibility};

/// Key contexts whose focus means the user is typing: `/` stays theirs.
const TYPING_CONTEXTS: [&str; 9] = [
    "Composer",
    "MessageComposer",
    "PaletteSearch",
    "Comment",
    "TranscriptFind",
    "Search",
    "Terminal",
    "Input",
    "Editor",
];

pub(super) struct SettingsSearch {
    input: Entity<ComposerInput>,
    hits: Vec<PageHits>,
    /// The highlighted result, an index into [`Self::rows`].
    active: usize,
    scroll: gpui::ScrollHandle,
    _events: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultRow {
    Page(SettingsSection),
    /// An index into [`search::entries`].
    Entry(usize),
}

impl SettingsSearch {
    /// Each group's page, then its rows: the list as drawn.
    fn rows(&self) -> Vec<ResultRow> {
        self.hits
            .iter()
            .flat_map(|hits| {
                std::iter::once(ResultRow::Page(hits.page))
                    .chain(hits.entries.iter().map(|ix| ResultRow::Entry(*ix)))
            })
            .collect()
    }
}

/// Where the highlight starts: the best group's first row, unless the
/// page's own name matched (then Enter opens the page).
fn first_active(hits: &[PageHits]) -> usize {
    match hits.first() {
        Some(first) if !first.page_matched && !first.entries.is_empty() => 1,
        _ => 0,
    }
}

impl Shell {
    fn settings_search_visibility(&self, cx: &App) -> Visibility {
        Visibility::here(self.state.read(cx).cloud_settings_offered())
    }

    fn ensure_settings_search(&mut self, cx: &mut Context<Self>) -> &mut SettingsSearch {
        if self.settings_search.is_none() {
            let input = cx.new(|cx| {
                ComposerInput::with_context("Search settings", "PaletteSearch", cx)
                    .with_accessibility_role(gpui::Role::SearchInput)
            });
            let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
                if matches!(event, ComposerInputEvent::Edited) {
                    this.refresh_settings_search(cx);
                }
            });
            self.settings_search = Some(SettingsSearch {
                input,
                hits: Vec::new(),
                active: 0,
                scroll: gpui::ScrollHandle::new(),
                _events: events,
            });
        }
        self.settings_search.as_mut().unwrap()
    }

    fn refresh_settings_search(&mut self, cx: &mut Context<Self>) {
        let visibility = self.settings_search_visibility(cx);
        if let Some(state) = self.settings_search.as_mut() {
            let query = state.input.read(cx).text().to_owned();
            state.hits = search::search(&query, visibility);
            state.active = first_active(&state.hits);
            state.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Whether the sidebar shows results instead of the page list.
    pub(super) fn settings_search_has_query(&self, cx: &App) -> bool {
        self.settings_search
            .as_ref()
            .is_some_and(|state| !state.input.read(cx).text().trim().is_empty())
    }

    /// `/` from anywhere in Settings except a text field: focus the search.
    pub(super) fn settings_search_slash(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let slash = keystroke.key == "/" || keystroke.key_char.as_deref() == Some("/");
        if !slash || modifiers.platform || modifiers.control || modifiers.alt {
            return false;
        }
        let typing = window
            .context_stack()
            .iter()
            .any(|context| TYPING_CONTEXTS.iter().any(|name| context.contains(name)));
        if typing {
            return false;
        }
        let input = self.ensure_settings_search(cx).input.clone();
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
        true
    }

    fn open_settings_result(&mut self, row: ResultRow, cx: &mut Context<Self>) {
        match row {
            ResultRow::Page(page) => {
                search::jump::cancel();
                self.open_settings(page, cx);
            }
            ResultRow::Entry(ix) => self.open_setting_entry(ix, cx),
        }
    }

    /// Open the page of setting `ix` (of [`search::entries`]) at its row.
    pub(super) fn open_setting_entry(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(entry) = search::entries().get(ix).copied() else {
            return;
        };
        self.open_settings(entry.page, cx);
        search::jump::start(entry.page, entry.title);
        cx.notify();
    }

    fn move_settings_search(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(state) = self.settings_search.as_mut() else {
            return;
        };
        let count = state.rows().len();
        if count == 0 {
            return;
        }
        state.active = if down {
            (state.active + 1) % count
        } else {
            (state.active + count - 1) % count
        };
        // Each row is a direct child of the scrolled list.
        state.scroll.scroll_to_item(state.active);
        cx.notify();
    }

    /// The search field, under Back.
    pub(super) fn render_settings_search_field(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.ensure_settings_search(cx).input.clone();
        let focused = input.focus_handle(cx).is_focused(window);
        let empty = input.read(cx).text().is_empty();
        div()
            .flex_none()
            .px(px(Theme::SPACE_SM))
            .pt(px(Theme::SPACE_SM))
            .child(
                div()
                    .id("settings-search")
                    .h(px(32.0))
                    .px(px(Theme::SPACE_SM))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.wash(if focused { 0.07 } else { 0.045 }))
                    .border_1()
                    .border_color(if focused {
                        theme.accent.opacity(0.6)
                    } else {
                        crate::theme::wash(0.0)
                    })
                    .text_size(crate::typography::ui_rems(13.0))
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let input = this.ensure_settings_search(cx).input.clone();
                        window.focus(&input.focus_handle(cx), cx);
                    }))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                let Some(state) = this.settings_search.as_ref() else {
                                    return;
                                };
                                let input = state.input.clone();
                                if input.read(cx).text().is_empty() {
                                    // Second Escape: leave the field (a third
                                    // closes Settings, as before).
                                    window.focus(&this.settings_focus, cx);
                                } else {
                                    input.update(cx, |input, cx| input.set_text("", cx));
                                    this.refresh_settings_search(cx);
                                }
                            }
                            "up" | "down" => {
                                this.move_settings_search(event.keystroke.key == "down", cx)
                            }
                            "enter" => {
                                let row = this
                                    .settings_search
                                    .as_ref()
                                    .and_then(|state| state.rows().get(state.active).copied());
                                if let Some(row) = row {
                                    this.open_settings_result(row, cx);
                                }
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        icon(icons::PALETTE_SEARCH)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().min_w_0().child(input))
                    .when(empty && !focused, |el| {
                        el.child(popover::kbd_hint(theme, "/"))
                    })
                    .when(!empty, |el| {
                        el.child(
                            div()
                                .id("settings-search-clear")
                                .flex_none()
                                .role(gpui::Role::Button)
                                .aria_label("Clear settings search")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(state) = this.settings_search.as_ref() {
                                        let input = state.input.clone();
                                        input.update(cx, |input, cx| input.set_text("", cx));
                                    }
                                    this.refresh_settings_search(cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    icon(icons::CLOSE)
                                        .size(px(14.0))
                                        .text_color(theme.text_muted),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The results, grouped by page, in place of the page list.
    pub(super) fn render_settings_search_results(
        &mut self,
        section: SettingsSection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self.settings_search.as_ref() else {
            return Empty.into_any_element();
        };
        let rows = state.rows();
        let active = state.active.min(rows.len().saturating_sub(1));
        let scroll = state.scroll.clone();
        let mut list = div()
            .id("settings-search-results")
            .role(gpui::Role::List)
            .aria_label("Settings search results")
            .size_full()
            .overflow_y_scroll()
            .px(px(Theme::SPACE_SM))
            .pt(px(Theme::SPACE_MD))
            .pb(px(Theme::SPACE_SM))
            .flex()
            .flex_col()
            .gap(px(2.0));
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(Theme::SPACE_SM))
                    .py(px(6.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child("No settings match"),
            );
        }
        for (ix, row) in rows.into_iter().enumerate() {
            let highlighted = ix == active;
            let element = match row {
                ResultRow::Page(page) => {
                    let key = format!("settings-search-page-{}", page.label());
                    let hover_key = format!("{key}-hover");
                    settings::widgets::section_tab(
                        theme,
                        highlighted,
                        if highlighted { 1.0 } else { 0.0 },
                        key,
                        hover_key,
                    )
                    .when(ix > 0, |el| el.mt(px(Theme::SPACE_SM)))
                    .role(gpui::Role::ListItem)
                    .aria_label(page.label())
                    .when(page == section, |el| {
                        el.font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_settings_result(ResultRow::Page(page), cx)
                    }))
                    .child(
                        icon(page.icon())
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(SharedString::from(page.label()))
                    .into_any_element()
                }
                ResultRow::Entry(entry_ix) => {
                    let entry = search::entries()[entry_ix];
                    div()
                        .id(("settings-search-entry", entry_ix))
                        .role(gpui::Role::ListItem)
                        .aria_label(entry.title)
                        .pl(px(32.0))
                        .pr(px(Theme::SPACE_SM))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .when(highlighted, |el| el.bg(crate::theme::glass_selected_bg()))
                        .when(!highlighted, |el| el.hover(|s| s.bg(theme.glass_hover())))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_settings_result(ResultRow::Entry(entry_ix), cx)
                        }))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(13.0))
                                .line_height(crate::typography::ui_rems(17.0))
                                .text_color(theme.text)
                                .truncate()
                                .child(entry.title),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(12.0))
                                .line_height(crate::typography::ui_rems(16.0))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(entry.description),
                        )
                        .into_any_element()
                }
            };
            list = list.child(element);
        }
        crate::edge_fade::edge_faded(16.0, true, true, list.track_scroll(&scroll))
            .fade_overflow_y(&scroll)
            .into_any_element()
    }
}

/// Fixture hooks (`examples/settings-search-fixture.rs`).
impl Shell {
    /// Type `query` into the Settings search field (the results follow on
    /// the input's edit event).
    #[doc(hidden)]
    pub fn fixture_settings_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.ensure_settings_search(cx).input.clone();
        input.update(cx, |input, cx| input.set_text(query, cx));
        window.focus(&input.focus_handle(cx), cx);
        self.refresh_settings_search(cx);
    }

    /// Open the highlighted result, as Enter does, and keep its highlight.
    #[doc(hidden)]
    pub fn fixture_open_settings_result(&mut self, cx: &mut Context<Self>) {
        let row = self
            .settings_search
            .as_ref()
            .and_then(|state| state.rows().get(state.active).copied());
        if let Some(row) = row {
            self.open_settings_result(row, cx);
            search::jump::hold();
        }
    }

    /// Highlight the next result, as ↓ does.
    #[doc(hidden)]
    pub fn fixture_settings_search_down(&mut self, cx: &mut Context<Self>) {
        self.move_settings_search(true, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn shell(cx: &mut TestAppContext) -> (gpui::WindowHandle<Shell>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::composer::init(cx, Default::default());
        });
        let data_dir = dir.path().to_path_buf();
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(
                state,
                EngineBootConfig {
                    data_dir,
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            );
            // Past the boot gate, as a connected app.
            shell.debug_gate = Some(GatePhase::Ready);
            shell
        });
        (window, dir)
    }

    fn draw(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
    }

    fn query(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) -> String {
        window
            .update(cx, |shell, _, cx| {
                shell
                    .settings_search
                    .as_ref()
                    .map(|state| state.input.read(cx).text().to_owned())
                    .unwrap_or_default()
            })
            .unwrap()
    }

    fn search_focused(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
        window
            .update(cx, |shell, window, cx| {
                shell
                    .settings_search
                    .as_ref()
                    .is_some_and(|state| state.input.focus_handle(cx).is_focused(window))
            })
            .unwrap()
    }

    #[gpui::test]
    fn slash_focuses_enter_jumps_and_escape_clears_then_leaves(cx: &mut TestAppContext) {
        let (window, _dir) = shell(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.open_settings(SettingsSection::Notifications, cx)
            })
            .unwrap();
        draw(window, cx);
        assert!(!search_focused(window, cx));

        cx.simulate_keystrokes(window.into(), "/");
        draw(window, cx);
        assert!(search_focused(window, cx), "/ focuses the search");
        assert_eq!(query(window, cx), "", "the / isn't typed");

        cx.simulate_keystrokes(window.into(), "w r a p");
        draw(window, cx);
        assert_eq!(query(window, cx), "wrap");
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.settings_search_has_query(cx));
                let state = shell.settings_search.as_ref().unwrap();
                assert_eq!(state.hits[0].page, SettingsSection::Files);
                // The best row is highlighted, not its page.
                assert_eq!(
                    state.rows()[state.active],
                    ResultRow::Entry(state.hits[0].entries[0])
                );
            })
            .unwrap();
        // In the field, / is text.
        cx.simulate_keystrokes(window.into(), "/");
        assert_eq!(query(window, cx), "wrap/");
        cx.simulate_keystrokes(window.into(), "backspace");
        draw(window, cx);

        cx.simulate_keystrokes(window.into(), "enter");
        draw(window, cx);
        window
            .update(cx, |shell, _, _| {
                assert_eq!(shell.route, Route::Settings(SettingsSection::Files));
            })
            .unwrap();
        assert_eq!(
            search::jump::current(),
            Some((SettingsSection::Files, "Word wrap"))
        );
        assert!(
            search_focused(window, cx),
            "the results stay for another pick"
        );

        cx.simulate_keystrokes(window.into(), "escape");
        draw(window, cx);
        assert_eq!(query(window, cx), "", "Escape clears");
        assert!(search_focused(window, cx));
        cx.simulate_keystrokes(window.into(), "escape");
        draw(window, cx);
        assert!(!search_focused(window, cx), "then leaves the field");
        window
            .update(cx, |shell, _, _| {
                assert_eq!(shell.route, Route::Settings(SettingsSection::Files));
            })
            .unwrap();
        search::jump::cancel();
    }

    #[test]
    fn the_highlight_starts_on_the_best_row_unless_the_page_name_matched() {
        let row = |query| first_active(&search::search(query, Visibility::here(true)));
        assert_eq!(row("word wrap"), 1);
        assert_eq!(row("about"), 0);
        assert_eq!(row(""), 0);
    }
}
