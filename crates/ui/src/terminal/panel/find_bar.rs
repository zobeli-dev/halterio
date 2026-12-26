//! Find in the terminal (IM19): a find bar over the terminal that searches
//! its whole scrollback ([`crate::terminal::search`]).
//!
//! Keys. Q7 left `mod-f` and `mod-g` to the shell inside the terminal: on
//! Linux and Windows `mod` is Ctrl, and Ctrl-F / Ctrl-G mean something to
//! readline and most TUIs. Cmd never reaches a shell, so on macOS Cmd-F opens
//! the bar and Cmd-G / Cmd-Shift-G step through matches. On Linux and Windows
//! the bar opens with Ctrl-Shift-F (what bb and most Linux terminals use);
//! Enter and Shift-Enter step while the bar has focus there. Escape closes it.
//!
//! Matches are washed like Find in chat's, the active one outlined. While
//! output streams with the bar open, the search re-runs at most every
//! [`REFRESH_MS`]; in between, the washes move with the scrollback by the
//! lines output pushed into history.

use std::time::Duration;

use gpui::{AnyElement, Focusable as _};

use super::*;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::terminal::overlay::Overlay;
use crate::terminal::search::{self, SearchResults};
use crate::transcript::find::{BAR_WIDTH, needle, step};

/// Longest wait between output arriving and the search catching up with it.
const REFRESH_MS: u64 = 150;
const BAR_HEIGHT: f32 = 40.0;

pub(super) struct TerminalFind {
    input: Entity<ComposerInput>,
    /// Folded needle of the current query.
    needle: String,
    results: SearchResults,
    active: Option<usize>,
    /// The session the bar was opened in: switching sessions closes it.
    session: String,
    /// The tab the results belong to; another tab re-runs the search.
    tab_key: Option<u64>,
    /// Scrollback size when the search ran, so washes can follow output
    /// that scrolled the grid before the next refresh.
    history_at_search: usize,
    refresh: Option<Task<()>>,
    _events: Subscription,
}

/// The key that opens the bar from the terminal.
pub(super) fn is_find_key(ks: &gpui::Keystroke) -> bool {
    let m = &ks.modifiers;
    if ks.key != "f" || m.alt {
        return false;
    }
    if cfg!(target_os = "macos") {
        m.platform && !m.control && !m.shift
    } else {
        m.control && m.shift && !m.platform
    }
}

/// Cmd-G / Cmd-Shift-G on macOS: `Some(forward)`. Elsewhere Ctrl-G stays
/// the shell's and stepping is Enter / Shift-Enter in the bar.
pub(super) fn step_key(ks: &gpui::Keystroke) -> Option<bool> {
    let m = &ks.modifiers;
    (cfg!(target_os = "macos") && ks.key == "g" && m.platform && !m.control && !m.alt)
        .then_some(!m.shift)
}

impl TerminalPanel {
    /// A tab that shows `bytes` as if a shell had printed them, with no
    /// engine behind it (fixtures).
    #[doc(hidden)]
    pub fn fixture_terminal(
        &mut self,
        chat: &str,
        title: &str,
        bytes: &[u8],
        cx: &mut Context<Self>,
    ) -> u64 {
        let key = self.reserve_tab_for_chat(chat.into(), title.to_string(), cx);
        if let Some(tab) = self.tab_mut(chat, key) {
            tab.emulator.feed(bytes);
        }
        key
    }

    pub fn find_is_open(&self) -> bool {
        self.find.is_some()
    }

