//! The bug dialog (docs/design/hive.md §4): what a bug is for, its face and
//! name, and the projects it works in. It makes a new bug, turns the open
//! session into one, or edits one. Here are its rules and what it sends;
//! [`panes`] draws it, with [`templates`], [`look`] and [`projects`].
//!
//! Nobody picks a computer. With Halterio Cloud on, a new bug lives on the
//! Cloud computer, so every device reaches it; without it, on the computer
//! that holds its first project, this one when it can ([`plan_new_bug`]).
//!
//! Projects are picked from a menu like the composer's project picker: a
//! search field, the projects (one row for every checkout of a repository),
//! then the GitHub repositories Cloud reaches that no project covers yet.
//! "Select multiple" lets a bug work in several.

use super::*;
use halterio_proto::Space;
use halterio_proto::hive::{MAX_EXTRA_SPACES, bug};
use halterio_proto::view::project_key;
use std::cell::Cell;
use std::rc::Rc;

mod look;
mod naming;
mod panes;
mod projects;
mod templates;

pub(super) use look::focus_ring;
use templates::Start;

/// A name is a session title: the sidebar's own limit.
const MAX_NAME_CHARS: usize = 120;

#[derive(Clone, PartialEq)]
pub(super) enum Mode {
    New,
    /// The open session joins the Hive.
    Adopt(String),
    Edit(String),
}

/// What the menu lists and a bug works in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Pick {
    /// Every checkout of one repository, on any computer
    /// ([`project_key`]).
    Project(String),
    /// A GitHub repository no project covers yet, `owner/name`.
    Repo(String),
}

/// One row of the menu.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PickRow {
    pub pick: Pick,
    pub name: SharedString,
    /// Where the project is, when it isn't on this computer.
    pub note: Option<SharedString>,
}

/// Where the keyboard goes on the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusOn {
    /// What the dialog starts from: a new bug's job, else the name.
    First,
    Name,
    /// The projects trigger.
    Projects,
    /// The same, once its menu closed: unless a press already took the
    /// keyboard elsewhere in the dialog.
    MenuClosed,
    Search,
}

pub(in crate::shell) struct BugDialog {
    mode: Mode,
    species: Species,
    /// The face it opened with, and the colour ([`look::hue_to_send`]).
    opened_species: Species,
    hue: Option<u16>,
    opened_hue: Option<u16>,
    input: Entity<ComposerInput>,
    /// The name the dialog gave itself ([`naming`]); once the field holds
    /// anything else it is the person's.
    name_default: String,
    name_edited: bool,
    /// What it is for (H6), optional: one line the row keeps.
    purpose: Entity<ComposerInput>,
    /// The purpose the field opened with, cleaned ([`purpose_to_send`]).
    opened_purpose: String,
    /// The picked projects, in the order picked. New: the bug's session
    /// starts in the first one it can. Adopt and Edit: the others it works in.
    picks: Vec<Pick>,
    /// Projects a bug already lists that this view doesn't know: kept as
    /// they are when it is saved.
    kept_space_ids: Vec<String>,
    /// "Select multiple" is on.
    multiple: bool,
    menu_open: bool,
    search: Entity<ComposerInput>,
    /// Where the trigger was painted: the menu opens under it.
    trigger: Rc<Cell<gpui::Bounds<Pixels>>>,
    /// The menu's row the arrows are on, and its list's scroll.
    menu_active: Option<usize>,
    menu_scroll: gpui::ScrollHandle,
    /// What a new bug starts from (H7, [`templates`]): `None` is "Blank".
    template: Option<Start>,
    list_scroll: gpui::ScrollHandle,
    /// The picked template's row, to bring into view on the next frame.
    reveal: Option<usize>,
    /// Opened by "New bug": closed unmade, what was typed waits there.
    keeps_draft: bool,
    /// The session being made, while its calls run.
    creating: Option<String>,
    error: Option<SharedString>,
    focus_pending: Option<FocusOn>,
    /// The card and its last stop: Tab stays between them.
    root_focus: FocusHandle,
    end_focus: FocusHandle,
    menu_focus: FocusHandle,
    menu_end_focus: FocusHandle,
    /// The dialog's own tab stops.
    list_focus: FocusHandle,
    faces_focus: FocusHandle,
    hues_focus: FocusHandle,
    trigger_focus: FocusHandle,
    _events: [Subscription; 3],
}

/// What an Edit or Add sends as `purpose` on `setHiveBug` (H6), from the
/// field as it opened and as it is now (both cleaned) and the row's now.
/// - Changed by the person: sent; `""` clears it.
/// - Untouched and empty: left out, so a Save never wipes a purpose this view
///   hasn't heard of (a lead's, on a host with its own registry) or one a
///   lead saved while the dialog was open.
/// - Untouched and still the row's: sent again, so a host that missed it
///   (away when it was set: the follow-up tell is dropped then) is repaired
///   by the next Save.
/// - Untouched, but the row moved on while the dialog was open: left out.
fn purpose_to_send(opened: &str, now: &str, row: &str) -> Option<String> {
    (now != opened || (!now.is_empty() && now == row)).then(|| now.to_owned())
}

/// The members of project `key`: this computer's checkout first.
fn members<'a>(state: &'a AppState, key: &str) -> Vec<&'a Space> {
    let local = state.local_device_id.as_deref();
    let mut members: Vec<&Space> = state
        .spaces
        .iter()
        .filter(|space| project_key(space) == key)
        .collect();
    members.sort_by_key(|space| (Some(space.device_id.as_str()) != local, space.id.clone()));
    members
}

