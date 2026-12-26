//! Selecting several sessions in the sidebar (docs/design/inbox.md, T7). ⌘-click
//! toggles a row and ⇧-click takes the range from the last row clicked, or from
//! the open session. Right-clicking a selected row then opens a menu that acts on
//! all of them. Every row a click can reach counts, shelves included, except the
//! Settled shelf's: those have nothing left to settle.
//!
//! The selection is what's drawn: a row that leaves the sidebar leaves it too.

use super::*;
use std::collections::HashSet;

#[derive(Debug, Default)]
pub(super) struct SidebarSelection {
    ids: HashSet<String>,
    /// The row a ⇧-click measures from.
    anchor: Option<String>,
    /// What the last ⇧-click added, which the next one replaces.
    range: Vec<String>,
}

impl SidebarSelection {
    pub(super) fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    fn toggle(&mut self, id: &str) {
        if !self.ids.remove(id) {
            self.ids.insert(id.to_owned());
        }
        self.anchor = (!self.ids.is_empty()).then(|| id.to_owned());
        self.range.clear();
    }

    /// Select from the anchor to `id` along `order`. With no anchor on screen
    /// the range starts at `open`, and failing that it's just `id`.
    fn select_range(&mut self, id: &str, open: Option<&str>, order: &[String]) {
        let position = |row: &str| order.iter().position(|known| known == row);
        let anchor = self
            .anchor
            .as_deref()
            .filter(|anchor| position(anchor).is_some())
            .or(open.filter(|open| position(open).is_some()))
            .unwrap_or(id)
            .to_owned();
        let (Some(from), Some(to)) = (position(&anchor), position(id)) else {
            return;
        };
        for row in self.range.drain(..) {
            self.ids.remove(&row);
        }
        self.range = order[from.min(to)..=from.max(to)]
            .iter()
            .filter(|row| self.ids.insert((*row).clone()))
            .cloned()
            .collect();
        self.anchor = Some(anchor);
    }

    fn retain(&mut self, order: &[String]) {
        self.ids.retain(|id| order.contains(id));
        let ids = &self.ids;
        self.range.retain(|id| ids.contains(id));
        if self.ids.is_empty() {
            self.anchor = None;
        }
    }

    /// Whether there was anything to clear.
    fn clear(&mut self) -> bool {
        let selected = !self.ids.is_empty();
        *self = Self::default();
        selected
    }

    fn in_order(&self, order: &[String]) -> Vec<String> {
        order
            .iter()
            .filter(|id| self.ids.contains(*id))
            .cloned()
            .collect()
    }
}

/// One row of the bulk menu, without its click.
fn bulk_row(
    theme: &Theme,
    key: &'static str,
    glyph: &'static str,
    label: SharedString,
) -> gpui::Stateful<gpui::Div> {
    popover::menu_row(theme, false, key)
        .id(key)
        .debug_selector(move || key.into())
        .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
        .child(div().flex_1().child(label))
}

impl Shell {
    /// Every row a click can select right now, top to bottom: the list as
    /// drawn, then the open Working and Snoozed shelves. Not the Hive: a
    /// bug's row opens it, it doesn't select.
    pub(super) fn selectable_sidebar_rows(&self, cx: &Context<Self>) -> Vec<String> {
        let mut order = self.sidebar_list_order(cx);
        // Pins, custom sections and shelf rows aren't under a collapsible group.
        let mut placed: HashSet<String> = self.active_sidebar_pins(cx).into_iter().collect();
        placed.extend(
            self.active_sidebar_sections(cx)
                .into_iter()
                .flat_map(|section| section.session_ids),
        );
        if self.working_open {
            placed.extend(
                self.working_shelf_chats(cx)
                    .into_iter()
                    .map(|(_, chat)| chat.id),
            );
        }
        let state = self.state.read(cx);
        order.retain(|id| {
            placed.contains(id)
                || state
                    .chats
                    .iter()
                    .find(|chat| chat.id == *id)
                    .and_then(|chat| self.sidebar_group_key(state, chat))
                    .is_none_or(|group| {
                        !self
                            .sidebar_collapsed_groups
                            .contains(&self.sidebar_group_collapse_key(&group))
                    })
        });
        if self.snoozed_open {
            order.extend(
                self.snoozed_sidebar_chats(cx)
                    .into_iter()
                    .map(|(_, chat)| chat.id),
            );
        }
        order
    }

