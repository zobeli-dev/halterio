//! Where a bug works, in its dialog: the trigger that says what is picked and
//! the menu of projects and repositories under it (docs/design/hive.md §4).
//! From the keyboard the menu works like the composer's project picker: the
//! search holds the focus, up and down walk the rows, Enter picks one.

use super::look::focus_ring;
use super::*;

/// The menu's list scrolls past this, or past what the window leaves room
/// for, down to [`MENU_LIST_MIN`].
const MENU_LIST_HEIGHT: f32 = 264.0;
const MENU_LIST_MIN: f32 = 96.0;
/// The menu around its list: the search row and the card's own padding, the
/// "Select multiple" row, the Done row, and the air kept from the window.
const MENU_CHROME: f32 = 58.0;
const MENU_TOGGLE_HEIGHT: f32 = 36.0;
const MENU_FOOTER_HEIGHT: f32 = 40.0;
const MENU_MARGIN: f32 = 12.0;
/// The menu is at least this wide, and as wide as its trigger.
const MENU_MIN_WIDTH: f32 = 320.0;

/// One child of the menu's list.
#[derive(Debug, Clone, PartialEq)]
enum MenuEntry {
    Heading(&'static str),
    Row(PickRow),
    ConnectGitHub,
    Nothing(&'static str),
}

impl MenuEntry {
    fn can_pick(&self) -> bool {
        matches!(self, MenuEntry::Row(_) | MenuEntry::ConnectGitHub)
    }
}

/// The row an arrow goes to from `at`, past the headings and round the ends.
fn step_entry(entries: &[MenuEntry], at: Option<usize>, back: bool) -> Option<usize> {
    let rows: Vec<usize> = (0..entries.len())
        .filter(|ix| entries[*ix].can_pick())
        .collect();
    let now = at.and_then(|at| rows.iter().position(|ix| *ix == at));
    look::choice_step(if back { "up" } else { "down" }, now, rows.len()).map(|ix| rows[ix])
}

impl Shell {
    /// Open or close the projects menu. Closed, the keyboard goes back to
    /// its trigger.
    pub(in crate::shell::hive) fn set_bug_menu_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_mut()
            && dialog.menu_open != open
        {
            dialog.menu_open = open;
            dialog.menu_active = None;
            dialog
                .search
                .update(cx, |search, cx| search.set_text("", cx));
            dialog.focus_pending = Some(if open {
                FocusOn::Search
            } else {
                FocusOn::MenuClosed
            });
            // Cloud's reach may have changed (GitHub connected, the GitHub
            // App installed on another repository), as the composer's
            // picker reads it again on every open.
            if open {
                self.state
                    .update(cx, |state, cx| state.refresh_cloud_repos(cx));
            }
        }
        cx.notify();
    }

    /// "Connect GitHub" in the menu: the dialog closes for Settings → Cloud,
    /// where GitHub is connected. What was typed waits in New bug.
    pub(in crate::shell::hive) fn connect_github_from_bug_dialog(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_bug_dialog(cx);
        self.open_settings(crate::shell::SettingsSection::Cloud, cx);
    }

    /// "Select multiple": off, only the first pick stays.
    pub(in crate::shell::hive) fn set_bug_multiple(
        &mut self,
        multiple: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.multiple = multiple;
            dialog.menu_active = None;
            if !multiple {
                dialog.picks.truncate(1);
            }
        }
        cx.notify();
    }

