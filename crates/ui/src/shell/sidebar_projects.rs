//! The Projects sidebar (⋯ → Sidebar → Projects): every attached project,
//! each with its sessions that aren't settled, in a stable order the person
//! sets by dragging a project. It reuses the By project grouping of
//! [`Shell::render_active_rows`]; this module decides which groups exist,
//! their order and labels, and what the Sessions sidebar's extras (the Hive,
//! Pinned, custom sections, the Working, Snoozed and Settled shelves and the
//! project filter) do while it shows: they step aside.

use super::*;
use halterio_proto::Space;
use std::collections::HashSet;

/// One project the Projects sidebar lists.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SidebarProject {
    /// [`halterio_proto::view::project_key`]: the group key.
    pub key: String,
    /// The representative's name, plus where it lives when no checkout is on
    /// this computer ("API server · Studio").
    pub label: String,
    /// The space a new session or the project's menu uses: this computer's
    /// checkout first ([`AppState::project_members`]).
    pub space_id: String,
    /// Every checkout's computer is offline.
    pub offline: bool,
    /// The oldest member's creation: unordered projects follow oldest first.
    pub created_at: DateTime<Utc>,
}

/// Drag payload for reordering projects by their header.
#[derive(Clone)]
pub(super) struct SidebarProjectDrag {
    pub key: String,
    pub label: SharedString,
}

impl Render for SidebarProjectDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_md()
            .text_size(crate::typography::ui_rems(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(self.label.clone())
    }
}

/// Every project in `spaces`, one per [`halterio_proto::view::project_key`].
pub(super) fn sidebar_projects(state: &AppState, now: DateTime<Utc>) -> Vec<SidebarProject> {
    let mut seen = HashSet::new();
    let mut projects = Vec::new();
    for space in &state.spaces {
        let key = halterio_proto::view::project_key(space);
        if !seen.insert(key.clone()) {
            continue;
        }
        let members = state.project_members(space);
        let Some(first) = members.first() else {
            continue;
        };
        let representative = state.representative_space(space);
        let local = state.local_device_id.as_deref();
        let on_this_computer = members
            .iter()
            .any(|member| Some(member.device_id.as_str()) == local);
        let device = (!on_this_computer)
            .then(|| state.device_name(&first.device_id))
            .flatten();
        let offline = !members
            .iter()
            .any(|member| state.device_online(&member.device_id, now));
        projects.push(SidebarProject {
            key,
            label: project_label(representative.display_name(), device, offline),
            space_id: first.id.clone(),
            offline,
            created_at: members
                .iter()
                .map(|member| member.created_at)
                .min()
                .unwrap_or(space.created_at),
        });
    }
    projects
}

/// "API server", "API server · Studio", "mobile · Boat, offline". Pure.
pub(super) fn project_label(name: &str, device: Option<&str>, offline: bool) -> String {
    match (device, offline) {
        (Some(device), true) => format!("{name} · {device}, offline"),
        (Some(device), false) => format!("{name} · {device}"),
        (None, true) => format!("{name}, offline"),
        (None, false) => name.to_string(),
    }
}

/// Add an empty group for each project without sessions (when `show_empty`),
/// name every project group by its [`SidebarProject::label`], and order the
/// groups: projects in `order`, then the rest oldest first, then groups of
/// sessions whose project is missing here, then "No project". Stable inside
/// each class. Pure.
pub(super) fn arrange_project_groups<T>(
    groups: &mut Vec<(Option<(String, String)>, Vec<T>)>,
    projects: &[SidebarProject],
    order: &[String],
    show_empty: bool,
) {
    for project in projects {
        let existing = groups
            .iter_mut()
            .find(|(group, _)| group.as_ref().is_some_and(|(key, _)| key == &project.key));
        match existing {
            Some((group, _)) => {
                if let Some((_, label)) = group {
                    label.clone_from(&project.label);
                }
            }
            None if show_empty => {
                groups.push((
                    Some((project.key.clone(), project.label.clone())),
                    Vec::new(),
                ));
            }
            None => {}
        }
    }
    let mut oldest: Vec<&SidebarProject> = projects.iter().collect();
    oldest.sort_by_key(|project| (project.created_at, project.key.clone()));
    let rank = |key: &str| -> (u8, usize) {
        if let Some(at) = order.iter().position(|ordered| ordered == key) {
            return (0, at);
        }
        if let Some(at) = oldest.iter().position(|project| project.key == key) {
            return (1, at);
        }
        if key.starts_with("home:") {
            (3, 0)
        } else {
            (2, 0)
        }
    };
    groups.sort_by_key(|(group, _)| group.as_ref().map_or((4, 0), |(key, _)| rank(key)));
}

