//! Settings → Projects, the list: every project folder, grouped by the
//! device it is on (this one first), with a search field and Add project.
//! A row's ⋯ menu renames the project, changes its icon, shows the folder in
//! the file manager (this device only) and removes the folder's project.
//! Clicking a row opens that project's own settings (the page's detail).

use gpui::{AnyElement, Context, Focusable as _, SharedString, Window, div, prelude::*, px};
use halterio_proto::Space;
use halterio_rpc::methods;

use super::ProjectsPage;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons;
use crate::popover;
use crate::project_icon_overrides::{self as overrides};
use crate::settings::widgets;
use crate::theme::Theme;

/// The page asks the shell, which owns the new-project picker, to open it.
pub struct AddProject;

impl gpui::EventEmitter<AddProject> for ProjectsPage {}

/// A row's "Copy to another computer…" (T14): the shell opens the picker in
/// copy mode (`shell/copy_project.rs`).
pub struct CopyProject {
    pub space_id: String,
}

impl gpui::EventEmitter<CopyProject> for ProjectsPage {}

/// Which menu a row's ⋯ button has open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowMenuKind {
    Actions,
    Icon,
}

/// The rename dialog the list opens.
pub(super) struct RenameDialog {
    /// The checkout that speaks for the project (its name is the project's).
    space_id: String,
    input: gpui::Entity<ComposerInput>,
    focus_pending: bool,
    _events: gpui::Subscription,
}

/// One folder row: a checkout of a project on one device.
#[derive(Clone)]
pub(super) struct FolderRow {
    pub(super) space: Space,
    /// [`halterio_proto::view::project_key`].
    pub(super) key: String,
    /// The project's name (its representative checkout's).
    pub(super) name: String,
    /// Non-archived sessions in this folder.
    pub(super) sessions: usize,
}

/// The rows on one device.
pub(super) struct DeviceGroup {
    pub(super) device_id: String,
    pub(super) name: String,
    pub(super) local: bool,
    pub(super) offline: bool,
    pub(super) rows: Vec<FolderRow>,
}

/// Whether `query` (already trimmed) finds a row by name or folder path.
/// Case-insensitive. Pure.
pub(super) fn row_matches(query: &str, name: &str, path: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let query = query.to_lowercase();
    name.to_lowercase().contains(&query) || path.to_lowercase().contains(&query)
}

/// Group rows by device: this device first, then by device name; rows by
/// project name, then path. `device` names a device and says whether it is
/// offline. Pure.
pub(super) fn group_rows(
    rows: Vec<FolderRow>,
    local: Option<&str>,
    device: impl Fn(&str) -> (String, bool),
) -> Vec<DeviceGroup> {
    let mut groups: Vec<DeviceGroup> = Vec::new();
    for row in rows {
        match groups
            .iter_mut()
            .find(|group| group.device_id == row.space.device_id)
        {
            Some(group) => group.rows.push(row),
            None => {
                let device_id = row.space.device_id.clone();
                let (name, offline) = device(&device_id);
                groups.push(DeviceGroup {
                    local: local == Some(device_id.as_str()),
                    device_id,
                    name,
                    offline,
                    rows: vec![row],
                });
            }
        }
    }
    groups.sort_by_key(|group| {
        (
            !group.local,
            group.name.to_lowercase(),
            group.device_id.clone(),
        )
    });
    for group in &mut groups {
        group.rows.sort_by_key(|row| {
            (
                row.name.to_lowercase(),
                row.space.path.clone(),
                row.space.id.clone(),
            )
        });
    }
    groups
}

fn sessions_label(count: usize) -> String {
    match count {
        0 => "No sessions".into(),
        1 => "1 session".into(),
        n => format!("{n} sessions"),
    }
}

