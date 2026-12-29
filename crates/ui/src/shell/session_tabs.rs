//! Session tabs in the titlebar (docs/design/session-tabs.md): several
//! sessions open in the main view at once, one tab each. The selection stays
//! the one source of truth: the open tab is always the selected session (or
//! the new-session canvas, the empty id), and whatever changes the selection
//! (a sidebar click, a jump shortcut, a notification) changes what the open
//! tab shows. Only "open in new tab", the new-session canvas and closing a tab
//! add or remove tabs. One tab draws as the titlebar always has: the session's
//! agent mark and title.
//!
//! Tabs are this computer's: the order and the open tab are saved in
//! `ui-settings.json` (`sessionTabs`, `sessionTabActive`).

use super::*;
use std::collections::HashSet;

/// The new-session canvas's tab.
pub(super) const CANVAS_TAB: &str = "";

#[derive(Default)]
pub(super) struct SessionTabs {
    /// Open tabs in order: chat ids, [`CANVAS_TAB`] for the canvas.
    pub ids: Vec<String>,
    /// Index of the open tab in `ids`.
    pub active: usize,
    /// A tab's menu: (tab id, window position).
    pub menu: popover::Popup<(String, Point<Pixels>)>,
    /// The pending save of a change found while drawing.
    save: Option<Task<()>>,
}

impl SessionTabs {
    pub(super) fn restore(settings: &UiSettings) -> Self {
        let ids = settings.session_tabs.clone();
        let active = settings
            .session_tab_active
            .as_ref()
            .and_then(|id| ids.iter().position(|tab| tab == id))
            .unwrap_or(0);
        Self {
            ids,
            active,
            menu: popover::Popup::default(),
            save: None,
        }
    }

    /// The saved open tab, for the first selection after launch.
    pub(super) fn active_id(&self) -> Option<&str> {
        self.ids.get(self.active).map(String::as_str)
    }
}

/// Bring `ids` in line with the selection. Tabs whose session is gone or
/// settled close (`live`), there is at most one canvas tab and no session
/// twice. Then the selection's tab becomes the open one; a selection no tab
/// shows takes the open tab's place, or, when the open tab just closed, a new
/// tab where it was. Pure.
pub(super) fn reconcile(
    ids: &mut Vec<String>,
    active: &mut usize,
    selected: &str,
    live: impl Fn(&str) -> bool,
) {
    let open = ids.get(*active).cloned();
    let mut seen = HashSet::new();
    ids.retain(|id| (id == CANVAS_TAB || live(id)) && seen.insert(id.clone()));
    if let Some(at) = ids.iter().position(|id| id == selected) {
        *active = at;
        return;
    }
    match open.and_then(|open| ids.iter().position(|id| *id == open)) {
        Some(at) => {
            ids[at] = selected.to_string();
            *active = at;
        }
        None => {
            let at = (*active).min(ids.len());
            ids.insert(at, selected.to_string());
            *active = at;
        }
    }
}

/// Where a tab goes when `moved` is dropped on `target`: it takes `target`'s
/// place. Pure.
pub(super) fn move_tab(ids: &mut Vec<String>, moved: &str, target: &str) {
    let (Some(from), Some(to)) = (
        ids.iter().position(|id| id == moved),
        ids.iter().position(|id| id == target),
    ) else {
        return;
    };
    let tab = ids.remove(from);
    ids.insert(to, tab);
}

/// Drag payload for reordering tabs.
#[derive(Clone)]
pub(super) struct SessionTabDrag {
    pub id: String,
    pub title: SharedString,
}

impl Render for SessionTabDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        div()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_md()
            .text_size(crate::typography::ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(self.title.clone())
    }
}

/// A tab's widest and narrowest: past the narrowest only the agent mark shows.
const TAB_MAX_WIDTH: f32 = 220.0;
const TAB_MIN_WIDTH: f32 = 34.0;
/// The open tab keeps enough of its title to read.
const OPEN_TAB_MIN_WIDTH: f32 = 120.0;
const TAB_HEIGHT: f32 = 26.0;