/// The project order after dragging `moved` onto `target`: `moved` takes
/// `target`'s place, the rest keep theirs. `current` is the order as drawn.
/// Pure.
pub(super) fn reorder_projects(current: &[String], moved: &str, target: &str) -> Vec<String> {
    let mut order: Vec<String> = current
        .iter()
        .filter(|key| *key != moved)
        .cloned()
        .collect();
    let from = current.iter().position(|key| key == moved);
    let to = order.iter().position(|key| key == target);
    match (from, to) {
        (Some(from), Some(to)) => {
            let at = current.iter().position(|key| key == target).unwrap_or(to);
            // Dropping on a project below puts the moved one after it.
            let insert = if from < at { to + 1 } else { to };
            order.insert(insert.min(order.len()), moved.to_string());
            order
        }
        _ => current.to_vec(),
    }
}

/// The list can be empty because all its sessions are settled, even if the
/// person turned off the Settled shelf. A filter still has a way back.
fn empty_session_label(state: &AppState, filter: Option<&str>) -> &'static str {
    if !state.chats_synced {
        return "Loading sessions…";
    }
    let in_filter = state.project_filter(filter);
    let has_history = state
        .chats
        .iter()
        .any(|chat| chat.is_top_level() && in_filter(chat));
    match (filter.is_some(), has_history) {
        (true, true) => "No active sessions in this project",
        (true, false) => "No sessions in this project",
        (false, true) => "No active sessions",
        (false, false) => "No sessions yet",
    }
}

