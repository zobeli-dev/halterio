//! Settings → Projects: the list of project folders on each device
//! ([`list`]), and a project's own settings when a row is opened. Its name (the engine's `renameSpace`, on the project's
//! representative checkout) and its icon: the automatic artwork, a bundled
//! glyph in a palette tone, or an image from disk
//! ([`crate::project_icon_overrides`]). And, on each device the project
//! has a checkout on, the account its sessions run on ([`accounts`], Q11).

mod accounts;
mod environment;
mod list;

pub use list::AddProject;
pub use list::CopyProject;

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_proto::Space;
use halterio_rpc::methods;

use super::widgets;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons;
use crate::popover;
use crate::project_icon_overrides::{self as overrides, ProjectIconChoice};
use crate::shell::project_icon::{PALETTE_LEN, ProjectIcons, palette_tone, seeded_tone};
use crate::state::AppState;
use crate::theme::Theme;

/// Nine glyph cells and their gaps a row, plus the grid inset, the card
/// inset and its border.
const ICON_MENU_WIDTH: f32 =
    9.0 * GLYPH_CELL + 8.0 * 2.0 + 2.0 * 8.0 + 2.0 * popover::CARD_INSET + 2.0;
const GLYPH_CELL: f32 = 32.0;
const SWATCH: f32 = 20.0;

/// One project as the page lists it.
struct ProjectRow {
    /// [`halterio_proto::view::project_key`]: what icon choices key by.
    key: String,
    /// The checkout whose name the project wears.
    representative: Space,
    /// The devices its checkouts are on.
    devices: Vec<String>,
    /// Its checkout on this computer (IM17's variables live there).
    local_space: Option<String>,
}

pub struct ProjectsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    /// A project's own settings are showing instead of the list.
    detail: bool,
    /// The picked project's key; `None` follows the first project.
    selected: Option<String>,
    /// The list's "Find a project" field.
    search: Entity<ComposerInput>,
    /// The ⋯ menu open on a list row (by space id), and which one.
    row_menu: popover::Popup<(String, list::RowMenuKind)>,
    rename: Option<list::RenameDialog>,
    /// The folder whose Remove… waits for confirmation.
    remove_confirm: Option<String>,
    /// Focus for the Remove project? dialog.
    confirm_focus: crate::confirm_dialog::ConfirmFocus,
    list_task: Option<Task<()>>,
    icons: ProjectIcons,
    icon_menu: popover::Popup<()>,
    name_input: Entity<ComposerInput>,
    /// The project whose name the input was last filled from.
    name_for: Option<String>,
    error: Option<String>,
    rename_task: Option<Task<()>>,
    /// The Accounts block's selects, per (device, agent).
    account_selects: std::collections::HashMap<
        (Option<String>, halterio_proto::HarnessId),
        widgets::SelectState,
    >,
    /// Devices whose account list this page asked for.
    accounts_requested: std::collections::HashSet<Option<String>>,
    pin_task: Option<Task<()>>,
    /// New worktrees and Variables (IM17, [`environment`]).
    environment: environment::EnvironmentState,
    _name_events: Subscription,
    _search_events: Subscription,
    _state_sub: Subscription,
}