/// Whether a session can start on `device_id` with a plain create: not one
/// of Cloud's own devices, whose sessions the Cloud flow sets up.
fn plain_device(state: &AppState, device_id: &str) -> bool {
    !state.is_cloud_session_device(device_id)
        && !state
            .devices
            .iter()
            .any(|device| device.id == device_id && crate::cloud::is_cloud(device))
}

/// The projects, one row for each, by name.
pub(super) fn project_rows(state: &AppState) -> Vec<PickRow> {
    let local = state.local_device_id.as_deref();
    let mut rows: Vec<PickRow> = Vec::new();
    for space in &state.spaces {
        let key = project_key(space);
        if rows
            .iter()
            .any(|row| row.pick == Pick::Project(key.clone()))
        {
            continue;
        }
        let members = members(state, &key);
        let here = members
            .iter()
            .any(|member| Some(member.device_id.as_str()) == local);
        let note = (!here)
            .then(|| {
                members
                    .first()
                    .and_then(|m| state.device_name(&m.device_id))
            })
            .flatten()
            .map(|name| SharedString::from(name.to_owned()));
        rows.push(PickRow {
            pick: Pick::Project(key),
            name: state
                .representative_space(space)
                .display_name()
                .to_owned()
                .into(),
            note,
        });
    }
    rows.sort_by_key(|row| row.name.to_lowercase());
    rows
}

/// The GitHub repositories Cloud reaches that no project covers, newest push
/// first (the composer picker's own list): only while Cloud can run it, since
/// only a Cloud computer can start on one.
pub(super) fn repo_rows(state: &AppState, query: &str) -> Vec<PickRow> {
    if !state.cloud_ready() {
        return Vec::new();
    }
    let Some(repos) = &state.cloud_repos else {
        return Vec::new();
    };
    crate::pickers::github::uncovered_repos(repos, &state.spaces, query)
        .into_iter()
        .map(|repo| PickRow {
            name: repo.full_name.clone().into(),
            pick: Pick::Repo(repo.full_name),
            note: None,
        })
        .collect()
}

/// Whether the menu offers "Connect GitHub", as the composer's project
/// picker does: Cloud is on and its last read of the repositories said
/// GitHub isn't connected. The row opens Settings → Cloud.
pub(super) fn offers_github_connect(state: &AppState) -> bool {
    state.cloud_enabled()
        && state
            .cloud_repos_error
            .as_deref()
            .and_then(crate::cloud::github_not_connected)
            .is_some()
}

/// `rows` whose name matches `query`, best first.
fn matching(rows: Vec<PickRow>, query: &str) -> Vec<PickRow> {
    if query.trim().is_empty() {
        return rows;
    }
    let names: Vec<String> = rows.iter().map(|row| row.name.to_string()).collect();
    popover::filter_indices(query, &names)
        .into_iter()
        .map(|ix| rows[ix].clone())
        .collect()
}

/// What a pick is called: the row's name, or for one this view no longer
/// lists (a repository since cloned, a project removed) what is left of it.
fn pick_name(state: &AppState, pick: &Pick) -> SharedString {
    match pick {
        Pick::Project(key) => members(state, key)
            .first()
            .map(|space| state.representative_space(space).display_name().to_owned())
            .unwrap_or_else(|| "A project that’s gone".into())
            .into(),
        Pick::Repo(name) => name.clone().into(),
    }
}

/// Where a new bug's session starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Home {
    /// On the Cloud computer, in a project Cloud reaches (`space_id`) or a
    /// repository it clones (`github_repo`).
    Cloud {
        space_id: Option<String>,
        github_repo: Option<String>,
    },
    /// On the computer that holds this checkout.
    Device { device_id: String, space_id: String },
}

/// A new bug, worked out from the picks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BugPlan {
    pub home: Home,
    /// The pick the session starts in.
    pub home_pick: Pick,
    /// The other projects, as the row keeps them.
    pub space_ids: Vec<String>,
    pub github_repos: Vec<String>,
}

/// The checkout of project `key` a bug on `device` lists: that computer's,
/// else this one's, else any.
fn listed_space(state: &AppState, key: &str, device: Option<&str>) -> Option<String> {
    let members = members(state, key);
    members
        .iter()
        .find(|space| Some(space.device_id.as_str()) == device)
        .or(members.first())
        .map(|space| space.id.clone())
}