    /// A click on a row of the menu: with "Select multiple" it ticks or
    /// unticks; without, it is the pick and the menu closes.
    pub(in crate::shell::hive) fn pick_bug_project(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return;
        };
        dialog.error = None;
        if !dialog.multiple {
            dialog.picks = vec![pick];
            self.set_bug_menu_open(false, cx);
            return;
        }
        match dialog.picks.iter().position(|picked| *picked == pick) {
            Some(ix) => {
                dialog.picks.remove(ix);
            }
            None if dialog.picks.len() <= MAX_EXTRA_SPACES => dialog.picks.push(pick),
            None => {}
        }
        cx.notify();
    }

    /// The menu's list, as drawn. A bug already has its own project: it
    /// isn't one of the others.
    fn bug_menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return Vec::new();
        };
        let state = self.state.read(cx);
        let query = dialog.search.read(cx).text().to_string();
        let own = match &dialog.mode {
            Mode::Adopt(chat_id) | Mode::Edit(chat_id) => state
                .chats
                .iter()
                .find(|chat| chat.id == *chat_id)
                .and_then(|chat| state.space_for_chat(chat))
                .map(|space| Pick::Project(project_key(space))),
            Mode::New => None,
        };
        let listed = |row: &PickRow| {
            Some(&row.pick) != own.as_ref()
                && !(dialog.multiple && dialog.picks.contains(&row.pick))
        };
        let mut entries = Vec::new();
        let mut group = |label: &'static str, rows: Vec<PickRow>, connect: bool| {
            if !rows.is_empty() || connect {
                entries.push(MenuEntry::Heading(label));
                entries.extend(rows.into_iter().map(MenuEntry::Row));
            }
            if connect {
                entries.push(MenuEntry::ConnectGitHub);
            }
        };
        if dialog.multiple {
            let selected = dialog.picks.iter().map(|pick| PickRow {
                pick: pick.clone(),
                name: pick_name(state, pick),
                note: None,
            });
            group("Selected", selected.collect(), false);
        }
        let projects = matching(project_rows(state), &query)
            .into_iter()
            .filter(listed);
        group("Projects", projects.collect(), false);
        let repos = repo_rows(state, &query).into_iter().filter(listed);
        group("GitHub", repos.collect(), offers_github_connect(state));
        if entries.is_empty() {
            entries.push(MenuEntry::Nothing(if query.trim().is_empty() {
                "No projects yet"
            } else {
                "No project matches"
            }));
        }
        entries
    }

    /// The search changed: Enter takes the best match.
    pub(super) fn bug_search_edited(&mut self, cx: &mut Context<Self>) {
        let entries = self.bug_menu_entries(cx);
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return;
        };
        let typed = !dialog.search.read(cx).text().trim().is_empty();
        // Not a ticked one: Enter would untick it.
        let best = entries.iter().position(
            |entry| matches!(entry, MenuEntry::Row(row) if !dialog.multiple || !dialog.picks.contains(&row.pick)),
        );
        dialog.menu_active = best.filter(|_| typed);
        if let Some(ix) = dialog.menu_active {
            dialog.menu_scroll.scroll_to_item(ix);
        }
        cx.notify();
    }

    /// A key in the menu's search. False when it isn't the menu's.
    fn bug_menu_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let entries = self.bug_menu_entries(cx);
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return false;
        };
        match key {
            "up" | "down" => {
                dialog.menu_active = step_entry(&entries, dialog.menu_active, key == "up");
                if let Some(ix) = dialog.menu_active {
                    dialog.menu_scroll.scroll_to_item(ix);
                }
            }
            "enter" => match dialog.menu_active.and_then(|ix| entries.get(ix)) {
                Some(MenuEntry::Row(row)) => {
                    let pick = row.pick.clone();
                    // A ticked row moves to "Selected": the keyboard stays
                    // where it was, on the row that takes its place.
                    let stay = step_entry(&entries, dialog.menu_active, false)
                        .and_then(|ix| entries.get(ix).cloned())
                        .filter(|next| !matches!(next, MenuEntry::Row(next) if next.pick == pick));
                    self.pick_bug_project(pick, cx);
                    if self.bug_menu_is_open() {
                        let entries = self.bug_menu_entries(cx);
                        if let Some(dialog) = self.hive.dialog.as_mut() {
                            dialog.menu_active =
                                stay.and_then(|stay| entries.iter().position(|e| *e == stay));
                        }
                    }
                }
                Some(MenuEntry::ConnectGitHub) => self.connect_github_from_bug_dialog(cx),
                _ => {}
            },
            _ => return false,
        }
        cx.notify();
        true
    }

    fn bug_menu_is_open(&self) -> bool {
        self.hive
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.menu_open)
    }

    /// The trigger: what is picked, and the menu under it.
    pub(super) fn render_bug_projects(
        &self,
        dialog: &BugDialog,
        label: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_new = dialog.mode == Mode::New;
        let state = self.state.read(cx);
        let labels: Vec<SharedString> = dialog
            .picks
            .iter()
            .map(|pick| pick_name(state, pick))
            .collect();
        let (summary, faint): (SharedString, bool) = match labels.as_slice() {
            [] if is_new => ("Choose a project".into(), true),
            [] => ("None".into(), true),
            [only] => (only.clone(), false),
            [first, rest @ ..] => (format!("{first} + {} more", rest.len()).into(), false),
        };
        let measured = dialog.trigger.clone();
        let host = div()
            .id("bug-projects")
            .debug_selector(|| "bug-projects".into())
            .track_focus(&dialog.trigger_focus)
            .role(gpui::Role::Button)
            .aria_label(format!("{label}: {summary}"))
            .aria_expanded(dialog.menu_open);
        focus_ring(host, theme, false)
            .relative()
            .w_full()
            .h(px(36.0))
            .px(px(12.0))
            .gap(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(8.0))
            .border_1()
            .border_color(if dialog.menu_open {
                theme.accent
            } else {
                crate::theme::hairline(0.08)
            })
            .bg(crate::theme::ink(0.04))
            .cursor_pointer()
            .child(
                gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                icon(icons::FOLDER)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(14.0))
                    .text_color(if faint { theme.text_muted } else { theme.text })
                    .child(summary),
            )
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .when(dialog.creating.is_none(), |el| {
                el.on_click(cx.listener(|this, _, _, cx| {
                    let open = this.bug_menu_is_open();
                    this.set_bug_menu_open(!open, cx);
                }))
            })
            .into_any_element()
    }

    fn render_bug_menu_row(
        &self,
        ix: usize,
        entry: MenuEntry,
        dialog: &BugDialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, name, note, key, pick) = match entry {
            MenuEntry::Heading(label) => {
                return div()
                    .flex_none()
                    .px(px(8.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .child(group_label(theme, label))
                    .into_any_element();
            }
            MenuEntry::Nothing(text) => {
                return div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(12.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child(text)
                    .into_any_element();
            }
            MenuEntry::ConnectGitHub => (
                icons::GITHUB_MARK,
                SharedString::from("Connect GitHub"),
                None,
                "bug-pick-github-connect".to_owned(),
                None,
            ),
            MenuEntry::Row(row) => {
                let (glyph, key) = match &row.pick {
                    Pick::Project(key) => (icons::FOLDER, format!("bug-pick-project-{key}")),
                    Pick::Repo(name) => (icons::GITHUB_MARK, format!("bug-pick-repo-{name}")),
                };
                (glyph, row.name, row.note, key, Some(row.pick))
            }
        };
        let ticked = pick
            .as_ref()
            .is_some_and(|pick| dialog.picks.contains(pick));
        let active = dialog.menu_active == Some(ix);
        let selector = key.clone();
        let clicked = pick.clone();
        div()
            .id(SharedString::from(key))
            .debug_selector(move || selector.clone())
            .role(gpui::Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(ticked)
            .when(active, |el| el.aria_active_descendant())
            .flex_none()
            .h(px(32.0))
            .px(px(8.0))
            .gap(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .when(active, |el| el.bg(crate::theme::ink(0.10)))
            .hover(|el| el.bg(crate::theme::ink(if active { 0.10 } else { 0.06 })))
            .child(
                icon(glyph)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text)
                    .child(name),
            )
            .when_some(note, |el, note| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(note),
                )
            })
            .when(pick.is_some(), |el| {
                if dialog.multiple {
                    el.child(check_box(theme, ticked))
                } else if ticked {
                    el.child(
                        icon(icons::CHECK)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(theme.accent),
                    )
                } else {
                    el
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| match &clicked {
                Some(pick) => this.pick_bug_project(pick.clone(), cx),
                None => this.connect_github_from_bug_dialog(cx),
            }))
            .into_any_element()
    }

    /// The projects menu, under its trigger and over the dialog.
    pub(super) fn render_bug_menu(
        &self,
        theme: &Theme,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self
            .hive
            .dialog
            .as_ref()
            .filter(|dialog| dialog.menu_open)?;
        let (is_new, multiple) = (dialog.mode == Mode::New, dialog.multiple);
        let list: Vec<AnyElement> = self
            .bug_menu_entries(cx)
            .into_iter()
            .enumerate()
            .map(|(ix, entry)| self.render_bug_menu_row(ix, entry, dialog, theme, cx))
            .collect();
        let bounds = dialog.trigger.get();
        let inside_trigger = dialog.trigger.clone();
        // The menu opens under its trigger with the list as tall as the
        // window leaves room for, or over it when there is more room there.
        let chrome = MENU_CHROME
            + if is_new { MENU_TOGGLE_HEIGHT } else { 0.0 }
            + if multiple { MENU_FOOTER_HEIGHT } else { 0.0 };
        let below = f32::from(viewport.height - bounds.bottom()) - MENU_MARGIN;
        let above = f32::from(bounds.top()) - MENU_MARGIN;
        let upward = below < chrome + MENU_LIST_MIN && above > below;
        let list_height =
            (if upward { above } else { below } - chrome).clamp(MENU_LIST_MIN, MENU_LIST_HEIGHT);
        let mut card = popover::popover_card(theme)
            .id("bug-projects-menu")
            .role(gpui::Role::Dialog)
            .aria_label("Projects")
            .track_focus(&dialog.menu_focus)
            .tab_group()
            .tab_stop(false)
            .w(px(f32::from(bounds.size.width).max(MENU_MIN_WIDTH)))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let Some(dialog) = this.hive.dialog.as_ref() else {
                    return;
                };
                let key = event.keystroke.key.as_str();
                let searching = dialog.search.focus_handle(cx).is_focused(window);
                if key == "escape" {
                    this.set_bug_menu_open(false, cx);
                } else if key == "tab" {
                    move_settings_focus(
                        &dialog.menu_focus,
                        &dialog.menu_end_focus,
                        event.keystroke.modifiers.shift,
                        window,
                        cx,
                    );
                } else if !searching || !this.bug_menu_key(key, cx) {
                    return;
                }
                cx.stop_propagation();
            }))
            // A press on the trigger is its own toggle.
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if !inside_trigger.get().contains(&event.position) {
                    this.set_bug_menu_open(false, cx);
                }
            }))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .gap(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        icon(icons::MAGNIFER)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::typography::ui_rems(13.0))
                            .child(dialog.search.clone()),
                    ),
            );
        // Editing lists the others a bug works in: always more than one.
        if is_new {
            let toggle = div()
                .id("bug-select-multiple")
                .debug_selector(|| "bug-select-multiple".into())
                .role(gpui::Role::Switch)
                .aria_label("Select multiple")
                .aria_toggled(multiple.into())
                .tab_index(0);
            card = card.child(
                focus_ring(toggle, theme, true)
                    .h(px(MENU_TOGGLE_HEIGHT))
                    .px(px(8.0))
                    .gap(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded(px(6.0))
                    .bg(crate::theme::ink(0.04))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text)
                            .child("Select multiple"),
                    )
                    .child(crate::settings::widgets::toggle_switch(
                        theme,
                        multiple,
                        "bug-select-multiple",
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_bug_multiple(!multiple, cx);
                    })),
            );
        }
        card = card.child(
            div()
                .id("bug-pick-list")
                .role(gpui::Role::ListBox)
                .aria_label("Projects")
                .max_h(px(list_height))
                .overflow_y_scroll()
                .track_scroll(&dialog.menu_scroll)
                .flex()
                .flex_col()
                .children(list),
        );
        if multiple {
            card = card.child(
                div()
                    .h(px(MENU_FOOTER_HEIGHT))
                    .flex()
                    .items_end()
                    .justify_end()
                    .child(
                        popover::btn_primary(theme, "Done")
                            .id("bug-pick-done")
                            .debug_selector(|| "bug-pick-done".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_bug_menu_open(false, cx);
                            })),
                    ),
            );
        }
        card = card.child(
            div()
                .id("bug-projects-menu-end")
                .track_focus(&dialog.menu_end_focus)
                .tab_index(0)
                .tab_stop(false),
        );
        // Over the dialog, whose own layer is 2.
        let (position, anchor) = if upward {
            (
                gpui::point(bounds.left(), bounds.top() - px(4.0)),
                gpui::Anchor::BottomLeft,
            )
        } else {
            (
                gpui::point(bounds.left(), bounds.bottom() + px(4.0)),
                gpui::Anchor::TopLeft,
            )
        };
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(position)
                    .anchor(anchor)
                    .snap_to_window_with_margin(px(8.0))
                    .child(div().occlude().child(card)),
            )
            .priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_skip_the_headings_and_go_round() {
        let row = |name: &'static str| {
            MenuEntry::Row(PickRow {
                pick: Pick::Project(name.into()),
                name: name.into(),
                note: None,
            })
        };
        let entries = [
            MenuEntry::Heading("Projects"),
            row("api"),
            row("web"),
            MenuEntry::Heading("GitHub"),
            MenuEntry::ConnectGitHub,
        ];
        let down = |at| step_entry(&entries, at, false);
        assert_eq!(
            [down(None), down(Some(1)), down(Some(2)), down(Some(4))],
            [Some(1), Some(2), Some(4), Some(1)]
        );
        assert_eq!(step_entry(&entries, None, true), Some(4));
        assert_eq!(step_entry(&entries, Some(4), true), Some(2));
        assert_eq!(
            step_entry(&[MenuEntry::Nothing("No projects yet")], None, false),
            None
        );
    }
}