impl Shell {
    /// Keep the tabs in line with the selection. Runs once per titlebar
    /// render, before the tabs are drawn.
    pub(super) fn sync_session_tabs(&mut self, cx: &mut Context<Self>) {
        let (selected, synced, live): (String, bool, HashSet<String>) = {
            let state = self.state.read(cx);
            (
                state.selected_chat.clone().unwrap_or_default(),
                state.chats_synced,
                state
                    .chats
                    .iter()
                    .filter(|chat| !chat.archived)
                    .map(|chat| chat.id.clone())
                    .collect(),
            )
        };
        let tabs = &mut self.session_tabs;
        let before = (tabs.ids.clone(), tabs.active);
        // Before the first sync nothing is known to be gone.
        reconcile(&mut tabs.ids, &mut tabs.active, &selected, |id| {
            !synced || live.contains(id)
        });
        // Saved a moment later, not while drawing: the settings store's
        // observers must not run inside a frame.
        if (tabs.ids.clone(), tabs.active) != before && tabs.save.is_none() {
            tabs.save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                this.update(cx, |this, cx| {
                    this.session_tabs.save = None;
                    this.save_session_tabs(cx);
                })
                .ok();
            }));
        }
    }

    /// Save the tabs alone: they change on render (`sync_session_tabs`), so
    /// this skips the full settings save and its reads of other globals.
    fn save_session_tabs(&mut self, cx: &mut Context<Self>) {
        let ids = self.session_tabs.ids.clone();
        let active = self.session_tabs.active_id().map(str::to_string);
        for copy in [&mut self.settings, &mut self.settings_base] {
            copy.session_tabs.clone_from(&ids);
            copy.session_tab_active.clone_from(&active);
        }
        let mut current = settings::current(cx);
        if current.session_tabs == ids && current.session_tab_active == active {
            return;
        }
        current.session_tabs = ids;
        current.session_tab_active = active;
        settings::replace(current, SavePolicy::Debounced, cx);
    }

    /// Before the new-session canvas opens: it gets a tab of its own, after
    /// the open one, unless the open tab is the canvas already. An existing
    /// canvas tab is reused.
    pub(super) fn prepare_canvas_tab(&mut self, cx: &mut Context<Self>) {
        let tabs = &mut self.session_tabs;
        if tabs.active_id() == Some(CANVAS_TAB) {
            return;
        }
        if let Some(at) = tabs.ids.iter().position(|id| id == CANVAS_TAB) {
            tabs.active = at;
        } else if tabs.ids.is_empty() {
            tabs.ids.push(CANVAS_TAB.into());
            tabs.active = 0;
        } else {
            let at = (tabs.active + 1).min(tabs.ids.len());
            tabs.ids.insert(at, CANVAS_TAB.into());
            tabs.active = at;
        }
        self.save_session_tabs(cx);
    }

    /// "Open in new tab" (a sidebar row's menu or middle click): a tab after
    /// the open one, or the session's own tab when it has one.
    pub(super) fn open_chat_in_new_tab(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let tabs = &mut self.session_tabs;
        if let Some(at) = tabs.ids.iter().position(|id| *id == chat_id) {
            tabs.active = at;
        } else {
            let at = (tabs.active + 1).min(tabs.ids.len());
            tabs.ids.insert(at, chat_id.clone());
            tabs.active = at;
        }
        self.save_session_tabs(cx);
        self.open_chat(chat_id, cx);
    }

    /// Show tab `at`.
    pub(super) fn activate_session_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(id) = self.session_tabs.ids.get(at).cloned() else {
            return;
        };
        self.session_tabs.active = at;
        if id == CANVAS_TAB {
            self.open_new_session(None, cx);
        } else {
            self.open_chat(id, cx);
        }
    }

    /// Close tab `at`. Its session keeps running. Closing the open tab shows
    /// the one after it, else the one before; the last tab leaves the canvas.
    pub(super) fn close_session_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        let tabs = &mut self.session_tabs;
        if at >= tabs.ids.len() {
            return;
        }
        let was_open = at == tabs.active;
        tabs.ids.remove(at);
        if tabs.ids.is_empty() {
            tabs.ids.push(CANVAS_TAB.into());
            tabs.active = 0;
            self.save_session_tabs(cx);
            self.open_new_session(None, cx);
            return;
        }
        if was_open {
            let next = at.min(tabs.ids.len() - 1);
            self.activate_session_tab(next, cx);
        } else {
            if at < tabs.active {
                tabs.active -= 1;
            }
            self.save_session_tabs(cx);
            cx.notify();
        }
    }

    /// Close every tab but `keep`, or only the ones after it.
    pub(super) fn close_session_tabs_except(
        &mut self,
        keep: &str,
        only_after: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.session_tabs.ids.iter().position(|id| id == keep) else {
            return;
        };
        if only_after {
            self.session_tabs.ids.truncate(at + 1);
        } else {
            self.session_tabs.ids = vec![keep.to_string()];
        }
        let open = self.session_tabs.active_id().map(str::to_string);
        if open.as_deref() == Some(keep) || open.is_none() {
            let at = self
                .session_tabs
                .ids
                .iter()
                .position(|id| id == keep)
                .unwrap_or(0);
            self.activate_session_tab(at, cx);
        } else {
            self.save_session_tabs(cx);
            cx.notify();
        }
    }

    /// The next or previous tab, wrapping.
    pub(super) fn step_session_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let len = self.session_tabs.ids.len();
        if len < 2 || self.overlay_owns_keyboard(cx) {
            return;
        }
        let at = self.session_tabs.active;
        let next = if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        self.activate_session_tab(next, cx);
    }

    /// ⌘T: a new tab on the new-session canvas.
    pub(super) fn new_session_tab(&mut self, cx: &mut Context<Self>) {
        self.open_new_session(None, cx);
    }

    /// ⌘W: close the open tab. A lone new-session tab closes the window, as
    /// ⌘W did before there were tabs.
    pub(super) fn close_open_session_tab(&mut self, cx: &mut Context<Self>) {
        if self.overlay_owns_keyboard(cx) {
            return;
        }
        let tabs = &self.session_tabs;
        if tabs.ids.len() <= 1 && tabs.active_id().is_none_or(|id| id == CANVAS_TAB) {
            if cfg!(target_os = "macos") {
                cx.dispatch_action(&crate::app_menus::CloseWindow);
            }
            return;
        }
        let at = tabs.active;
        self.close_session_tab(at, cx);
    }

    /// Fixture hook: open a tab's menu at `position`.
    pub fn fixture_open_session_tab_menu(
        &mut self,
        id: String,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.session_tabs.menu.open((id, position));
        cx.notify();
    }

    pub(super) fn close_session_tab_menu(&mut self, cx: &mut Context<Self>) {
        if self.session_tabs.menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.session_tabs.menu);
            cx.notify();
        }
    }

    fn drop_session_tab(&mut self, moved: &str, target: &str, cx: &mut Context<Self>) {
        if moved == target {
            return;
        }
        let open = self.session_tabs.active_id().map(str::to_string);
        move_tab(&mut self.session_tabs.ids, moved, target);
        if let Some(open) = open
            && let Some(at) = self.session_tabs.ids.iter().position(|id| *id == open)
        {
            self.session_tabs.active = at;
        }
        self.save_session_tabs(cx);
        cx.notify();
    }

    /// The titlebar's tab strip, while more than one tab is open.
    pub(super) fn render_session_tab_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.session_tabs.ids.len() < 2 {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let now = Utc::now();
        let tabs: Vec<(String, SharedString, Option<halterio_proto::HarnessId>, Option<halterio_proto::ChatIndicator>)> = {
            let state = self.state.read(cx);
            self.session_tabs
                .ids
                .iter()
                .map(|id| {
                    let chat = state.chats.iter().find(|chat| chat.id == *id);
                    match chat {
                        Some(chat) => (
                            id.clone(),
                            SharedString::from(transcript::single_line(
                                chat.title.as_deref().unwrap_or("New session"),
                            )),
                            chat.config.as_ref().map(|config| config.harness),
                            Some(state.display_status_for(chat, now)),
                        ),
                        None => (id.clone(), SharedString::from("New session"), None, None),
                    }
                })
                .collect()
        };
        let active = self.session_tabs.active;
        let mut strip = div()
            .id("session-tabs")
            .debug_selector(|| "session-tabs".into())
            .min_w_0()
            .flex_1()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .overflow_x_scroll()
            .role(gpui::Role::TabList)
            .aria_label("Open sessions");
        for (ix, (id, title, harness, status)) in tabs.into_iter().enumerate() {
            let open = ix == active;
            let group = SharedString::from(format!("session-tab-{ix}"));
            // H19: a bug's tab wears its face.
            let face = hive_speaker(self.state.read(cx), &id).map(|bug| bug.face);
            let mark = match harness {
                _ if face.is_some() => {
                    let selector = format!("session-tab-face-{ix}");
                    face.unwrap_or_default()
                        .plate(16.0, 1.6, None)
                        .debug_selector(move || selector)
                        .into_any_element()
                }
                Some(harness) => {
                    let (path, tint) = crate::pickers::harness_brand_icon(harness);
                    icon(path)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(tint.unwrap_or(theme.text_muted))
                        .into_any_element()
                }
                None => icon(icons::PEN_NEW_SQUARE)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted)
                    .into_any_element(),
            };
            let status_glyph = match status {
                Some(halterio_proto::ChatIndicator::Working) => Some(self.working_spinner(
                    format!("session-tab-working-{id}"),
                    &theme,
                    false,
                    cx,
                )),
                Some(
                    status @ (halterio_proto::ChatIndicator::AwaitingInput
                    | halterio_proto::ChatIndicator::Errored),
                ) => Some(
                    div()
                        .size(px(6.0))
                        .flex_none()
                        .rounded_full()
                        .bg(spaces::status_dot_color(status, &theme))
                        .into_any_element(),
                ),
                _ => None,
            };
            let close_at = ix;
            let close = div()
                .id(("session-tab-close", ix))
                .size(px(16.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label("Close tab")
                .opacity(0.0)
                .group_hover(group.clone(), |style| style.opacity(1.0))
                .when(open, |el| el.opacity(0.7))
                .hover(|el| el.bg(theme.glass_hover()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_session_tab(close_at, cx);
                }))
                .child(icon(icons::CLOSE).size(px(10.0)).text_color(theme.text_muted));
            let menu_id = id.clone();
            let drop_target = id.clone();
            let drop_wash = theme.glass_hover();
            let tab = div()
                .id(("session-tab", ix))
                .group(group)
                .relative()
                .h(px(TAB_HEIGHT))
                .px(px(8.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .min_w(px(if open { OPEN_TAB_MIN_WIDTH } else { TAB_MIN_WIDTH }))
                .max_w(px(TAB_MAX_WIDTH))
                // Full width while there's room; then every tab gives way
                // alike, down to its agent mark.
                .flex_basis(px(TAB_MAX_WIDTH))
                .flex_shrink(1.0)
                .overflow_hidden()
                .role(gpui::Role::Tab)
                .aria_label(title.clone())
                .aria_selected(open)
                .when(open, |el| {
                    el.bg(theme.surface_raised).shadow_sm()
                })
                .when(!open, |el| el.hover(|el| el.bg(theme.glass_hover())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.activate_session_tab(ix, cx);
                }))
                // Middle-click closes, like every tab strip.
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| this.close_session_tab(ix, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.session_tabs.menu.open((menu_id.clone(), event.position));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .on_drag(
                    SessionTabDrag {
                        id: id.clone(),
                        title: title.clone(),
                    },
                    |payload, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| payload.clone())
                    },
                )
                .drag_over::<SessionTabDrag>(move |style, _, _, _| style.bg(drop_wash))
                .on_drop(cx.listener(move |this, payload: &SessionTabDrag, _, cx| {
                    this.drop_session_tab(&payload.id, &drop_target, cx);
                }))
                .tooltip(crate::settings::widgets::text_tooltip_above(title.to_string()))
                .child(mark)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::typography::ui_rems(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if open {
                            theme.text.opacity(0.9)
                        } else {
                            theme.text_muted
                        })
                        .child(title),
                )
                .children(status_glyph)
                .child(close);
            strip = strip.child(tab);
        }
        Some(strip.into_any_element())
    }

    /// A tab's menu (right click).
    pub(super) fn render_session_tab_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, position) = self.session_tabs.menu.get().cloned()?;
        let closing = self.session_tabs.menu.closing_since();
        let theme = Theme::of(cx).for_popup();
        let at = self.session_tabs.ids.iter().position(|tab| *tab == id)?;
        let is_chat = id != CANVAS_TAB;
        let has_after = at + 1 < self.session_tabs.ids.len();
        let has_others = self.session_tabs.ids.len() > 1;
        let row = |label: &'static str, key: &str| {
            popover::menu_row(&theme, false, format!("session-tab-menu-{key}"))
                .id(SharedString::from(format!("session-tab-menu-{key}")))
                .child(SharedString::from(label))
        };
        let close_id = id.clone();
        let others_id = id.clone();
        let after_id = id.clone();
        let reveal_id = id.clone();
        let settle_id = id.clone();
        // A bug in the Hive never settles.
        let settles = is_chat && !self.state.read(cx).is_hive_bug(&id);
        let shortcut = crate::settings::badge_combo("mod-w");
        let menu = popover::popover_card(&theme)
            .w(px(220.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_session_tab_menu(cx)))
            .flex()
            .flex_col()
            .child(
                row("Close tab", "close")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_session_tab_menu(cx);
                        if let Some(at) = this.session_tabs.ids.iter().position(|tab| *tab == close_id) {
                            this.close_session_tab(at, cx);
                        }
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_color(theme.text_faint)
                            .child(SharedString::from(shortcut)),
                    ),
            )
            .when(has_others, |el| {
                el.child(row("Close other tabs", "others").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.close_session_tab_menu(cx);
                        this.close_session_tabs_except(&others_id, false, cx);
                    },
                )))
            })
            .when(has_after, |el| {
                el.child(row("Close tabs to the right", "after").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.close_session_tab_menu(cx);
                        this.close_session_tabs_except(&after_id, true, cx);
                    },
                )))
            })
            .when(is_chat, |el| {
                el.child(popover::menu_separator())
                    .child(row("Show in sidebar", "reveal").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.close_session_tab_menu(cx);
                            this.reveal_sidebar_chat(&reveal_id, cx);
                        },
                    )))
                    .when(settles, |el| {
                        el.child(row("Settle session", "settle").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.close_session_tab_menu(cx);
                                this.archive_chat(settle_id.clone(), cx);
                            },
                        )))
                    })
            })
            .into_any_element();
        Some(popover::menu_at("session-tab-menu", position, menu, closing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn the_open_tab_follows_the_selection() {
        let mut ids = tabs(&["a", "b"]);
        let mut active = 1;
        reconcile(&mut ids, &mut active, "c", |_| true);
        assert_eq!((ids, active), (tabs(&["a", "c"]), 1));
    }

    #[test]
    fn a_session_with_a_tab_brings_that_tab_forward() {
        let mut ids = tabs(&["a", "b", "c"]);
        let mut active = 0;
        reconcile(&mut ids, &mut active, "c", |_| true);
        assert_eq!((ids, active), (tabs(&["a", "b", "c"]), 2));
    }

    #[test]
    fn a_settled_open_tab_leaves_its_place_to_the_next_selection() {
        // b was open and settled; the app selected d. a and c keep theirs.
        let mut ids = tabs(&["a", "b", "c"]);
        let mut active = 1;
        reconcile(&mut ids, &mut active, "d", |id| id != "b");
        assert_eq!((ids, active), (tabs(&["a", "d", "c"]), 1));
    }

    #[test]
    fn the_first_selection_opens_the_first_tab() {
        let mut ids = Vec::new();
        let mut active = 0;
        reconcile(&mut ids, &mut active, CANVAS_TAB, |_| true);
        assert_eq!((ids, active), (tabs(&[CANVAS_TAB]), 0));
    }

    #[test]
    fn one_canvas_tab_and_no_session_twice() {
        let mut ids = tabs(&["a", CANVAS_TAB, "a", CANVAS_TAB]);
        let mut active = 0;
        reconcile(&mut ids, &mut active, "a", |_| true);
        assert_eq!((ids, active), (tabs(&["a", CANVAS_TAB]), 0));
    }

    #[test]
    fn a_dropped_tab_takes_the_target_place() {
        let mut ids = tabs(&["a", "b", "c", "d"]);
        move_tab(&mut ids, "a", "c");
        assert_eq!(ids, tabs(&["b", "c", "a", "d"]));
        move_tab(&mut ids, "d", "b");
        assert_eq!(ids, tabs(&["d", "b", "c", "a"]));
    }
}