    /// Open the bar, or select its query when it is open.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| {
                ComposerInput::with_context("Find in terminal", "PaletteSearch", cx)
                    .with_text_metrics(13.0, 18.0)
            });
            let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                if matches!(event, ComposerInputEvent::Edited) {
                    this.find_query_changed(cx);
                }
            });
            self.find = Some(TerminalFind {
                input,
                needle: String::new(),
                results: SearchResults::default(),
                active: None,
                session: self.selected_chat(cx),
                tab_key: None,
                history_at_search: 0,
                refresh: None,
                _events: events,
            });
        }
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let input = find.input.clone();
        input.update(cx, |input, cx| input.select_all_text(cx));
        let panel = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            if panel
                .read_with(cx, |this, _| this.find.is_some())
                .unwrap_or(false)
            {
                let focus = input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
        });
        cx.notify();
    }

    /// Close the bar and give the keyboard back to the terminal.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    /// Set the query (the fixture and tests type through this).
    pub fn set_find_query(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let input = find.input.clone();
        input.update(cx, |input, cx| input.set_text(query.to_string(), cx));
        self.find_query_changed(cx);
    }

    /// "3 of 12" for the open bar (tests and the fixture read it).
    pub fn find_label(&self, cx: &App) -> Option<String> {
        let find = self.find.as_ref()?;
        Some(search::count_label(
            find.active,
            &find.results,
            find.input.read(cx).text().is_empty(),
        ))
    }

    /// Step to the next (`forward`) or previous match, wrapping.
    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.active = step(find.active, find.results.matches.len(), forward);
        self.reveal_find_match(cx);
        cx.notify();
    }

    fn find_query_changed(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let next = needle(find.input.read(cx).text());
        if next == find.needle && find.tab_key.is_some() {
            return;
        }
        find.needle = next;
        self.run_find(false, cx);
        self.reveal_find_match(cx);
        cx.notify();
    }

    /// Search the active tab. `keep` holds the active match at the same
    /// distance from the newest one (a refresh after output); otherwise the
    /// active match is the newest one at or above the bottom of the screen.
    fn run_find(&mut self, keep: bool, cx: &mut Context<Self>) {
        let chat = self.selected_chat(cx);
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let tab = self
            .chats
            .get(&chat)
            .and_then(|tabs| tabs.tabs.get(tabs.active));
        find.refresh = None;
        find.tab_key = tab.map(|tab| tab.key);
        let Some(tab) = tab else {
            find.results = SearchResults::default();
            find.active = None;
            return;
        };
        let emulator = &tab.emulator;
        let from_end = find
            .active
            .map(|active| find.results.matches.len().saturating_sub(active));
        find.results = search::search_grid(emulator.grid(), &find.needle);
        find.history_at_search = emulator.history_lines();
        let len = find.results.matches.len();
        find.active = match (keep, from_end) {
            (true, Some(from_end)) if len > 0 => Some(len.saturating_sub(from_end.max(1))),
            _ => {
                let bottom = alacritty_terminal::index::Line(
                    emulator.rows() as i32 - 1 - emulator.display_offset() as i32,
                );
                search::start_index(&find.results.matches, bottom)
            }
        };
    }

    /// Scroll the active match into view.
    fn reveal_find_match(&mut self, cx: &mut Context<Self>) {
        let chat = self.selected_chat(cx);
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let Some(found) = find.active.and_then(|ix| find.results.matches.get(ix)) else {
            return;
        };
        let line = found.start.line;
        let Some(tab) = self
            .chats
            .get_mut(&chat)
            .and_then(|tabs| tabs.tabs.get_mut(tabs.active))
        else {
            return;
        };
        let emulator = &mut tab.emulator;
        if let Some(offset) = search::reveal_offset(
            line,
            emulator.display_offset(),
            emulator.rows(),
            emulator.history_lines(),
        ) {
            emulator.scroll_to_offset(offset);
        }
    }

    /// Output reached tab `key`: catch the search up, at most every
    /// [`REFRESH_MS`]. Free while the bar is closed.
    pub(super) fn find_output(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.tab_key != Some(key) || find.needle.is_empty() || find.refresh.is_some() {
            return;
        }
        find.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(REFRESH_MS))
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.run_find(true, cx);
                cx.notify();
            });
        }));
    }

    /// The washes for tab `key`'s rows on screen.
    pub(super) fn find_overlay(&self, key: u64, emulator: &Emulator) -> Overlay {
        let Some(find) = self.find.as_ref().filter(|find| find.tab_key == Some(key)) else {
            return Overlay::default();
        };
        if find.results.matches.is_empty() {
            return Overlay::default();
        }
        // Output since the search moved every line up by what it pushed into
        // history; follow it until the refresh lands.
        let shifted = emulator
            .history_lines()
            .saturating_sub(find.history_at_search) as i32;
        let top = alacritty_terminal::index::Line(shifted - emulator.display_offset() as i32);
        Overlay {
            matches: search::row_spans(
                &find.results.matches,
                find.active,
                top,
                emulator.rows(),
                emulator.cols(),
            ),
            link: Vec::new(),
        }
    }

    /// Keys for the bar while it is open, from the bar or the terminal.
    /// Returns whether the key was taken.
    pub(super) fn find_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ks = &event.keystroke;
        if is_find_key(ks) {
            self.open_find(window, cx);
            return true;
        }
        if self.find.is_none() {
            return false;
        }
        if let Some(forward) = step_key(ks) {
            self.find_step(forward, cx);
            return true;
        }
        false
    }

    /// Closes the bar when the session changed, re-searches when the tab did.
    fn sync_find(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        if find.session != self.selected_chat(cx) {
            self.find = None;
            return;
        }
        let active = self.active_tab(cx).map(|tab| tab.key);
        if find.tab_key != active && !find.needle.is_empty() {
            self.run_find(false, cx);
        }
    }

    /// The bar, floating at the terminal's top right.
    pub(super) fn render_find_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.sync_find(cx);
        let find = self.find.as_ref()?;
        let theme = Theme::of(cx).clone();
        let query_empty = find.input.read(cx).text().is_empty();
        let label = self.find_label(cx).unwrap_or_default();
        let has_matches = !find.results.matches.is_empty();
        let no_results = !query_empty && find.results.total == 0;
        let button = |id: &'static str, icon: &'static str, enabled: bool| {
            div()
                .id(id)
                .size(px(24.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|style| style.bg(crate::theme::ink(0.08)))
                })
                .child(
                    crate::icons::icon(icon)
                        .size(px(14.0))
                        .text_color(if enabled {
                            theme.text_muted
                        } else {
                            theme.text_faint.opacity(0.5)
                        }),
                )
        };
        let card = crate::popover::popover_card(&theme)
            .id("terminal-find")
            .w(px(BAR_WIDTH))
            .h(px(BAR_HEIGHT))
            .px(px(10.0))
            .py(px(0.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .font_family(theme.font_sans.clone())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let ks = &event.keystroke;
                match ks.key.as_str() {
                    "enter" if !ks.modifiers.platform && !ks.modifiers.control => {
                        this.find_step(!ks.modifiers.shift, cx)
                    }
                    "escape" => this.close_find(window, cx),
                    _ if this.find_key(event, window, cx) => {}
                    _ => return,
                }
                cx.stop_propagation();
            }))
            // Clicks in the bar stay in the bar: no focus jump to the grid,
            // no selection under it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                crate::icons::icon(crate::icons::MAGNIFER)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_faint),
            )
            .child(div().flex_1().min_w_0().child(find.input.clone()))
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(if no_results {
                        theme.danger
                    } else {
                        theme.text_faint
                    })
                    .child(SharedString::from(label)),
            )
            .child(
                button(
                    "terminal-find-prev",
                    crate::icons::ALT_ARROW_UP,
                    has_matches,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.find_step(false, cx);
                })),
            )
            .child(
                button(
                    "terminal-find-next",
                    crate::icons::ALT_ARROW_DOWN,
                    has_matches,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.find_step(true, cx);
                })),
            )
            .child(
                button("terminal-find-close", crate::icons::CLOSE, true).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_find(window, cx);
                    },
                )),
            );
        Some(
            div()
                .absolute()
                .top(px(8.0))
                .right(px(16.0))
                .child(crate::frost::frosted(
                    crate::popover::CARD_RADIUS,
                    crate::frost::MENU_BLUR,
                    card,
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_bar_searches_the_scrollback_and_scrolls_to_matches(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let (panel, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.selected_chat = Some("chat".into());
                state
            });
            let mut panel = TerminalPanel::new(state, cx);
            let mut out = String::from("warning: first\r\n");
            for i in 0..300 {
                out.push_str(&format!("line {i}\r\n"));
            }
            out.push_str("warning: last\r\n$ ");
            panel.fixture_terminal("chat", "Shell", out.as_bytes(), cx);
            panel
        });
        cx.update(|window, cx| window.draw(cx).clear());
        panel.update_in(cx, |panel, window, cx| {
            panel.open_find(window, cx);
            panel.set_find_query("WARNING", cx);
            // The newest match on screen is current; the first one is 300
            // lines up the scrollback.
            assert_eq!(panel.find_label(cx).as_deref(), Some("2 of 2"));
            assert_eq!(panel.active_tab(cx).unwrap().emulator.display_offset(), 0);
            panel.find_step(true, cx);
            assert_eq!(panel.find_label(cx).as_deref(), Some("1 of 2"));
            // The first match is the top line of the scrollback: all the way up.
            let emulator = &panel.active_tab(cx).unwrap().emulator;
            assert!(emulator.history_lines() > 200);
            assert_eq!(emulator.display_offset(), emulator.history_lines());
            let snapshot = panel.active_grid_snapshot(cx).unwrap();
            assert!(snapshot.overlay.matches.iter().any(|span| span.active));
            panel.set_find_query("no such text", cx);
            assert_eq!(panel.find_label(cx).as_deref(), Some("No results"));
            panel.close_find(window, cx);
            assert!(!panel.find_is_open());
            assert!(panel.active_grid_snapshot(cx).unwrap().overlay.is_empty());
        });
    }

    fn keystroke(text: &str) -> gpui::Keystroke {
        gpui::Keystroke::parse(text).unwrap()
    }

    #[gpui::test]
    fn output_while_the_bar_is_open_is_searched_after_a_short_wait(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let (panel, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.selected_chat = Some("chat".into());
                state
            });
            let mut panel = TerminalPanel::new(state, cx);
            panel.fixture_terminal("chat", "Shell", b"$ ", cx);
            panel
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let key = panel.update_in(cx, |panel, window, cx| {
            panel.open_find(window, cx);
            panel.set_find_query("done", cx);
            assert_eq!(panel.find_label(cx).as_deref(), Some("No results"));
            let key = panel.active_tab(cx).unwrap().key;
            panel
                .tab_mut("chat", key)
                .unwrap()
                .emulator
                .feed(b"build done\r\n");
            panel.find_output(key, cx);
            key
        });
        cx.executor()
            .advance_clock(Duration::from_millis(REFRESH_MS + 10));
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            assert_eq!(panel.find_label(cx).as_deref(), Some("1 of 1"));
            // Output that scrolls the grid moves the washes with it before
            // the next refresh lands.
            let tab = panel.tab_mut("chat", key).unwrap();
            let rows = tab.emulator.rows();
            tab.emulator.feed("x\r\n".repeat(rows + 3).as_bytes());
            let before = panel.find_overlay(key, &panel.active_tab(cx).unwrap().emulator);
            assert!(before.matches.is_empty(), "the match scrolled off screen");
        });
    }

    #[test]
    fn find_keys_leave_the_shells_keys_alone() {
        if cfg!(target_os = "macos") {
            assert!(is_find_key(&keystroke("cmd-f")));
            assert!(!is_find_key(&keystroke("ctrl-f")));
            assert_eq!(step_key(&keystroke("cmd-g")), Some(true));
            assert_eq!(step_key(&keystroke("cmd-shift-g")), Some(false));
        } else {
            assert!(is_find_key(&keystroke("ctrl-shift-f")));
            // Ctrl-F (readline forward-char) and Ctrl-G stay the shell's.
            assert!(!is_find_key(&keystroke("ctrl-f")));
            assert_eq!(step_key(&keystroke("ctrl-g")), None);
        }
        assert!(!is_find_key(&keystroke("f")));
        assert_eq!(step_key(&keystroke("g")), None);
    }
}