/// Where a new bug with these picks lives, and what it lists. With a cloud
/// provider connected it is the Cloud computer, in the first pick Cloud can
/// reach. Otherwise (none connected, or it reaches none of them) it is this
/// computer, in the first pick it has a checkout of, else the computer that
/// holds the first project. `None`: nothing to start in.
pub(super) fn plan_new_bug(state: &AppState, picks: &[Pick]) -> Option<BugPlan> {
    let cloud = state.cloud_ready();
    let on_cloud = |pick: &Pick| -> Option<Home> {
        match pick {
            Pick::Repo(name) => Some(Home::Cloud {
                space_id: None,
                github_repo: Some(name.clone()),
            }),
            Pick::Project(key) => {
                let members = members(state, key);
                let reached: Vec<&&Space> = members
                    .iter()
                    .filter(|space| state.cloud_repo_for(space).is_some())
                    .collect();
                // A checkout already on a Cloud computer runs there.
                reached
                    .iter()
                    .find(|space| state.is_cloud_computer(&space.device_id))
                    .or(reached.first())
                    .map(|space| Home::Cloud {
                        space_id: Some(space.id.clone()),
                        github_repo: None,
                    })
            }
        }
    };
    let local = state.local_device_id.as_deref();
    // `here`: only this computer's checkout will do.
    let on_device = |pick: &Pick, here: bool| -> Option<Home> {
        let Pick::Project(key) = pick else {
            return None;
        };
        members(state, key)
            .into_iter()
            .find(|space| {
                plain_device(state, &space.device_id)
                    && (!here || Some(space.device_id.as_str()) == local)
            })
            .map(|space| Home::Device {
                device_id: space.device_id.clone(),
                space_id: space.id.clone(),
            })
    };
    let first = |home: &dyn Fn(&Pick) -> Option<Home>| {
        picks
            .iter()
            .enumerate()
            .find_map(|(ix, pick)| home(pick).map(|home| (ix, home)))
    };
    let (home_ix, home) = cloud
        .then(|| first(&on_cloud))
        .flatten()
        .or_else(|| first(&|pick| on_device(pick, true)))
        .or_else(|| first(&|pick| on_device(pick, false)))?;
    let device = match &home {
        Home::Device { device_id, .. } => Some(device_id.as_str()),
        Home::Cloud { .. } => state.local_device_id.as_deref(),
    };
    let (mut space_ids, mut github_repos) = (Vec::new(), Vec::new());
    for (ix, pick) in picks.iter().enumerate() {
        if ix == home_ix {
            continue;
        }
        match pick {
            Pick::Project(key) => space_ids.extend(listed_space(state, key, device)),
            Pick::Repo(name) => github_repos.push(name.clone()),
        }
    }
    Some(BugPlan {
        home,
        home_pick: picks[home_ix].clone(),
        space_ids,
        github_repos,
    })
}

/// One line under the picker: where the bug will live, and what that means.
pub(super) fn home_line(state: &AppState, plan: &BugPlan) -> String {
    let local = state.local_device_id.as_deref();
    match &plan.home {
        // The first one, made for it: said here, before Create.
        Home::Cloud { .. } => match state.cloud_gate(None) {
            Some(crate::cloud_providers::CloudGate::FirstComputer {
                name,
                size,
                warning,
                ..
            }) => {
                let (place, biller) =
                    crate::cloud_providers::first_computer_words(name.as_deref(), size.as_deref());
                let warning = warning.map(|warning| format!(" {warning}")).unwrap_or_default();
                format!(
                    "It lives on a Cloud computer, which Create makes {place}, and {biller} bills you for it.{warning}"
                )
            }
            _ if state.has_cloud_computers() => {
                "It lives on your Cloud computer, so you reach it from any of your devices.".into()
            }
            // The list isn't read yet: there may be none.
            _ => "It lives on a Cloud computer, so you reach it from any of your devices.".into(),
        },
        Home::Device { device_id, .. } => {
            let place = if Some(device_id.as_str()) == local {
                "this computer".to_owned()
            } else {
                state
                    .device_name(device_id)
                    .unwrap_or("that computer")
                    .to_owned()
            };
            let reach = if state.synced() {
                " Your other computers reach it while that one is on."
            } else {
                ""
            };
            if state.cloud_ready() {
                format!(
                    "Cloud can’t reach {}, so it lives on {place}.{reach}",
                    pick_name(state, &plan.home_pick)
                )
            } else {
                format!("It lives on {place}.{reach}")
            }
        }
    }
}

/// The first face no bug wears yet, so a new one is told apart at a glance.
pub(super) fn fresh_species(state: &AppState) -> Species {
    Species::ALL
        .into_iter()
        .find(|species| {
            !state
                .sidebar_preferences
                .hive
                .iter()
                .any(|bug| bug.species == *species)
        })
        .unwrap_or_default()
}

/// A label over a part of the card or the menu.
pub(super) fn group_label(theme: &Theme, label: &'static str) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(label)
}

/// A check box, ticked or not.
pub(in crate::shell) fn check_box(theme: &Theme, ticked: bool) -> gpui::Div {
    let on_accent = gpui::hsla(0.66, 0.6, 0.14, 1.0);
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(if ticked {
            theme.accent
        } else {
            theme.text_muted.opacity(0.5) // contrast-exempt: checkbox border, not text
        })
        .flex()
        .items_center()
        .justify_center()
        .when(ticked, |mark| {
            mark.bg(theme.accent)
                .child(icon(icons::CHECK).size(px(10.0)).text_color(on_accent))
        })
}

/// Why this computer's engine can't keep a Hive, when it's older than it.
fn hive_unsupported_message(state: &AppState) -> Option<String> {
    (!state.engine_supports_hive()).then(|| state.engine_behind_message("it can’t keep a Hive yet"))
}

/// Whether this computer's engine keeps a bug's colour and the person's own
/// templates (H18). With none yet, the dialog is drawn as it will be.
pub(super) fn knows_looks(state: &AppState) -> bool {
    state.engine().is_none_or(|engine| {
        engine
            .engine_info()
            .supports(halterio_proto::capabilities::HIVE_OUTCOMES_V1)
    })
}

impl BugDialog {
    pub(super) fn picks(&self) -> &[Pick] {
        &self.picks
    }

    /// Something in it the person would have to do again.
    fn worth_keeping(&self, cx: &App) -> bool {
        self.keeps_draft
            && self.creating.is_none()
            && (self.name_edited
                || self.template.is_some()
                || !self.purpose.read(cx).text().trim().is_empty())
    }
}