    /// Drop rows that left the sidebar. Runs once per sidebar render, before
    /// rows are drawn.
    pub(super) fn sync_sidebar_selection(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_selection.ids.is_empty() {
            return;
        }
        let order = self.selectable_sidebar_rows(cx);
        self.sidebar_selection.retain(&order);
    }

    pub(super) fn clear_sidebar_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let cleared = self.sidebar_selection.clear();
        if cleared {
            cx.notify();
        }
        cleared
    }

    /// A click on a sidebar row. True when it was a selection click, which
    /// doesn't open the row; any other click ends the selection.
    pub(super) fn click_sidebar_row(
        &mut self,
        chat_id: &str,
        selectable: bool,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        if !selectable || !(modifiers.secondary() || modifiers.shift) {
            self.clear_sidebar_selection(cx);
            return false;
        }
        if modifiers.secondary() {
            self.sidebar_selection.toggle(chat_id);
        } else {
            let order = self.selectable_sidebar_rows(cx);
            let open = self.state.read(cx).selected_chat.clone();
            self.sidebar_selection
                .select_range(chat_id, open.as_deref(), &order);
        }
        cx.notify();
        true
    }

    /// What a right-click on `chat_id` should act on: the selection when the
    /// row is part of one, else no bulk at all, and the selection ends. One
    /// selected row gets the whole menu of a single session.
    pub(super) fn bulk_menu_ids(&mut self, chat_id: &str, cx: &mut Context<Self>) -> Vec<String> {
        let selection = &self.sidebar_selection;
        if selection.ids.len() > 1 && selection.contains(chat_id) {
            let order = self.selectable_sidebar_rows(cx);
            return self.sidebar_selection.in_order(&order);
        }
        self.clear_sidebar_selection(cx);
        Vec::new()
    }

    /// The sessions the open bulk menu acts on. The action ends the selection.
    fn take_bulk_ids(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let ids = self
            .chat_menu
            .as_open()
            .map(|menu| menu.bulk.clone())
            .unwrap_or_default();
        self.close_chat_menu(cx);
        self.clear_sidebar_selection(cx);
        ids
    }

    fn settle_several(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        for id in &ids {
            self.close_design_surface(id, cx);
        }
        self.settle_chats(ids, cx);
        cx.notify();
    }

    /// The Settle shortcut with rows selected: they're what's marked on
    /// screen, whichever session is open. False with nothing selected.
    pub(super) fn settle_sidebar_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let order = self.selectable_sidebar_rows(cx);
        let ids = self.sidebar_selection.in_order(&order);
        if ids.is_empty() {
            return false;
        }
        self.clear_sidebar_selection(cx);
        self.settle_several(ids, cx);
        true
    }

    /// The session menu for several sessions: only the actions that make sense
    /// on all of them at once.
    pub(super) fn render_bulk_menu(
        &self,
        menu: gpui::Div,
        ids: &[String],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let pins = self.active_sidebar_pins(cx);
        let pin = ids.iter().any(|id| !pins.contains(id));
        let wake = ids.iter().all(|id| self.chat_is_snoozed(id, cx));
        let busy = ids.iter().all(|id| self.regenerating_titles.contains(id));
        let regenerate = bulk_row(
            theme,
            "chat-menu-bulk-regenerate",
            icons::MAGIC_STICK_3,
            "Regenerate titles".into(),
        )
        .when(busy, |row| row.opacity(0.4).cursor_default())
        .on_click(cx.listener(move |this, _, _, cx| {
            if !busy {
                let ids = this.take_bulk_ids(cx);
                this.regenerate_titles(ids, cx);
            }
        }));
        let pin_row = bulk_row(
            theme,
            "chat-menu-bulk-pin",
            icons::PIN,
            if pin { "Pin" } else { "Unpin" }.into(),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            let ids = this.take_bulk_ids(cx);
            this.pin_chats(ids, pin, cx);
        }));
        let snooze = bulk_row(
            theme,
            "chat-menu-bulk-snooze",
            icons::CLOCK_CIRCLE,
            if wake { "Wake now" } else { "Snooze" }.into(),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if wake {
                let ids = this.take_bulk_ids(cx);
                this.wake_chats(ids, cx);
            } else if let Some(menu) = this.chat_menu.open_mut() {
                menu.page = ChatMenuPage::Snooze;
                cx.notify();
            }
        }))
        .when(!wake, |row| {
            row.child(
                icon(icons::ALT_ARROW_RIGHT)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            )
        });
        let settle = bulk_row(
            theme,
            "chat-menu-bulk-settle",
            icons::CHECK,
            "Settle".into(),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            let ids = this.take_bulk_ids(cx);
            this.settle_several(ids, cx);
        }));
        menu.child(popover::menu_heading(
            theme,
            &format!("{} sessions", ids.len()),
        ))
        .child(regenerate)
        .child(pin_row)
        .child(snooze)
        .child(self.render_bulk_notify_level_row(ids, theme, cx))
        .child(settle)
    }

    /// Snooze the sessions the bulk menu holds, from its Snooze page.
    pub(super) fn snooze_bulk_ids(&mut self, until_ms: i64, cx: &mut Context<Self>) {
        let ids = self.take_bulk_ids(cx);
        self.snooze_chats_until(ids, until_ms, cx);
        cx.notify();
    }

    /// Fixture hook: select `ids` and, with `menu`, open their menu.
    pub fn fixture_select_sessions(
        &mut self,
        ids: Vec<String>,
        menu: bool,
        cx: &mut Context<Self>,
    ) {
        for id in &ids {
            self.sidebar_selection.toggle(id);
        }
        if menu {
            self.chat_menu.open(ChatMenuState {
                chat_id: ids.first().cloned().unwrap_or_default(),
                tab: None,
                position: gpui::point(px(120.0), px(260.0)),
                page: ChatMenuPage::Root,
                bulk: ids,
            });
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Vec<String> {
        ["a", "b", "c", "d", "e"].map(String::from).to_vec()
    }

    fn selected(selection: &SidebarSelection) -> Vec<String> {
        selection.in_order(&order())
    }

    #[test]
    fn command_click_toggles_and_moves_the_anchor() {
        let mut selection = SidebarSelection::default();
        selection.toggle("b");
        selection.toggle("d");
        assert_eq!(selected(&selection), ["b", "d"]);
        selection.toggle("b");
        assert_eq!(selected(&selection), ["d"]);
        assert_eq!(selection.anchor.as_deref(), Some("b"));
        selection.toggle("d");
        assert_eq!(selection.anchor, None, "nothing to measure from");
    }

    #[test]
    fn a_range_starts_at_the_open_session_until_a_row_was_clicked() {
        let mut selection = SidebarSelection::default();
        selection.select_range("c", Some("a"), &order());
        assert_eq!(selected(&selection), ["a", "b", "c"]);

        let mut selection = SidebarSelection::default();
        selection.toggle("e");
        selection.select_range("c", Some("a"), &order());
        assert_eq!(selected(&selection), ["c", "d", "e"]);
    }

    #[test]
    fn a_range_with_nothing_on_screen_to_start_from_is_the_clicked_row() {
        let mut selection = SidebarSelection::default();
        selection.select_range("c", Some("settled"), &order());
        assert_eq!(selected(&selection), ["c"]);
    }

    #[test]
    fn the_next_range_replaces_the_last_and_keeps_rows_picked_by_hand() {
        let mut selection = SidebarSelection::default();
        selection.toggle("b");
        selection.select_range("e", None, &order());
        assert_eq!(selected(&selection), ["b", "c", "d", "e"]);
        selection.select_range("c", None, &order());
        assert_eq!(selected(&selection), ["b", "c"]);
        selection.select_range("a", None, &order());
        assert_eq!(selected(&selection), ["a", "b"], "the anchor stays at b");
    }

    #[test]
    fn a_row_that_left_the_sidebar_leaves_the_selection() {
        let mut selection = SidebarSelection::default();
        selection.toggle("b");
        selection.toggle("c");
        selection.retain(&["a".to_owned(), "c".to_owned()]);
        assert_eq!(selected(&selection), ["c"]);
        selection.retain(&[]);
        assert!(selected(&selection).is_empty());
        assert_eq!(selection.anchor, None);
    }
}