impl ProjectsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| ComposerInput::new("Project name", cx).with_single_line());
        let name_events = cx.subscribe(&name_input, |page: &mut Self, _, event, cx| match event {
            ComposerInputEvent::Submitted => page.save_name(cx),
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        let search = cx.new(|cx| {
            ComposerInput::with_context("Find a project", "PaletteSearch", cx).with_single_line()
        });
        let search_events = Self::search_events(&search, cx);
        let state_sub = cx.observe(&state, |page: &mut Self, _, cx| {
            page.sync_name_input(cx);
            cx.notify();
        });
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            detail: false,
            selected: None,
            search,
            row_menu: popover::Popup::default(),
            rename: None,
            remove_confirm: None,
            confirm_focus: Default::default(),
            list_task: None,
            icons: ProjectIcons::default(),
            icon_menu: popover::Popup::default(),
            name_input,
            name_for: None,
            error: None,
            rename_task: None,
            account_selects: Default::default(),
            accounts_requested: Default::default(),
            pin_task: None,
            environment: Default::default(),
            _name_events: name_events,
            _search_events: search_events,
            _state_sub: state_sub,
        };
        page.sync_name_input(cx);
        page
    }

    /// Show the project that `space_id` belongs to (the sidebar's "Project
    /// settings…").
    pub fn select_space(&mut self, space_id: &str, cx: &mut Context<Self>) {
        let key = self
            .state
            .read(cx)
            .space_row(space_id)
            .map(halterio_proto::view::project_key);
        if let Some(key) = key {
            self.open_detail(key, cx);
        }
    }

    fn select_project(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.selected = key;
        self.error = None;
        self.close_menus(cx);
        self.sync_name_input(cx);
        cx.notify();
    }

    /// Fixtures: show the icon menu open.
    pub fn fixture_open_icon_menu(&mut self, cx: &mut Context<Self>) {
        self.icon_menu.open(());
        cx.notify();
    }

    /// Escape closes an open menu or dialog before it closes Settings, and a
    /// project's settings go back to the list.
    pub fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_list_on_escape(cx) {
            return true;
        }
        if self.icon_menu.is_open() {
            self.close_menus(cx);
            return true;
        }
        let open: Vec<_> = self
            .account_selects
            .iter()
            .filter(|(_, select)| select.is_open())
            .map(|(key, _)| key.clone())
            .collect();
        for key in &open {
            let key = key.clone();
            widgets::close_select(
                self,
                move |page: &mut Self| page.account_selects.entry(key.clone()).or_default(),
                cx,
            );
        }
        if !open.is_empty() {
            return true;
        }
        if self.detail {
            self.back_to_list(cx);
            return true;
        }
        false
    }

    fn projects(&self, cx: &Context<Self>) -> Vec<ProjectRow> {
        let state = self.state.read(cx);
        state
            .projects()
            .into_iter()
            .map(|members| ProjectRow {
                key: halterio_proto::view::project_key(members[0]),
                representative: state.representative_space(members[0]).clone(),
                devices: members
                    .iter()
                    .map(|space| space.device_id.clone())
                    .collect(),
                local_space: members
                    .iter()
                    .find(|space| {
                        state.local_device_id.as_deref() == Some(space.device_id.as_str())
                    })
                    .map(|space| space.id.clone()),
            })
            .collect()
    }

    fn current(&self, cx: &Context<Self>) -> Option<ProjectRow> {
        let mut projects = self.projects(cx);
        let ix = self
            .selected
            .as_ref()
            .and_then(|key| projects.iter().position(|row| &row.key == key))
            .unwrap_or(0);
        (ix < projects.len()).then(|| projects.swap_remove(ix))
    }

    /// Refill the name field when the page moves to another project. Edits
    /// in progress survive unrelated state updates.
    fn sync_name_input(&mut self, cx: &mut Context<Self>) {
        let current = self.current(cx);
        let key = current.as_ref().map(|row| row.key.clone());
        if key == self.name_for {
            return;
        }
        let name = current
            .map(|row| row.representative.display_name().to_string())
            .unwrap_or_default();
        self.name_input
            .update(cx, |input, cx| input.set_text(name, cx));
        self.name_for = key;
    }

    fn name_edited(&self, current: &ProjectRow, cx: &Context<Self>) -> Option<String> {
        let name = self.name_input.read(cx).text().trim().to_string();
        (!name.is_empty() && name != current.representative.display_name()).then_some(name)
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.current(cx) else {
            return;
        };
        let Some(name) = self.name_edited(&current, cx) else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        let params = serde_json::json!({
            "op": "renameSpace",
            "spaceId": current.representative.id,
            "name": name,
        });
        self.rename_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(error) = result {
                    page.error = Some(crate::user_error::rpc("rename the project", &error));
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle_icon_menu(&mut self, cx: &mut Context<Self>) {
        if self.icon_menu.take_press_was_open() || self.icon_menu.is_open() {
            self.close_menus(cx);
        } else {
            self.icon_menu.open(());
            cx.notify();
        }
    }

    /// Close the detail's icon menu and any list row's menu.
    fn close_menus(&mut self, cx: &mut Context<Self>) {
        if self.icon_menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.icon_menu);
        }
        if self.row_menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.row_menu);
        }
        cx.notify();
    }

    fn apply(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.error = result.err();
        cx.notify();
    }

    fn pick_glyph(&mut self, key: &str, glyph: &str, tone: Option<usize>, cx: &mut Context<Self>) {
        let result = overrides::set_glyph(key, glyph, tone, cx);
        self.apply(result, cx);
    }

    /// A tone applies to the chosen glyph, or to the first glyph when the
    /// project has none yet.
    fn pick_tone(&mut self, key: &str, tone: Option<usize>, cx: &mut Context<Self>) {
        let glyph = match overrides::choice(key, cx) {
            Some(ProjectIconChoice::Glyph { glyph, .. }) => glyph,
            _ => overrides::GLYPHS[0].id.to_string(),
        };
        self.pick_glyph(key, &glyph, tone, cx);
    }

    fn reset_icon(&mut self, key: &str, cx: &mut Context<Self>) {
        let result = overrides::reset(key, cx);
        self.apply(result, cx);
    }

    fn choose_file(&mut self, key: String, cx: &mut Context<Self>) {
        self.close_menus(cx);
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose project icon".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update(cx, |page, cx| {
                let result = overrides::set_image(&key, &path, cx);
                page.apply(result, cx);
            });
        })
        .detach();
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// The detail's header: back to the list, then the project's name.
    fn render_detail_header(
        &mut self,
        theme: &Theme,
        current: &ProjectRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.0))
            .child(
                widgets::action_button(theme, widgets::ActionTone::Quiet)
                    .id("projects-back")
                    .min_h(px(26.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label("Back to projects")
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|page, _, _, cx| page.back_to_list(cx)))
                    .ml(px(2.0))
                    .child(
                        icons::icon(icons::ALT_ARROW_LEFT)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .child("Projects"),
            )
            .child(widgets::page_header(
                theme,
                current.representative.display_name(),
                None,
            ))
            .into_any_element()
    }

    fn render_name_row(
        &mut self,
        theme: &Theme,
        current: &ProjectRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let edited = self.name_edited(current, cx).is_some();
        widgets::card_row(theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, "Name"))
                    .child(widgets::meta_line(
                        theme,
                        vec![
                            div()
                                .child("The project’s name in the sidebar and session lists.")
                                .into_any_element(),
                        ],
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(240.0)).child(popover::dialog_field(
                        self.name_input.clone().into_any_element(),
                    )))
                    .when(edited, |row| {
                        row.child(
                            widgets::text_action(theme, widgets::ActionTone::Solid, "Save")
                                .id("projects-name-save")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(|page, _, _, cx| page.save_name(cx))),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_icon_row(
        &mut self,
        theme: &Theme,
        current: &ProjectRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = current.key.clone();
        let choice = overrides::choice(&key, cx);
        let summary: SharedString = match &choice {
            None => "Automatic: the repository’s favicon, else its initial.".into(),
            Some(ProjectIconChoice::Glyph { glyph, .. }) => match overrides::glyph(glyph) {
                Some(glyph) => format!("Icon: {}", glyph.label).into(),
                None => "Automatic".into(),
            },
            Some(ProjectIconChoice::Image { name, .. }) => format!("Image: {name}").into(),
        };
        let preview = div().flex_none().size(px(28.0)).child(self.icons.render(
            &self.state,
            Some(&current.representative),
            None,
            false,
            cx,
        ));
        let open = self.icon_menu.is_open();
        let mut choose_icon = widgets::action_button(theme, widgets::ActionTone::Filled)
            .id("projects-choose-icon")
            .relative()
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|page, _, _, _| page.icon_menu.note_trigger_press()),
            )
            .on_click(cx.listener(|page, _, _, cx| page.toggle_icon_menu(cx)))
            .child("Choose icon");
        if self.icon_menu.get().is_some() {
            let menu =
                self.render_icon_menu(theme, &key, &choice, &current.representative.path, cx);
            choose_icon = choose_icon.child(widgets::dropdown(
                "projects-icon-menu",
                menu,
                self.icon_menu.closing_since(),
                widgets::SELECT_HEIGHT,
            ));
        }
        let file_key = key.clone();
        let reset_key = key.clone();
        widgets::card_row(theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, "Project icon"))
                    .child(widgets::meta_line(
                        theme,
                        vec![div().child(summary).into_any_element()],
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(preview)
                    .child(choose_icon)
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Choose file")
                            .id("projects-choose-file")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.choose_file(file_key.clone(), cx)
                            })),
                    )
                    .when(choice.is_some(), |row| {
                        row.child(
                            widgets::action_button(theme, widgets::ActionTone::Quiet)
                                .id("projects-reset-icon")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .aria_label("Use the automatic icon")
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.reset_icon(&reset_key, cx)
                                }))
                                .child(
                                    icons::icon(icons::RESTART)
                                        .size(px(14.0))
                                        .text_color(theme.text_muted),
                                )
                                .child("Reset"),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Tone swatches over the glyph grid. The first swatch is the project's
    /// own seeded tone.
    fn render_icon_menu(
        &mut self,
        theme: &Theme,
        key: &str,
        choice: &Option<ProjectIconChoice>,
        seed: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = &theme.for_popup();
        let (chosen_glyph, chosen_tone) = match choice {
            Some(ProjectIconChoice::Glyph { glyph, tone }) => (Some(glyph.as_str()), *tone),
            _ => (None, None),
        };
        let seeded = seeded_tone(seed);
        let ink = palette_tone(chosen_tone.unwrap_or(seeded), theme);
        let swatch = |id: SharedString, tone: Option<usize>, label: SharedString| {
            let color = palette_tone(tone.unwrap_or(seeded), theme);
            let selected = chosen_glyph.is_some() && chosen_tone == tone;
            let key = key.to_string();
            div()
                .id(id)
                .size(px(SWATCH + 6.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if selected {
                    theme.text
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .tab_index(0)
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .tooltip(widgets::text_tooltip(label))
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.pick_tone(&key, tone, cx)
                }))
                .child(
                    // The project's own tone reads as a ring around a dot.
                    div().size(px(SWATCH)).rounded_full().map(|dot| match tone {
                        Some(_) => dot.bg(color),
                        None => dot
                            .border_2()
                            .border_color(color)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(6.0)).rounded_full().bg(color)),
                    }),
                )
        };
        let swatches = div()
            .px(px(8.0))
            .pb(px(4.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(4.0))
            .child(swatch(
                "projects-tone-auto".into(),
                None,
                "Project color".into(),
            ))
            .children((0..PALETTE_LEN).map(|tone| {
                swatch(
                    format!("projects-tone-{tone}").into(),
                    Some(tone),
                    format!("Color {}", tone + 1).into(),
                )
            }));
        // Scrolls when a short window caps the menu's height.
        let glyphs = div()
            .id("projects-glyph-grid")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.0))
            .pb(px(8.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(2.0))
            .children(overrides::GLYPHS.iter().map(|glyph| {
                let selected = chosen_glyph == Some(glyph.id);
                let key = key.to_string();
                div()
                    .id(SharedString::from(format!("projects-glyph-{}", glyph.id)))
                    .size(px(GLYPH_CELL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(glyph.label)
                    .when(selected, |cell| cell.bg(ink.opacity(0.18)))
                    .hover(|cell| cell.bg(theme.glass_hover()))
                    .tooltip(widgets::text_tooltip(glyph.label))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.pick_glyph(&key, glyph.id, chosen_tone, cx);
                        page.close_menus(cx);
                    }))
                    .child(icons::icon(glyph.path).size(px(18.0)).text_color(ink))
            }));
        widgets::select_menu(theme)
            .w(px(ICON_MENU_WIDTH))
            .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_menus(cx)))
            .child(popover::menu_heading(theme, "Color"))
            .child(swatches)
            .child(popover::menu_heading(theme, "Icon"))
            .child(glyphs)
    }
}

impl popover::ScrollRailHost for ProjectsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for ProjectsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let mut column = widgets::page_column();
        // A project that went away while open falls back to the list.
        let current = self.detail.then(|| self.current(cx)).flatten();
        match current {
            None => column = self.render_list(&theme, column, cx),
            Some(current) => {
                let header = self.render_detail_header(&theme, &current, cx);
                let name = self.render_name_row(&theme, &current, cx);
                let icon = self.render_icon_row(&theme, &current, cx);
                let accounts = self.render_accounts(&theme, &current, cx);
                let environment = self.render_environment(&theme, &current, cx);
                column = column
                    .child(header)
                    .child(widgets::section_card(&theme).child(name).child(icon))
                    .children(accounts)
                    .children(environment);
            }
        }
        if let Some(error) = self.error.clone() {
            column = column.child(widgets::error_strip(&theme, error));
        }

        let dialog = self.render_list_dialogs(window, cx);
        let scrollbar = popover::rail(self, "projects-page-scrollbar", &theme, cx);
        div()
            .id("projects-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("projects-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}