impl ProjectsPage {
    pub(super) fn search_events(
        search: &gpui::Entity<ComposerInput>,
        cx: &mut Context<Self>,
    ) -> gpui::Subscription {
        cx.subscribe(search, |_: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                cx.notify();
            }
        })
    }

    /// The folder groups the list shows, filtered by the search field.
    fn groups(&self, cx: &Context<Self>) -> Vec<DeviceGroup> {
        let query = self.search.read(cx).text().trim().to_string();
        let state = self.state.read(cx);
        let now = chrono::Utc::now();
        let rows = state
            .spaces
            .iter()
            .filter_map(|space| {
                let name = state.representative_space(space).display_name().to_string();
                row_matches(&query, &name, &space.path).then(|| FolderRow {
                    key: halterio_proto::view::project_key(space),
                    name,
                    sessions: state.chats_in_space(&space.id).len(),
                    space: space.clone(),
                })
            })
            .collect();
        group_rows(rows, state.local_device_id.as_deref(), |device| {
            (
                state
                    .device_name(device)
                    .unwrap_or("Unknown device")
                    .to_string(),
                !state.device_online(device, now),
            )
        })
    }

    /// Open the project's own settings.
    pub(super) fn open_detail(&mut self, key: String, cx: &mut Context<Self>) {
        self.close_menus(cx);
        self.detail = true;
        self.select_project(Some(key), cx);
        self.scroll.reset();
    }

    pub(super) fn back_to_list(&mut self, cx: &mut Context<Self>) {
        self.close_menus(cx);
        self.detail = false;
        self.error = None;
        self.scroll.reset();
        cx.notify();
    }

    fn toggle_row_menu(&mut self, space_id: String, cx: &mut Context<Self>) {
        let was_open = self.row_menu.take_press_was_open()
            || self
                .row_menu
                .as_open()
                .is_some_and(|(open, _)| *open == space_id);
        if was_open {
            self.close_menus(cx);
        } else {
            self.row_menu.open((space_id, RowMenuKind::Actions));
            cx.notify();
        }
    }

    fn open_rename(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.close_menus(cx);
        let (representative, name) = {
            let state = self.state.read(cx);
            let Some(space) = state.space_row(&space_id) else {
                return;
            };
            let representative = state.representative_space(space);
            (
                representative.id.clone(),
                representative.display_name().to_string(),
            )
        };
        let input = cx.new(|cx| ComposerInput::new("Project name", cx).with_single_line());
        input.update(cx, |input, cx| input.set_text(name, cx));
        let events = cx.subscribe(&input, |page: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                page.submit_rename(cx);
            }
        });
        self.rename = Some(RenameDialog {
            space_id: representative,
            input,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.rename.take() else {
            return;
        };
        cx.notify();
        let name = dialog.input.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.mutate(
            serde_json::json!({ "op": "renameSpace", "spaceId": dialog.space_id, "name": name }),
            "rename the project",
            cx,
        );
    }

    fn remove(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.remove_confirm = None;
        cx.notify();
        // Its sessions go to Recently deleted first; the toast has Undo.
        crate::project_removal::remove_project(&self.state, &space_id, cx);
    }

    fn mutate(&mut self, params: serde_json::Value, what: &'static str, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.error = None;
        self.list_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(error) = result {
                    page.error = Some(crate::user_error::rpc(what, &error));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Escape closes the list's dialogs and menus first.
    pub(super) fn dismiss_list_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.rename.take().is_some() || self.remove_confirm.take().is_some() {
            cx.notify();
            return true;
        }
        if self.row_menu.is_open() {
            self.close_menus(cx);
            return true;
        }
        false
    }

    /// Fixtures: open a row's menu (`icon`: its icon menu), the rename
    /// dialog or the remove confirmation on `space_id`, or type a search.
    pub fn fixture_list(&mut self, open: &str, space_id: &str, cx: &mut Context<Self>) {
        match open {
            "menu" => self
                .row_menu
                .open((space_id.to_string(), RowMenuKind::Actions)),
            "icon" => self
                .row_menu
                .open((space_id.to_string(), RowMenuKind::Icon)),
            "rename" => self.open_rename(space_id.to_string(), cx),
            "remove" => self.remove_confirm = Some(space_id.to_string()),
            query => self
                .search
                .update(cx, |input, cx| input.set_text(query.to_string(), cx)),
        }
        cx.notify();
    }

    pub(super) fn render_list(
        &mut self,
        theme: &Theme,
        column: gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .child(widgets::page_header(theme, "Projects", None))
                    .child(widgets::page_subtitle(
                        theme,
                        "The folders your sessions work in, on each of your devices.",
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.render_search(theme))
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Solid, "Add project")
                            .id("projects-add")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddProject))),
                    ),
            );
        let mut column = column.child(header);
        let groups = self.groups(cx);
        if groups.is_empty() {
            let query = self.search.read(cx).text().trim().to_string();
            let (title, copy): (SharedString, SharedString) = if query.is_empty() {
                (
                    "No projects yet".into(),
                    "Add a project to start sessions in its folder.".into(),
                )
            } else {
                (
                    "No matching projects".into(),
                    format!("Nothing is named “{query}” or in a folder like it.").into(),
                )
            };
            return column.child(
                widgets::section_card(theme).child(
                    widgets::card_row(theme, true).child(
                        div()
                            .flex_1()
                            .child(widgets::row_title(theme, title))
                            .child(widgets::meta_line(
                                theme,
                                vec![div().child(copy).into_any_element()],
                            )),
                    ),
                ),
            );
        }
        for group in groups {
            column = column.child(self.render_group(theme, group, cx));
        }
        column
    }

    fn render_search(&self, theme: &Theme) -> AnyElement {
        div()
            .w(px(240.0))
            .h(px(32.0))
            .px(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(widgets::block_fill(theme))
            .text_size(crate::typography::ui_rems(13.0))
            .child(
                icons::icon(icons::MAGNIFER)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.search.clone().into_any_element()),
            )
            .into_any_element()
    }

    fn render_group(
        &mut self,
        theme: &Theme,
        group: DeviceGroup,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(widgets::section_label(theme, group.name.clone()))
            .when(group.local, |el| {
                el.child(widgets::badge(theme, "This device"))
            })
            .when(!group.local && group.offline, |el| {
                el.child(widgets::badge(theme, "Offline"))
            });
        let mut card = widgets::section_card(theme).mt_0();
        for (ix, row) in group.rows.iter().enumerate() {
            card = card.child(self.render_row(theme, row, ix == 0, group.local, cx));
        }
        div()
            .mt(px(28.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(label)
            .child(card)
            .into_any_element()
    }

    fn render_row(
        &mut self,
        theme: &Theme,
        row: &FolderRow,
        first: bool,
        local: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let space_id = row.space.id.clone();
        let icon = div().flex_none().size(px(28.0)).child(self.icons.render(
            &self.state,
            Some(&row.space),
            None,
            false,
            cx,
        ));
        let text = div()
            .flex_1()
            .min_w_0()
            .child(widgets::row_title(theme, row.name.clone()).truncate())
            .child(widgets::meta_line(
                theme,
                vec![
                    div()
                        .whitespace_nowrap()
                        .child(sessions_label(row.sessions))
                        .into_any_element(),
                    div()
                        .truncate()
                        .child(SharedString::from(row.space.path.clone()))
                        .into_any_element(),
                ],
            ));
        let menu = self
            .row_menu
            .get()
            .filter(|(open, _)| *open == space_id)
            .map(|(_, kind)| *kind);
        let open = menu.is_some() && self.row_menu.is_open();
        let press_id = space_id.clone();
        let click_id = space_id.clone();
        let mut dots = div()
            .id(SharedString::from(format!("projects-row-menu-{space_id}")))
            .relative()
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label("Project actions")
            .aria_expanded(open)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .when(open, |el| el.bg(theme.glass_hover()))
            .hover(|s| s.bg(theme.glass_hover()))
            .tooltip(widgets::text_tooltip("More"))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |page, _, _, cx| {
                    page.row_menu
                        .note_trigger_press_matching(|(open, _)| *open == press_id);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                page.toggle_row_menu(click_id.clone(), cx);
            }))
            .child(
                icons::icon(icons::MORE_HORIZONTAL)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            );
        if let Some(kind) = menu {
            let content = match kind {
                RowMenuKind::Actions => self.render_row_menu(theme, row, local, cx),
                RowMenuKind::Icon => self.render_row_icon_menu(theme, row, cx),
            };
            dots = dots.child(widgets::dropdown(
                SharedString::from(format!("projects-row-dropdown-{space_id}")),
                content,
                self.row_menu.closing_since(),
                28.0,
            ));
        }
        let key = row.key.clone();
        div()
            .id(SharedString::from(format!("projects-row-{space_id}")))
            .cursor_pointer()
            .hover(|s| s.bg(theme.wash(0.03)))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("{} settings", row.name)))
            .on_click(cx.listener(move |page, _, _, cx| page.open_detail(key.clone(), cx)))
            .child(
                widgets::card_row(theme, first)
                    .flex_nowrap()
                    .gap(px(12.0))
                    .child(icon)
                    .child(text)
                    .child(dots),
            )
            .into_any_element()
    }

    fn render_row_menu(
        &mut self,
        theme: &Theme,
        row: &FolderRow,
        local: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = &theme.for_popup();
        let space_id = row.space.id.clone();
        let item = |id: &str, glyph: &'static str, label: SharedString, danger: bool| {
            let tint = if danger {
                theme.danger
            } else {
                theme.text_muted
            };
            popover::menu_row(theme, false, format!("projects-row-{id}-{space_id}"))
                .id(SharedString::from(format!("projects-row-{id}")))
                .role(gpui::Role::MenuItem)
                .when(danger, |el| el.text_color(theme.danger))
                .child(icons::icon(glyph).size(px(16.0)).text_color(tint))
                .child(label)
        };
        let rename_id = space_id.clone();
        let icon_id = space_id.clone();
        let remove_id = space_id.clone();
        let copy_id = space_id.clone();
        // Not a Cloud project or a Cloud computer's folder (T14).
        let copyable = {
            let state = self.state.read(cx);
            let device = &row.space.device_id;
            !halterio_proto::is_cloud_device(device, "")
                && !state.is_cloud_computer(device)
                && state
                    .devices
                    .iter()
                    .find(|d| &d.id == device)
                    .is_some_and(|d| !crate::cloud::is_cloud(d) && !crate::cloud::is_cloud_account(d))
        };
        let path = std::path::PathBuf::from(&row.space.path);
        let file_manager = crate::external_apps::OpenApp::FileManager.label();
        widgets::select_menu(theme)
            .w(px(210.0))
            .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_menus(cx)))
            .child(
                item("rename", icons::PEN, "Rename…".into(), false).on_click(cx.listener(
                    move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.open_rename(rename_id.clone(), cx);
                    },
                )),
            )
            .child(
                item("icon", icons::PALETTE, "Change icon…".into(), false).on_click(cx.listener(
                    move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.row_menu.open((icon_id.clone(), RowMenuKind::Icon));
                        cx.notify();
                    },
                )),
            )
            // The folder is only reachable here on this device.
            .when(local, |menu| {
                menu.child(
                    item(
                        "reveal",
                        icons::FOLDER,
                        format!("Show in {file_manager}").into(),
                        false,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.close_menus(cx);
                        cx.reveal_path(&path);
                    })),
                )
            })
            .when(copyable, |menu| {
                menu.child(
                    item("copy", icons::COPY, "Copy to another computer…".into(), false)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.close_menus(cx);
                            cx.emit(CopyProject {
                                space_id: copy_id.clone(),
                            });
                        })),
                )
            })
            .child(popover::menu_separator())
            .child(
                item(
                    "remove",
                    icons::TRASH_BIN_MINIMALISTIC,
                    "Remove…".into(),
                    true,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.close_menus(cx);
                    page.remove_confirm = Some(remove_id.clone());
                    cx.notify();
                })),
            )
    }

    /// The detail page's icon menu, plus an image from disk and the
    /// automatic icon, which the detail page has as buttons of their own.
    fn render_row_icon_menu(
        &mut self,
        theme: &Theme,
        row: &FolderRow,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let key = row.key.clone();
        let choice = overrides::choice(&key, cx);
        let seed = self
            .state
            .read(cx)
            .representative_space(&row.space)
            .path
            .clone();
        let menu = self.render_icon_menu(theme, &key, &choice, &seed, cx);
        let popup = &theme.for_popup();
        let file_key = key.clone();
        let reset_key = key.clone();
        menu.child(popover::menu_separator())
            .child(
                popover::menu_row(popup, false, "projects-row-icon-file")
                    .id("projects-row-icon-file")
                    .mx(px(4.0))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.choose_file(file_key.clone(), cx);
                    }))
                    .child(
                        icons::icon(icons::GALLERY)
                            .size(px(16.0))
                            .text_color(popup.text_muted),
                    )
                    .child("Choose image…"),
            )
            .when(choice.is_some(), |menu| {
                menu.child(
                    popover::menu_row(popup, false, "projects-row-icon-reset")
                        .id("projects-row-icon-reset")
                        .mx(px(4.0))
                        .mb(px(4.0))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.close_menus(cx);
                            page.reset_icon(&reset_key, cx);
                        }))
                        .child(
                            icons::icon(icons::RESTART)
                                .size(px(16.0))
                                .text_color(popup.text_muted),
                        )
                        .child("Use the automatic icon"),
                )
            })
    }

    /// The rename dialog or the remove confirmation, over the page.
    pub(super) fn render_list_dialogs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let viewport = window.viewport_size();
        if let Some(dialog) = &mut self.rename {
            if std::mem::take(&mut dialog.focus_pending) {
                window.focus(&dialog.input.focus_handle(cx), cx);
            }
            let input = dialog.input.clone();
            let card = popover::dialog_card(&theme)
                .id("rename-project-card")
                .role(gpui::Role::Dialog)
                .aria_label("Rename project")
                .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        page.rename = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(popover::dialog_title(&theme, "Rename project"))
                .child(
                    div()
                        .mt(px(12.0))
                        .child(popover::dialog_field(input.into_any_element())),
                )
                .child(dialog_buttons(
                    &theme,
                    ("rename-project-cancel", "Cancel"),
                    widgets::text_action(&theme, widgets::ActionTone::Solid, "Rename")
                        .id("rename-project-save")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| page.submit_rename(cx))),
                    cx,
                ))
                .into_any_element();
            return Some(popover::modal("rename-project-dialog", viewport, card));
        }
        let space_id = self.remove_confirm.clone()?;
        let copy = {
            let state = self.state.read(cx);
            let space = state.space_row(&space_id);
            let name = space
                .map(|s| state.representative_space(s).display_name().to_string())
                .unwrap_or_else(|| "this project".into());
            let device = space
                .and_then(|s| state.device_name(&s.device_id))
                .unwrap_or("its device")
                .to_string();
            crate::project_removal::dialog_body(&name, &device, state.chats_in_space(&space_id).len())
        };
        let dialog = crate::confirm_dialog::ConfirmDialog {
            id: "remove-project",
            title: "Remove project?".into(),
            body: copy.into(),
            confirm: "Remove".into(),
            tone: crate::confirm_dialog::ConfirmTone::Danger,
        };
        let mut focus = std::mem::take(&mut self.confirm_focus);
        let overlay = crate::confirm_dialog::confirm_dialog(
            dialog,
            &mut focus,
            viewport,
            &theme,
            window,
            cx,
            move |page: &mut ProjectsPage, cx| page.remove(space_id.clone(), cx),
            |page: &mut ProjectsPage, cx| {
                page.remove_confirm = None;
                cx.notify();
            },
        );
        self.confirm_focus = focus;
        Some(overlay)
    }
}