impl Shell {
    pub(super) fn render_empty_session_list(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filter = self.sidebar_list_filter();
        let state = self.state.read(cx);
        div()
            .px(px(Theme::SPACE_SM))
            .pb(px(Theme::SPACE_SM))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.0))
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(theme.text_muted)
            .child(empty_session_label(state, filter.as_deref()))
            .when(filter.is_some() && state.chats_synced, |list| {
                list.child(
                    popover::btn_ghost(theme, "Show all projects", "sidebar-clear-filter")
                        .id("sidebar-clear-filter")
                        .aria_label("Show all projects")
                        .bg(theme.wash(0.06))
                        .hover(|style| style.bg(theme.glass_hover()))
                        .on_click(cx.listener(|this, _, _, cx| this.set_space_filter(None, cx))),
                )
            })
            .into_any_element()
    }

    /// The Projects sidebar is showing.
    pub(super) fn sidebar_projects_view(&self) -> bool {
        self.settings.sidebar_view == SidebarView::Projects
    }

    /// How the list groups its rows: the setting, except By project while the
    /// Projects sidebar shows.
    pub(super) fn sidebar_organization(&self) -> SidebarOrganization {
        if self.sidebar_projects_view() {
            SidebarOrganization::ByProject
        } else {
            self.settings.sidebar_organization
        }
    }

    /// Rows show their project line (View → Show → Location). The Projects
    /// sidebar's header already names it.
    pub(super) fn sidebar_show_location(&self) -> bool {
        self.settings.sidebar_show_project_label
            && !self.sidebar_projects_view()
            && !self.sidebar_two_line()
    }

    /// The project filter narrows the Sessions sidebar only.
    pub(super) fn sidebar_list_filter(&self) -> Option<String> {
        if self.sidebar_projects_view() {
            None
        } else {
            self.settings.space_filter.clone()
        }
    }

    /// Pinned sessions as the list draws them: none in the Projects sidebar,
    /// where a pinned session stays under its project.
    pub(super) fn sidebar_list_pins(&self, cx: &App) -> Vec<String> {
        if self.sidebar_projects_view() {
            Vec::new()
        } else {
            self.active_sidebar_pins(cx)
        }
    }

    /// Custom sections as the list draws them: none in the Projects sidebar.
    pub(super) fn sidebar_list_sections(&self, cx: &App) -> Vec<crate::settings::SidebarSection> {
        if self.sidebar_projects_view() {
            Vec::new()
        } else {
            self.active_sidebar_sections(cx)
        }
    }

    /// Sessions the Hive draws instead of the list: none in the Projects
    /// sidebar, where a bug's session sits under its project.
    pub(super) fn sidebar_list_hive(&self, cx: &App) -> HashSet<String> {
        if self.sidebar_projects_view() {
            HashSet::new()
        } else {
            self.hive_ids(cx)
        }
    }

    pub(super) fn set_sidebar_view(&mut self, view: SidebarView, cx: &mut Context<Self>) {
        if self.settings.sidebar_view == view {
            return;
        }
        self.cancel_sidebar_session_transfer(cx);
        self.cancel_pinned_session_drag(cx);
        self.settings.sidebar_view = view;
        // Each view keeps its own folds and resort baseline.
        self.sidebar_prev_order.clear();
        self.sidebar_resort.clear();
        self.sidebar_new_keys.clear();
        self.schedule_save(cx);
        cx.notify();
    }

    /// Order, label and fill the Projects sidebar's groups. A no-op in the
    /// Sessions sidebar.
    pub(super) fn arrange_sidebar_project_groups<T>(
        &self,
        groups: &mut Vec<(Option<(String, String)>, Vec<T>)>,
        cx: &App,
    ) {
        if !self.sidebar_projects_view() {
            return;
        }
        let projects = sidebar_projects(self.state.read(cx), Utc::now());
        arrange_project_groups(
            groups,
            &projects,
            &self.settings.sidebar_project_order,
            self.settings.sidebar_projects_show_empty,
        );
    }

    /// The listed project behind a group key, in the Projects sidebar.
    pub(super) fn sidebar_project(&self, key: &str, cx: &App) -> Option<SidebarProject> {
        if !self.sidebar_projects_view() {
            return None;
        }
        sidebar_projects(self.state.read(cx), Utc::now())
            .into_iter()
            .find(|project| project.key == key)
    }

    /// Artwork for a project by one of its spaces (an empty project's header
    /// has no row to borrow it from).
    pub(super) fn render_space_group_icon(
        &self,
        space_id: &str,
        size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let space: Option<Space> = self.state.read(cx).space_row(space_id).cloned();
        div()
            .size(px(size))
            .flex_none()
            .child(self.project_icons.render(
                &self.state,
                space.as_ref(),
                self.active_sidebar_pin_profile_key(cx),
                false,
                cx,
            ))
            .into_any_element()
    }

    /// Settled sessions of `space_id`'s project.
    pub(super) fn project_settled_count(&self, space_id: &str, cx: &App) -> usize {
        let state = self.state.read(cx);
        let in_project = state.project_filter(Some(space_id));
        state
            .chats
            .iter()
            .filter(|chat| chat.archived && chat.is_top_level())
            .filter(|chat| in_project(chat))
            .count()
    }

    /// "Settled sessions" from a project's menu: the Sessions sidebar,
    /// filtered to the project, with its Settled shelf open.
    pub(super) fn show_project_settled(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.close_space_menu(cx);
        self.set_sidebar_view(SidebarView::Sessions, cx);
        if !self.settings.sidebar_show_project_filter {
            self.settings.sidebar_show_project_filter = true;
        }
        self.set_space_filter(Some(space_id), cx);
        self.settings.sidebar_show_archived = true;
        self.archived_open = true;
        self.schedule_save(cx);
        cx.notify();
    }

    /// Drop a dragged project header on `target`'s. `drawn` is the project
    /// order on screen.
    pub(super) fn drop_sidebar_project(
        &mut self,
        moved: &str,
        target: &str,
        drawn: &[String],
        cx: &mut Context<Self>,
    ) {
        if moved == target {
            return;
        }
        let order = reorder_projects(drawn, moved, target);
        if order != self.settings.sidebar_project_order {
            self.settings.sidebar_project_order = order;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// The real projects' keys as the Projects sidebar draws them.
    pub(super) fn sidebar_project_keys_drawn(&self, cx: &App) -> Vec<String> {
        let projects = sidebar_projects(self.state.read(cx), Utc::now());
        let mut groups: Vec<(Option<(String, String)>, Vec<()>)> = projects
            .iter()
            .map(|project| {
                (
                    Some((project.key.clone(), project.label.clone())),
                    Vec::new(),
                )
            })
            .collect();
        arrange_project_groups(
            &mut groups,
            &projects,
            &self.settings.sidebar_project_order,
            true,
        );
        groups
            .into_iter()
            .filter_map(|(group, _)| group.map(|(key, _)| key))
            .collect()
    }
}

// The Projects sidebar draws each project as a small tree: a trunk drops
// from under the header's icon and curves into every session's agent mark.
// Rows keep their heights (drag and hit testing measure them); they only
// step right to make room for the lines.

/// Where the trunk runs: under the header icon's center (the header's 8px
/// padding plus half the 13px icon).
const TREE_TRUNK_X: f32 = 14.0;
/// How far rows step right of the trunk.
pub(super) const TREE_INDENT: f32 = 20.0;
/// The agent mark's center on a row's title line (6px padding plus half the
/// 17px line), where the elbow lands.
const TREE_ELBOW_Y: f32 = 15.0;
/// The elbow stops this short of the agent mark.
const TREE_ELBOW_GAP: f32 = 3.0;
const TREE_ELBOW_RADIUS: f32 = 8.0;
/// How far down the curve the trunk picks up again: by then the curve has
/// moved off the trunk's pixel column.
const TREE_TRUNK_HANDOFF: f32 = 3.0;

/// Quiet enough to sit behind the rows. Every segment is the left border of
/// a box as wide as the curve, so the trunk and the curves render alike.
fn tree_line_color(theme: &Theme) -> gpui::Hsla {
    theme.text_faint.opacity(0.22)
}

/// A session row inside a project: indented, with its elbow, and the trunk
/// carried on past it when another session follows. `first` rows reach up
/// through the header's body inset; later rows through the list gap.
pub(super) fn project_tree_row(
    row: AnyElement,
    first: bool,
    last: bool,
    theme: &Theme,
) -> AnyElement {
    let line = tree_line_color(theme);
    let reach = if first {
        spaces::SIDEBAR_DISCLOSURE_BODY_INSET
    } else {
        SIDEBAR_LIST_GAP
    };
    let elbow = div()
        .absolute()
        .left(px(TREE_TRUNK_X))
        .top(px(-reach))
        .w(px(TREE_INDENT + Theme::SPACE_SM - TREE_ELBOW_GAP - TREE_TRUNK_X))
        .h(px(TREE_ELBOW_Y + reach))
        .border_l_1()
        .border_b_1()
        .border_color(line)
        .rounded_bl(px(TREE_ELBOW_RADIUS));
    // The trunk carries on where the elbow's curve has left it, so the two
    // never paint the same pixels: a translucent line drawn twice shows as a
    // bright joint.
    let trunk = (!last).then(|| {
        div()
            .absolute()
            .left(px(TREE_TRUNK_X))
            .top(px(TREE_ELBOW_Y - TREE_ELBOW_RADIUS + TREE_TRUNK_HANDOFF))
            .bottom_0()
            .w(px(TREE_ELBOW_RADIUS))
            .border_l_1()
            .border_color(line)
    });
    // Lines first, so a hovered or selected row's wash covers the elbow's tip.
    div()
        .relative()
        .w_full()
        .pl(px(TREE_INDENT))
        .child(elbow)
        .children(trunk)
        .child(row)
        .into_any_element()
}

/// The trunk's start: from just under the project header's icon to the
/// header's foot, where the first row's elbow picks it up.
pub(super) fn project_tree_stem(theme: &Theme) -> AnyElement {
    div()
        .absolute()
        .left(px(TREE_TRUNK_X))
        .top(px(spaces::SIDEBAR_DISCLOSURE_HEADER_HEIGHT / 2.0 + 9.0))
        .bottom_0()
        .w(px(TREE_ELBOW_RADIUS))
        .border_l_1()
        .border_color(tree_line_color(theme))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn the_empty_label_distinguishes_unloaded_filtered_and_settled() {
        let mut state = AppState::new();
        assert_eq!(empty_session_label(&state, None), "Loading sessions…");
        state.apply_chats(Vec::new());
        assert_eq!(empty_session_label(&state, None), "No sessions yet");
        state.apply_chats(vec![
            serde_json::from_value(serde_json::json!({
                "id": "done", "deviceId": "local", "spaceId": "docs",
                "archived": true, "createdAt": Utc::now(),
            }))
            .unwrap(),
        ]);
        assert_eq!(empty_session_label(&state, None), "No active sessions");
        assert_eq!(
            empty_session_label(&state, Some("api")),
            "No sessions in this project"
        );
        assert_eq!(
            empty_session_label(&state, Some("docs")),
            "No active sessions in this project"
        );
    }

    fn project(key: &str, label: &str, day: u32) -> SidebarProject {
        SidebarProject {
            key: key.into(),
            label: label.into(),
            space_id: format!("space-{key}"),
            offline: false,
            created_at: Utc.with_ymd_and_hms(2026, 11, day, 0, 0, 0).unwrap(),
        }
    }

    fn keys<T>(groups: &[(Option<(String, String)>, Vec<T>)]) -> Vec<String> {
        groups
            .iter()
            .map(|(group, _)| group.as_ref().map_or("-".into(), |(key, _)| key.clone()))
            .collect()
    }

    #[test]
    fn every_project_is_listed_in_a_stable_order() {
        let projects = [
            project("repo:web", "web-app", 3),
            project("repo:halterio", "halterio", 1),
            project("docs", "docs-site", 5),
        ];
        // Activity order: web-app's session is newest, then No project.
        let mut groups = vec![
            (
                Some(("home:mac".to_string(), "No project".to_string())),
                vec!["d"],
            ),
            (
                Some(("repo:web".to_string(), "web-app".to_string())),
                vec!["a"],
            ),
            (
                Some(("repo:halterio".to_string(), "halterio".to_string())),
                vec!["b", "c"],
            ),
        ];
        arrange_project_groups(&mut groups, &projects, &[], true);
        assert_eq!(
            keys(&groups),
            ["repo:halterio", "repo:web", "docs", "home:mac"]
        );
        assert!(
            groups[2].1.is_empty(),
            "docs-site is listed without sessions"
        );
        assert_eq!(groups[1].1, ["a"]);
    }

    #[test]
    fn a_set_order_leads_and_empty_projects_can_hide() {
        let projects = [
            project("repo:web", "web-app", 3),
            project("repo:halterio", "halterio", 1),
            project("docs", "docs-site", 5),
        ];
        let mut groups = vec![
            (
                Some(("repo:halterio".to_string(), "halterio".to_string())),
                vec![1],
            ),
            (
                Some(("repo:web".to_string(), "web-app".to_string())),
                vec![2],
            ),
        ];
        arrange_project_groups(&mut groups, &projects, &["repo:web".to_string()], false);
        assert_eq!(keys(&groups), ["repo:web", "repo:halterio"]);
    }

    #[test]
    fn groups_take_the_project_label() {
        let projects = [SidebarProject {
            label: project_label("API server", Some("Studio"), false),
            ..project("repo:api", "API server", 2)
        }];
        let mut groups = vec![(
            Some(("repo:api".to_string(), "API server".to_string())),
            vec![0],
        )];
        arrange_project_groups(&mut groups, &projects, &[], true);
        assert_eq!(groups[0].0.as_ref().unwrap().1, "API server · Studio");
        assert_eq!(
            project_label("mobile", Some("Boat"), true),
            "mobile · Boat, offline"
        );
    }

    #[test]
    fn dragging_a_project_takes_the_target_place() {
        let drawn: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(reorder_projects(&drawn, "a", "c"), ["b", "c", "a", "d"]);
        assert_eq!(reorder_projects(&drawn, "d", "b"), ["a", "d", "b", "c"]);
        assert_eq!(reorder_projects(&drawn, "a", "zz"), ["a", "b", "c", "d"]);
    }
}