impl Shell {
    pub(super) fn open_bug_dialog(
        &mut self,
        mode: Mode,
        species: Species,
        name: String,
        purpose: String,
        picks: Vec<Pick>,
        kept_space_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.close_sidebar_view_menu(cx);
        self.hive.menu = None;
        let is_new = mode == Mode::New;
        // A new bug's name follows its job until the person gives it one; a
        // name it opened with is one.
        let name_edited = !is_new || !name.trim().is_empty();
        let input = cx.new(|cx| ComposerInput::new("Name", cx).with_tab_stop());
        input.update(cx, |input, cx| input.set_text(name, cx));
        let submitted = cx.subscribe(&input, |this: &mut Shell, input, event, cx| {
            match event {
                ComposerInputEvent::Submitted => this.submit_bug_dialog(cx),
                ComposerInputEvent::Edited => {
                    if let Some(dialog) = this.hive.dialog.as_mut()
                        && dialog.input == input
                    {
                        dialog.name_edited |= input.read(cx).text() != dialog.name_default;
                    }
                }
                _ => {}
            }
            cx.notify();
        });
        let opened_purpose = halterio_proto::hive::clean_purpose(&purpose).unwrap_or_default();
        let ask = if is_new {
            "Describe it, or pick one to start from"
        } else {
            "What is it for? (optional)"
        };
        let purpose_input = cx.new(|cx| ComposerInput::new(ask, cx).with_tab_stop());
        purpose_input.update(cx, |input, cx| input.set_text(purpose, cx));
        let purpose_submitted = cx.subscribe(&purpose_input, |this: &mut Shell, _, event, cx| {
            match event {
                ComposerInputEvent::Submitted => this.submit_bug_dialog(cx),
                ComposerInputEvent::Edited => this.follow_bug_name(cx),
                _ => {}
            }
            cx.notify();
        });
        // Up, down and Enter are the menu's (`projects.rs`).
        let search = cx.new(|cx| {
            ComposerInput::with_context("Search projects", "PaletteSearch", cx).with_tab_stop()
        });
        let searched = cx.subscribe(&search, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                this.bug_search_edited(cx);
            }
            cx.notify();
        });
        // More than one thing to tick: start with the boxes showing.
        let multiple = !is_new || picks.len() > 1;
        // The row's own, for Edit; the others start with the species'.
        let hue = match &mode {
            Mode::Edit(chat_id) => bug(&self.state.read(cx).sidebar_preferences.hive, chat_id)
                .and_then(|row| row.hue),
            Mode::New | Mode::Adopt(_) => None,
        };
        self.hive.dialog = Some(BugDialog {
            mode,
            species,
            opened_species: species,
            hue,
            opened_hue: hue,
            input,
            name_default: String::new(),
            name_edited,
            purpose: purpose_input,
            opened_purpose,
            picks,
            kept_space_ids,
            multiple,
            menu_open: false,
            search,
            trigger: Rc::new(Cell::new(gpui::Bounds::default())),
            menu_active: None,
            menu_scroll: gpui::ScrollHandle::new(),
            template: None,
            list_scroll: gpui::ScrollHandle::new(),
            reveal: None,
            keeps_draft: false,
            creating: None,
            error: None,
            focus_pending: Some(FocusOn::First),
            root_focus: cx.focus_handle(),
            end_focus: cx.focus_handle(),
            menu_focus: cx.focus_handle(),
            menu_end_focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            faces_focus: cx.focus_handle().tab_stop(true),
            hues_focus: cx.focus_handle().tab_stop(true),
            trigger_focus: cx.focus_handle().tab_stop(true),
            _events: [submitted, searched, purpose_submitted],
        });
        cx.notify();
    }

    /// The name follows the job, the template's or the first words typed,
    /// until the person edits it.
    fn follow_bug_name(&mut self, cx: &mut Context<Self>) {
        let taken: Vec<String> = {
            let state = self.state.read(cx);
            state
                .sidebar_preferences
                .hive
                .iter()
                .filter_map(|row| state.chats.iter().find(|chat| chat.id == row.session_id))
                .filter_map(|chat| chat.title.clone())
                .collect()
        };
        let Some(dialog) = self.hive.dialog.as_mut() else {
            return;
        };
        if dialog.name_edited {
            return;
        }
        let base = match &dialog.template {
            Some(template) => template.name().to_owned(),
            None => naming::name_from(dialog.purpose.read(cx).text()),
        };
        let name = naming::free_name(&base, &taken);
        if name != dialog.name_default {
            dialog.name_default = name.clone();
            dialog
                .input
                .update(cx, |input, cx| input.set_text(name, cx));
        }
    }

    /// The New bug dialog closed unmade, as it was. A project removed or a
    /// template deleted since is let go, and a face nobody picked is the
    /// next free one again.
    fn reopen_new_bug(&mut self, mut draft: BugDialog, cx: &mut Context<Self>) {
        self.close_sidebar_view_menu(cx);
        self.hive.menu = None;
        let state = self.state.read(cx);
        draft.picks.retain(|pick| match pick {
            Pick::Project(key) => !members(state, key).is_empty(),
            Pick::Repo(_) => state.cloud_ready(),
        });
        if draft.species == draft.opened_species {
            draft.species = fresh_species(state);
            draft.opened_species = draft.species;
        }
        let gone = draft
            .template
            .as_ref()
            .is_some_and(|start| !templates::offered(state, start.id()));
        draft.menu_open = false;
        draft.error = None;
        draft.focus_pending = Some(FocusOn::First);
        self.hive.dialog = Some(draft);
        if gone {
            self.pick_bug_template(None, cx);
        }
        cx.notify();
    }

    /// A new bug, on the project the canvas is on when there is one, else
    /// the only project there is. One closed unmade comes back as it was.
    pub(in crate::shell) fn open_new_bug(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.hive.new_draft.take() {
            self.reopen_new_bug(draft, cx);
            return;
        }
        let (species, picks) = {
            let state = self.state.read(cx);
            let rows = project_rows(state);
            let canvas = state
                .selected_space_row()
                .map(|space| Pick::Project(project_key(space)));
            let picks = match canvas {
                Some(pick) => vec![pick],
                None if rows.len() == 1 => vec![rows[0].pick.clone()],
                None => Vec::new(),
            };
            (fresh_species(state), picks)
        };
        self.open_bug_dialog(
            Mode::New,
            species,
            String::new(),
            String::new(),
            picks,
            Vec::new(),
            cx,
        );
        if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.keeps_draft = true;
        }
    }

    /// The open session becomes a bug: it keeps its name unless changed here.
    pub(in crate::shell) fn open_adopt_bug(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let (species, name) = {
            let state = self.state.read(cx);
            let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
                return;
            };
            (fresh_species(state), chat.title.clone().unwrap_or_default())
        };
        self.open_bug_dialog(
            Mode::Adopt(chat_id),
            species,
            name,
            String::new(),
            Vec::new(),
            Vec::new(),
            cx,
        );
    }

    pub(in crate::shell) fn open_edit_bug(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let (species, name, purpose, picks, kept) = {
            let state = self.state.read(cx);
            let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
                return;
            };
            let Some(row) = bug(&state.sidebar_preferences.hive, &chat_id) else {
                return;
            };
            let (mut picks, mut kept) = (Vec::new(), Vec::new());
            for space_id in &row.space_ids {
                match state.space_row(space_id) {
                    Some(space) => {
                        let pick = Pick::Project(project_key(space));
                        if !picks.contains(&pick) {
                            picks.push(pick);
                        }
                    }
                    None => kept.push(space_id.clone()),
                }
            }
            picks.extend(row.github_repos.iter().cloned().map(Pick::Repo));
            (
                row.species,
                chat.title.clone().unwrap_or_default(),
                row.purpose.clone().unwrap_or_default(),
                picks,
                kept,
            )
        };
        self.open_bug_dialog(Mode::Edit(chat_id), species, name, purpose, picks, kept, cx);
    }

    fn fail_bug_dialog(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.creating = None;
            dialog.error = Some(message.into());
        }
        cx.notify();
    }

    fn submit_bug_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.hive.dialog.as_ref() else {
            return;
        };
        if dialog.creating.is_some() {
            return;
        }
        let name = dialog.input.read(cx).text().trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            if !name.is_empty() {
                let message = format!("A name has at most {MAX_NAME_CHARS} characters.");
                self.fail_bug_dialog(message, cx);
            }
            self.focus_bug_field(FocusOn::Name, cx);
            return;
        }
        // Optional; the row cuts what is too long (`clean_purpose`).
        let purpose = dialog.purpose.read(cx).text().trim().to_string();
        let opened_purpose = dialog.opened_purpose.clone();
        let hue = look::hue_to_send(dialog.opened_hue, dialog.hue);
        let (mode, species, picks, kept) = (
            dialog.mode.clone(),
            dialog.species,
            dialog.picks.clone(),
            dialog.kept_space_ids.clone(),
        );
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.fail_bug_dialog(message.to_string(), cx);
            return;
        };
        // An engine older than the Hive (an update it hasn't restarted into)
        // would take the session and refuse `setHiveBug`: send nothing.
        if let Some(message) = hive_unsupported_message(self.state.read(cx)) {
            self.fail_bug_dialog(message, cx);
            return;
        }
        match mode {
            Mode::New => {
                let Some(plan) = plan_new_bug(self.state.read(cx), &picks) else {
                    self.focus_bug_field(FocusOn::Projects, cx);
                    return;
                };
                let purpose = halterio_proto::hive::clean_purpose(&purpose);
                self.create_bug(engine, name, purpose, species, plan, cx);
            }
            Mode::Adopt(chat_id) | Mode::Edit(chat_id) => {
                let (rename, space_ids, github_repos, purpose) = {
                    let state = self.state.read(cx);
                    let row = bug(&state.sidebar_preferences.hive, &chat_id)
                        .and_then(|row| row.purpose.clone())
                        .unwrap_or_default();
                    let now = halterio_proto::hive::clean_purpose(&purpose).unwrap_or_default();
                    let purpose = purpose_to_send(&opened_purpose, &now, &row);
                    let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
                        self.hive.dialog = None;
                        cx.notify();
                        return;
                    };
                    let (mut space_ids, mut github_repos) = (kept, Vec::new());
                    for pick in &picks {
                        match pick {
                            Pick::Project(key) => {
                                space_ids.extend(listed_space(state, key, Some(&chat.device_id)))
                            }
                            Pick::Repo(name) => github_repos.push(name.clone()),
                        }
                    }
                    (
                        chat.title.as_deref() != Some(name.as_str()),
                        space_ids,
                        github_repos,
                        purpose,
                    )
                };
                if let Some(dialog) = self.hive.dialog.as_mut() {
                    dialog.creating = Some(chat_id.clone());
                    dialog.error = None;
                    dialog.menu_open = false;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let mut failed = None;
                    if rename
                        && let Err(error) = engine
                            .client()
                            .call(
                                methods::MUTATE,
                                serde_json::json!({
                                    "op": "renameChat", "chatId": chat_id, "title": name,
                                }),
                            )
                            .await
                    {
                        failed = Some(crate::user_error::rpc("rename the session", &error));
                    }
                    let mut join = serde_json::json!({
                        "op": "setHiveBug", "chatId": chat_id,
                        "species": species.as_str(),
                        "spaceIds": space_ids, "githubRepos": github_repos,
                    });
                    if let Some(purpose) = purpose {
                        join["purpose"] = purpose.into();
                    }
                    if let Some(hue) = hue {
                        join["hue"] = hue.into();
                    }
                    if failed.is_none()
                        && let Err(error) = engine.client().call(methods::MUTATE, join).await
                    {
                        failed = Some(crate::user_error::rpc("change the Hive", &error));
                    }
                    this.update(cx, |shell, cx| match failed {
                        Some(message) => shell.fail_bug_dialog(message, cx),
                        None => {
                            shell.hive.dialog = None;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Create with something missing: the keyboard goes to it.
    fn focus_bug_field(&mut self, field: FocusOn, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.focus_pending = Some(field);
        }
        cx.notify();
    }

    /// Make the bug: an empty session where the plan says, its name, and its
    /// place in the Hive. On Cloud the computer may have to start, be set up
    /// and clone first, which takes minutes: the dialog closes at once and
    /// the bug's session opens, saying what it waits on ([`PendingBug`]),
    /// until it is there. On a computer it takes a moment, and the dialog
    /// waits, so a refusal shows in it.
    fn create_bug(
        &mut self,
        engine: crate::state::EngineHandle,
        name: String,
        purpose: Option<String>,
        species: Species,
        plan: BugPlan,
        cx: &mut Context<Self>,
    ) {
        let chat_id = uuid::Uuid::new_v4().to_string();
        // H7: what it starts from, and where its timer's hours are.
        let (template, hue) = match self.hive.dialog.as_ref() {
            Some(dialog) => (dialog.template.clone(), dialog.hue),
            None => (None, None),
        };
        let tz = crate::automations::local_tz();
        let mut create = serde_json::json!({ "op": "createChat", "chatId": chat_id });
        // The agent and model a new session would get now: the bug's first
        // turn, its greeting, needs one. Without, it waits for the person.
        let config = self
            .composer
            .read(cx)
            .pickers()
            .read(cx)
            .resolved(cx)
            .chat_config()
            .and_then(|config| serde_json::to_value(config).ok());
        let greets = config.is_some();
        if let Some(config) = config {
            create["config"] = config;
        }
        let local_device = self.state.read(cx).local_device_id.clone();
        let (on_cloud, home_space) = match &plan.home {
            Home::Cloud {
                space_id,
                github_repo,
            } => {
                create["cloud"] = true.into();
                if let Some(space_id) = space_id {
                    create["spaceId"] = space_id.clone().into();
                } else if let Some(repo) = github_repo {
                    create["githubRepo"] = repo.clone().into();
                }
                // The computer it starts on, picked here as the engine
                // would, so its session can say what that one is doing.
                let state = self.state.read(cx);
                let repo = github_repo.clone().or_else(|| {
                    space_id
                        .as_deref()
                        .and_then(|id| state.space_row(id))
                        .and_then(|space| space.github_repo.clone())
                });
                let computer = state.default_cloud_computer(repo.as_deref()).or_else(|| {
                    state
                        .cloud_computer_list
                        .iter()
                        .find(|c| {
                            c.state != "deleting" && state.unpaired_cloud_computer(&c.id).is_some()
                        })
                        .map(|c| c.id.clone())
                });
                if let Some(computer) = &computer {
                    let key = if state.unpaired_cloud_computer(computer).is_some() {
                        "cloudComputerId"
                    } else {
                        "deviceId"
                    };
                    create[key] = computer.clone().into();
                }
                let boot = match computer.as_deref() {
                    Some(id) => state
                        .cloud_boot_kind(id)
                        .unwrap_or(crate::cloud_boot::BootKind::Starting),
                    None if state.cloud_computers_loaded && !state.has_cloud_computers() => {
                        crate::cloud_boot::BootKind::SettingUp
                    }
                    None => crate::cloud_boot::BootKind::Starting,
                };
                // Only what the dialog said: with the first computer named in
                // it ([`home_line`]), Create agrees to it. Else the engine
                // makes none and the dialog comes back to ask.
                let asked = matches!(
                    state.cloud_gate(None),
                    Some(crate::cloud_providers::CloudGate::FirstComputer { .. })
                );
                let agreed = self.state.update(cx, |state, _| {
                    if asked {
                        state.agree_first_computer();
                    }
                    let agreed = state.first_computer_agreement();
                    state.cloud_first_agreement = None;
                    agreed
                });
                if let Some(agreed) = agreed.and_then(|agreed| serde_json::to_value(agreed).ok()) {
                    create[halterio_proto::cloud_chats::FIRST_COMPUTER_PARAM] = agreed;
                }
                self.hive.pending.insert(
                    chat_id.clone(),
                    PendingBug {
                        name: name.clone(),
                        face: face::Face { species, hue },
                        computer,
                        boot,
                        made: false,
                    },
                );
                (true, None)
            }
            Home::Device { space_id, .. } => {
                create["spaceId"] = space_id.clone().into();
                (false, self.state.read(cx).space_row(space_id).cloned())
            }
        };
        if on_cloud {
            // Its session opens now and says what it waits on; it is listed
            // once `createChat` comes back.
            self.hive.sent_dialog = self
                .hive
                .dialog
                .take()
                .map(|dialog| (chat_id.clone(), dialog));
            self.open_chat(chat_id.clone(), cx);
            self.state.update(cx, |state, cx| {
                state.select_sent_chat(chat_id.clone(), cx);
                state.refresh_cloud_sessions(cx);
            });
        } else if let Some(dialog) = self.hive.dialog.as_mut() {
            dialog.creating = Some(chat_id.clone());
            dialog.error = None;
            dialog.menu_open = false;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let made = engine.client().call(methods::MUTATE, create).await;
            // Up and cloned: the bug's own setup is next.
            if made.is_ok() {
                this.update(cx, |shell, cx| {
                    if let Some(pending) = shell.hive.pending.get_mut(&chat_id) {
                        pending.made = true;
                        cx.notify();
                    }
                })
                .ok();
            }
            let result: Result<(Option<String>, Option<String>, bool), String> = match made {
                Err(error) => Err(crate::user_error::rpc("create the bug", &error)),
                Ok(reply) => {
                    // A Cloud session's computer and folder come back.
                    let text =
                        |key: &str| reply.get(key).and_then(|v| v.as_str()).map(str::to_owned);
                    let device = text("deviceId")
                        .or_else(|| home_space.as_ref().map(|space| space.device_id.clone()));
                    let cwd =
                        text("cwd").or_else(|| home_space.as_ref().map(|space| space.path.clone()));
                    let mut rename = serde_json::json!({
                        "op": "renameChat", "chatId": chat_id, "title": name,
                    });
                    if let Some(device) = &device {
                        rename["targetDeviceId"] = device.clone().into();
                    }
                    let mut failed = None;
                    if let Err(error) = engine.client().call(methods::MUTATE, rename).await {
                        failed = Some(crate::user_error::rpc("name the bug", &error));
                    } else if let Err(error) = engine
                        .client()
                        .call(methods::MUTATE, {
                            let mut join = serde_json::json!({
                                "op": "setHiveBug", "chatId": chat_id,
                                "species": species.as_str(),
                                "spaceIds": plan.space_ids,
                                "githubRepos": plan.github_repos,
                            });
                            // The row stays in this account's registry; a
                            // host with a registry of its own (a Cloud
                            // computer) is told too, and this engine may not
                            // have heard of the new session there yet.
                            if let Some(device) = &device {
                                join["targetDeviceId"] = device.clone().into();
                            }
                            if let Some(purpose) = &purpose {
                                join["purpose"] = purpose.clone().into();
                            }
                            if let Some(hue) = look::hue_to_send(None, hue) {
                                join["hue"] = hue.into();
                            }
                            templates::with_template(&mut join, template.as_ref(), &tz);
                            join
                        })
                        .await
                    {
                        failed = Some(crate::user_error::rpc("add it to the Hive", &error));
                    }
                    // The bug speaks first: Halterio sends its kickoff, which
                    // the transcript hides. No greeting is no failure.
                    let mut kicked_off = false;
                    if failed.is_none() && greets {
                        let mut kickoff = serde_json::json!({
                            "chatId": chat_id,
                            "text": templates::kickoff_text(&name, purpose.as_deref(), template.as_ref()),
                            "holdForTurnEnd": true,
                        });
                        if let Some(device) = &device
                            && Some(device) != local_device.as_ref()
                        {
                            kickoff["targetDeviceId"] = device.clone().into();
                        }
                        match engine.client().call(methods::QUEUE_MESSAGE, kickoff).await {
                            Ok(_) => kicked_off = true,
                            Err(error) => {
                                tracing::warn!(%error, "the new bug's kickoff wasn't sent")
                            }
                        }
                    }
                    match failed {
                        None => Ok((device, cwd, kicked_off)),
                        Some(message) => {
                            // A session with no place in the Hive would be
                            // left behind, nameless.
                            let mut delete = serde_json::json!({
                                "op": "deleteChat", "chatId": chat_id,
                            });
                            if let Some(device) = &device {
                                delete["targetDeviceId"] = device.clone().into();
                            }
                            engine.client().call(methods::MUTATE, delete).await.ok();
                            Err(message)
                        }
                    }
                }
            };
            this.update(cx, |shell, cx| {
                // Still the dialog that asked? It may have been closed while
                // a Cloud computer started.
                let waiting = shell
                    .hive
                    .dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.creating.as_deref() == Some(chat_id.as_str()));
                let sent = shell
                    .hive
                    .sent_dialog
                    .take_if(|(id, _)| *id == chat_id)
                    .map(|(_, dialog)| dialog);
                let (device, cwd, kicked_off) = match result {
                    Ok(placed) => placed,
                    Err(message) if waiting => {
                        shell.fail_bug_dialog(message, cx);
                        return;
                    }
                    Err(message) => {
                        // A Cloud bug's session was opened before it existed:
                        // back to the new-session canvas.
                        shell.hive.pending.remove(&chat_id);
                        if shell.state.read(cx).selected_chat.as_deref() == Some(chat_id.as_str()) {
                            shell
                                .state
                                .update(cx, |state, cx| state.select_chat(None, cx));
                        }
                        // Nobody was asked about the first Cloud computer:
                        // the dialog comes back as it was, and says so now.
                        let ask = halterio_proto::cloud_chats::needs_first_computer(&message)
                            && shell
                                .state
                                .update(cx, |state, cx| state.first_cloud_computer_needed(cx));
                        match sent {
                            Some(dialog) if ask && shell.hive.dialog.is_none() => {
                                shell.hive.dialog = Some(dialog)
                            }
                            _ => shell.show_notice(crate::toast::ToastKind::Error, message, cx),
                        }
                        cx.notify();
                        return;
                    }
                };
                // No kickoff, no "Setting up": its session waits for the
                // person. Else the line holds until the kickoff is in it.
                if !kicked_off {
                    shell.hive.pending.remove(&chat_id);
                }
                if on_cloud {
                    // It may have set up the first Cloud computer.
                    crate::settings::cloud::refresh_cloud_computers(&shell.state, cx);
                }
                shell.state.update(cx, |state, _| {
                    // Shown before the registry watch delivers the row.
                    if !state.chats.iter().any(|known| known.id == chat_id)
                        && let Some(device) = &device
                        && let Ok(chat) =
                            serde_json::from_value::<halterio_proto::Chat>(serde_json::json!({
                                "id": chat_id, "deviceId": device, "title": name,
                                "archived": false, "cwd": cwd,
                                "spaceId": home_space.as_ref().map(|space| space.id.clone()),
                                "createdAt": Utc::now(),
                            }))
                    {
                        let mut chats = state.chats.clone();
                        chats.push(chat);
                        state.apply_chats(chats);
                    }
                    // Until the preferences watch says the same.
                    if bug(&state.sidebar_preferences.hive, &chat_id).is_none() {
                        state
                            .sidebar_preferences
                            .hive
                            .push(halterio_proto::hive::HiveBug {
                                session_id: chat_id.clone(),
                                species,
                                space_ids: Vec::new(),
                                github_repos: Vec::new(),
                                created_at: Utc::now(),
                                pull_request_news: true,
                                paused: false,
                                held: 0,
                                purpose: purpose.clone(),
                                tidy_notes: false,
                                hue,
                                template: template.as_ref().map(|t| t.id().to_owned()),
                            });
                    }
                });
                if waiting {
                    shell.hive.dialog = None;
                    shell.open_chat(chat_id, cx);
                    shell.open_hive_overview_after_switch(false, cx);
                } else if on_cloud
                    && shell.state.read(cx).selected_chat.as_deref() == Some(chat_id.as_str())
                {
                    // Still open: its Overview has something to read now.
                    shell.open_hive_overview_after_switch(false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The ✕ and Escape: what was typed into New bug waits there. A bug being
    /// made on Cloud carries on, and shows up in the Hive when it is there.
    fn dismiss_bug_dialog(&mut self, cx: &mut Context<Self>) {
        self.hive.new_draft = self
            .hive
            .dialog
            .take()
            .filter(|dialog| dialog.worth_keeping(cx))
            .or(self.hive.new_draft.take());
        cx.notify();
    }

    /// Cancel: nothing is kept.
    fn cancel_bug_dialog(&mut self, cx: &mut Context<Self>) {
        self.hive.dialog = None;
        cx.notify();
    }

    /// Escape: the open menu, else the dialog. False when neither was open.
    pub(super) fn close_bug_dialog_layer(&mut self, cx: &mut Context<Self>) -> bool {
        match self.hive.dialog.as_ref() {
            None => false,
            Some(dialog) if dialog.menu_open => {
                self.set_bug_menu_open(false, cx);
                true
            }
            Some(_) => {
                self.dismiss_bug_dialog(cx);
                true
            }
        }
    }

    #[cfg(test)]
    pub(super) fn bug_menu_open(&self) -> bool {
        self.hive
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.menu_open)
    }

    #[cfg(test)]
    pub(super) fn bug_dialog_kept(&self) -> Vec<String> {
        self.hive
            .dialog
            .as_ref()
            .map(|dialog| dialog.kept_space_ids.clone())
            .unwrap_or_default()
    }

    /// Tests: the dialog's picks, and whether "Select multiple" is on.
    #[cfg(test)]
    pub(super) fn bug_dialog_picks(&self) -> Option<(Species, Vec<Pick>, bool)> {
        self.hive
            .dialog
            .as_ref()
            .map(|dialog| (dialog.species, dialog.picks.clone(), dialog.multiple))
    }

    /// Tests: the dialog's name field, and whether it makes a new bug.
    #[cfg(test)]
    pub(super) fn bug_dialog_name_new(&self, cx: &App) -> Option<(String, bool)> {
        self.hive.dialog.as_ref().map(|dialog| {
            (
                dialog.input.read(cx).text().to_string(),
                dialog.mode == Mode::New,
            )
        })
    }

    /// Tests: what the dialog's "What is it for?" field holds.
    #[cfg(test)]
    pub(super) fn bug_dialog_purpose(&self, cx: &App) -> Option<String> {
        self.hive
            .dialog
            .as_ref()
            .map(|dialog| dialog.purpose.read(cx).text().to_string())
    }

    /// Tests: type into the dialog's "What is it for?" field.
    #[cfg(test)]
    pub(super) fn set_bug_dialog_purpose(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_ref() {
            let input = dialog.purpose.clone();
            input.update(cx, |input, cx| input.set_text(text.to_string(), cx));
        }
    }

    /// Tests: name the bug in the open dialog and press its button.
    #[cfg(test)]
    pub(super) fn submit_bug_dialog_named(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self.hive.dialog.as_ref() {
            let input = dialog.input.clone();
            input.update(cx, |input, cx| input.set_text(name.to_string(), cx));
        }
        self.submit_bug_dialog(cx);
    }

    /// Tests: what the dialog says went wrong, and whether a bug is being made.
    #[cfg(test)]
    pub(super) fn bug_dialog_outcome(&self) -> Option<(Option<String>, bool)> {
        self.hive.dialog.as_ref().map(|dialog| {
            (
                dialog.error.as_ref().map(|error| error.to_string()),
                dialog.creating.is_some(),
            )
        })
    }

    /// Tests: what the dialog would say about this computer's engine.
    #[cfg(test)]
    pub(super) fn bug_dialog_engine_line(&self, cx: &App) -> Option<String> {
        hive_unsupported_message(self.state.read(cx))
    }
}