/// Cancel (which closes either dialog), then the dialog's own action.
fn dialog_buttons(
    theme: &Theme,
    (cancel_id, cancel): (&'static str, &'static str),
    action: impl IntoElement,
    cx: &mut Context<ProjectsPage>,
) -> gpui::Div {
    div()
        .mt(px(16.0))
        .flex()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .child(
            widgets::text_action(theme, widgets::ActionTone::Quiet, cancel)
                .id(cancel_id)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(|page, _, _, cx| {
                    page.rename = None;
                    page.remove_confirm = None;
                    cx.notify();
                })),
        )
        .child(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, device: &str, name: &str, path: &str) -> FolderRow {
        FolderRow {
            space: serde_json::from_value(serde_json::json!({
                "id": id,
                "deviceId": device,
                "path": path,
                "createdAt": "2026-09-08T00:00:00Z",
            }))
            .unwrap(),
            key: id.into(),
            name: name.into(),
            sessions: 0,
        }
    }

    #[test]
    fn search_finds_names_and_folders_ignoring_case() {
        assert!(row_matches("", "anything", "/x"));
        assert!(row_matches("BACK", "backend", "/projects/backend"));
        assert!(row_matches("gitsources", "web", "/Users/me/GitSources/web"));
        assert!(!row_matches("mobile", "backend", "/projects/backend"));
    }

    #[test]
    fn this_device_comes_first_then_devices_and_rows_by_name() {
        let groups = group_rows(
            vec![
                row("a", "zeta", "website", "/w"),
                row("b", "local", "fieldnotes", "/f"),
                row("c", "alpha", "backend", "/b"),
                row("d", "local", "Backend", "/b"),
            ],
            Some("local"),
            |device| (device.to_string(), device == "zeta"),
        );
        let order: Vec<_> = groups
            .iter()
            .map(|group| (group.device_id.as_str(), group.local, group.offline))
            .collect();
        assert_eq!(
            order,
            [
                ("local", true, false),
                ("alpha", false, false),
                ("zeta", false, true)
            ]
        );
        let local: Vec<_> = groups[0].rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(local, ["Backend", "fieldnotes"]);
    }
}
