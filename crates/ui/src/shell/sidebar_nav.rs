//! The sidebar's primary nav, under the project filter: New session,
//! Automations and Pull requests (sidebar-redesign §3.3). Every
//! destination follows the filter: the chosen project, or every project under
//! "All projects". Each row can be hidden from the sidebar's View menu
//! (⋯ → Navigation).

use super::*;
use halterio_proto::ChangeRequestState;
use std::collections::HashSet;

const NAV_ROW_HEIGHT: f32 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NavItem {
    NewSession,
    Automations,
    PullRequests,
    /// Halterio: only for people with Cloud (a plan or a Cloud computer).
    Cloud,
}

impl NavItem {
    pub(super) const ALL: [NavItem; 4] = [
        NavItem::NewSession,
        NavItem::Automations,
        NavItem::PullRequests,
        NavItem::Cloud,
    ];

    fn id(self) -> &'static str {
        match self {
            NavItem::NewSession => "sidebar-nav-new-session",
            NavItem::Automations => "sidebar-nav-automations",
            NavItem::PullRequests => "sidebar-nav-pull-requests",
            NavItem::Cloud => "sidebar-nav-cloud",
        }
    }

    /// Its `sidebar_hidden_items` key. Stable: it is stored.
    pub(super) fn key(self) -> &'static str {
        match self {
            NavItem::NewSession => "new-session",
            NavItem::Automations => "automations",
            NavItem::PullRequests => "pull-requests",
            NavItem::Cloud => "cloud",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            NavItem::NewSession => "New session",
            NavItem::Automations => "Automations",
            NavItem::PullRequests => "Pull requests",
            NavItem::Cloud => "Cloud",
        }
    }

    pub(super) fn glyph(self) -> &'static str {
        match self {
            NavItem::NewSession => icons::PEN_NEW_SQUARE,
            NavItem::Automations => icons::CLOCK_CIRCLE,
            NavItem::PullRequests => icons::PULL_REQUEST,
            NavItem::Cloud => icons::CLOUD,
        }
    }
}

/// Distinct open pull requests linked to sessions in scope: the nav badge.
fn open_pull_request_count(state: &AppState, filter: Option<&str>) -> usize {
    let in_filter = state.project_filter(filter);
    state
        .visible_chats()
        .filter(|chat| in_filter(chat))
        .filter_map(|chat| state.change_request_for_chat(chat))
        .filter(|pr| pr.state == ChangeRequestState::Open)
        .map(|pr| pr.url.as_str())
        .collect::<HashSet<_>>()
        .len()
}

fn nav_hint(theme: &Theme, hint: SharedString) -> AnyElement {
    div()
        .flex_none()
        .text_size(crate::typography::ui_rems(12.0))
        .font_family(theme.font_mono.clone())
        .text_color(theme.text_faint)
        .child(hint)
        .into_any_element()
}

fn nav_badge(theme: &Theme, count: usize) -> AnyElement {
    div()
        .flex_none()
        .min_w(px(20.0))
        .h(px(18.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(crate::theme::ink(0.08))
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(SharedString::from(count.to_string()))
        .into_any_element()
}

impl Shell {
    /// Whether an optional sidebar piece shows: every one does until the
    /// user hides it from the View menu.
    pub(super) fn sidebar_item_shown(&self, key: &str) -> bool {
        !self.settings.sidebar_hidden_items.contains(key)
    }

    pub(super) fn toggle_sidebar_item(&mut self, key: &str) {
        let hidden = &mut self.settings.sidebar_hidden_items;
        if !hidden.remove(key) {
            hidden.insert(key.to_string());
        }
    }

    pub(super) fn render_sidebar_nav(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (on_canvas, pull_requests) = {
            let state = self.state.read(cx);
            (
                state.selected_chat.is_none(),
                open_pull_request_count(state, self.settings.space_filter.as_deref()),
            )
        };
        // Only while the shortcut's modifier is held, like the session rows'
        // jump chips; re-checked here so it drops the frame a popover opens.
        let hint: Option<SharedString> = (self.new_session_hint
            && !self.overlay_owns_keyboard(cx))
        .then(|| {
            crate::settings::badge_combo(self.settings.keymap.get(ShortcutId::NewSession)).into()
        });
        let mut rows = div()
            .id("sidebar-nav")
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(Theme::SPACE_SM))
            .pb(px(6.0));
        let cloud = crate::cloud_sandbox::page::CloudOverview::offered(self.state.read(cx));
        let shown: Vec<NavItem> = NavItem::ALL
            .into_iter()
            .filter(|item| self.sidebar_item_shown(item.key()))
            .filter(|item| *item != NavItem::Cloud || cloud)
            .collect();
        // The page watches the engine from the first sidebar paint that has
        // one, so its inbox count and the run glyphs show before it's opened.
        let automations_unread = if shown.contains(&NavItem::Automations)
            && self.state.read(cx).engine().is_some()
        {
            self.automations_page(cx).read(cx).unread()
        } else {
            0
        };
        // Pages customizations add (docs/customizations.md, `#page`), after
        // Halterio's own items.
        let pages = crate::customizations::pages(cx);
        if shown.is_empty() && pages.is_empty() {
            return div().into_any_element();
        }
        for item in shown {
            let active = match item {
                NavItem::NewSession => matches!(self.route, Route::Chat) && on_canvas,
                NavItem::Automations => matches!(self.route, Route::Automations),
                NavItem::PullRequests => matches!(self.route, Route::PullRequests),
                NavItem::Cloud => matches!(self.route, Route::Cloud),
            };
            let trailing = match item {
                NavItem::NewSession => hint.clone().map(|hint| nav_hint(theme, hint)),
                NavItem::PullRequests => {
                    (pull_requests > 0).then(|| nav_badge(theme, pull_requests))
                }
                NavItem::Automations => {
                    (automations_unread > 0).then(|| nav_badge(theme, automations_unread))
                }
                NavItem::Cloud => None,
            };
            rows = rows.child(self.render_sidebar_nav_row(item, active, trailing, theme, cx));
        }
        for page in pages {
            let active = self.route == Route::Customization(page.handle);
            rows = rows.child(self.render_customization_nav_row(page, active, theme, cx));
        }
        rows.into_any_element()
    }

    fn render_sidebar_nav_row(
        &self,
        item: NavItem,
        active: bool,
        trailing: Option<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        nav_row(item.id().into(), item.label().into(), item.glyph(), active, theme)
            .on_click(cx.listener(move |this, _, _, cx| this.activate_sidebar_nav(item, cx)))
            .children(trailing)
            .into_any_element()
    }

    /// The sidebar item of a page a customization adds: drawn as Halterio's
    /// own items are, from the title and the glyph it named.
    fn render_customization_nav_row(
        &self,
        page: crate::customizations::Page,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id: SharedString = format!("sidebar-nav-customization-{}", page.id).into();
        let handle = page.handle;
        nav_row(id, page.title.into(), page.glyph, active, theme)
            .on_click(cx.listener(move |this, _, _, cx| this.open_customization_page(handle, cx)))
            .into_any_element()
    }

    /// Open the page a customization added to the sidebar's navigation.
    pub(super) fn open_customization_page(&mut self, handle: u64, cx: &mut Context<Self>) {
        self.open_nav_page(Route::Customization(handle), NavEntry::Customization(handle), cx);
    }
}

/// One row of the sidebar's nav: a glyph and a label, lit while `active`.
/// Halterio's own items and customizations' pages are the same row.
fn nav_row(
    id: SharedString,
    label: SharedString,
    glyph: &'static str,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (debug_id, hover_id) = (id.clone(), id.clone());
    {
        div()
            .id(id.clone())
            .debug_selector(move || debug_id.to_string())
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .tab_index(0)
            .focus_visible(|style| style.border_2().border_color(theme.accent))
            .h(px(NAV_ROW_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(Theme::SPACE_SM))
            .rounded(px(8.0))
            .text_size(crate::typography::ui_rems(13.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if active {
                theme.text
            } else {
                motion::hover_blend(&id, theme.text.opacity(0.8), theme.text)
            })
            .bg({
                // Themes that author their sidebar (Night) own the nav fills.
                let (fill, hover) = if theme.shell.authored_sidebar {
                    (theme.shell.nav_active, theme.shell.nav_hover)
                } else {
                    (theme.glass_hover(), theme.glass_hover())
                };
                if active {
                    fill
                } else {
                    motion::hover_blend(&id, hover.opacity(0.0), hover)
                }
            })
            .on_hover(motion::hover_listener(hover_id))
            .cursor_pointer()
            .child(
                icon(glyph)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(if active { theme.text } else { theme.text_muted }),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
    }
}

impl Shell {
    fn activate_sidebar_nav(&mut self, item: NavItem, cx: &mut Context<Self>) {
        match item {
            NavItem::NewSession => self.open_new_session(None, cx),
            NavItem::PullRequests => self.open_pull_requests(cx),
            NavItem::Automations => {
                self.open_nav_page(Route::Automations, NavEntry::Automations, cx)
            }
            NavItem::Cloud => self.open_cloud_overview(cx),
        }
    }

    /// The Cloud page: what runs, and where to stop it.
    pub(crate) fn open_cloud_overview(&mut self, cx: &mut Context<Self>) {
        self.open_nav_page(Route::Cloud, NavEntry::Cloud, cx)
    }

    pub(super) fn open_nav_page(&mut self, route: Route, entry: NavEntry, cx: &mut Context<Self>) {
        if self.route != route {
            self.set_route(route, cx);
        }
        if self.nav.current() != &entry {
            self.nav.push(entry);
        }
        self.close_user_menu(cx);
        self.close_chat_menu(cx);
        cx.notify();
    }

    /// A chat that is an automation's run (the sidebar's clock glyph).
    pub(super) fn is_automation_chat(&self, chat_id: &str, cx: &App) -> bool {
        self.automations_page.as_ref().is_some_and(|(page, _, _)| {
            page.read(cx).is_automation_chat(chat_id)
        })
    }

    /// The Automations page entity, made on first use and watching the
    /// engine once one is attached.
    pub(super) fn automations_page(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<crate::automations::AutomationsPage> {
        if self.automations_page.is_none() {
            let state = self.state.clone();
            let page = cx.new(|cx| crate::automations::AutomationsPage::new(state, cx));
            let events = cx.subscribe(&page, |shell: &mut Shell, _, event, cx| match event {
                crate::automations::AutomationsPageEvent::OpenChat(chat) => {
                    shell.open_chat(chat.clone(), cx)
                }
                crate::automations::AutomationsPageEvent::CreateWithAgent { project, prompt } => {
                    shell.open_new_session(project.clone(), cx);
                    let prompt = prompt.clone();
                    shell
                        .composer
                        .update(cx, |composer, cx| composer.prefill(prompt, cx));
                }
            });
            // Its inbox count and run glyphs show in the sidebar.
            let changes = cx.observe(&page, |_, _, cx| cx.notify());
            self.automations_page = Some((page, events, changes));
        }
        let page = self
            .automations_page
            .as_ref()
            .expect("made above")
            .0
            .clone();
        page.update(cx, |page, cx| page.ensure_watch(cx));
        page
    }

    /// The Cloud page, made on first open.
    pub(super) fn cloud_overview(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<crate::cloud_sandbox::page::CloudOverview> {
        use crate::cloud_sandbox::page::{CloudOverview, CloudOverviewEvent};
        if let Some((page, _)) = &self.cloud_overview {
            return page.clone();
        }
        let state = self.state.clone();
        let page = cx.new(|cx| CloudOverview::new(state, cx));
        let events = cx.subscribe(&page, |shell: &mut Shell, _, event, cx| match event {
            CloudOverviewEvent::OpenChat(chat) => shell.open_chat(chat.clone(), cx),
            CloudOverviewEvent::OpenSandbox(chat, name) => {
                shell.open_chat(chat.clone(), cx);
                // The selection lands now, so the surface opens on it.
                let state = shell.state.clone();
                shell.on_state_changed(&state, cx);
                shell.open_sandbox_surface(None, cx);
                shell.select_sandbox(name.clone(), cx);
            }
            CloudOverviewEvent::Interrupt(chat) => {
                let chat = chat.clone();
                shell
                    .composer
                    .update(cx, |composer, cx| composer.interrupt_chat(chat, cx));
            }
            CloudOverviewEvent::OpenSettings => {
                shell.open_settings(SettingsSection::Cloud, cx)
            }
        });
        self.cloud_overview = Some((page.clone(), events));
        page
    }

    pub(super) fn render_cloud_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.cloud_overview(cx).into_any_element()
    }

    pub(super) fn render_automations_page(
        &mut self,
        _theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.automations_page(cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;
    use halterio_proto::{Chat, Space};

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-07-19T12:00:00Z")
            .unwrap()
            .to_utc()
            + TimeDelta::minutes(minutes)
    }

    fn chat(id: &str, space: &str, cwd: &str, minutes: i64) -> Chat {
        Chat {
            id: id.into(),
            device_id: "dev".into(),
            title: Some(id.into()),
            archived: false,
            cwd: Some(cwd.into()),
            branch: None,
            checkout_id: None,
            source_context: None,
            config: None,
            last_message_preview: None,
            last_message_at: Some(at(minutes)),
            created_at: at(0),
            harness_session_id: None,
            harness_session_cwd: None,
            harness_session_harness: None,
            parent_chat_id: None,
            space_id: Some(space.into()),
            last_seen_at: None,
            room_gen: None,
            continued_from: None,
            continued_to: None,
        }
    }

    fn space(id: &str, path: &str) -> Space {
        Space {
            id: id.into(),
            device_id: "dev".into(),
            path: path.into(),
            name: None,
            git_detected: true,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            github_repo: None,
            created_at: at(0),
        }
    }

    fn state() -> AppState {
        let mut state = AppState::new();
        state.apply_spaces(vec![space("web", "/w/web"), space("api", "/w/api")]);
        let mut archived = chat("archived", "web", "/w/web", 9);
        archived.archived = true;
        state.apply_chats(vec![
            chat("web-dirty", "web", "/w/web", 1),
            chat("api-dirty", "api", "/w/api", 2),
            chat("api-clean", "api", "/w/api-clean", 3),
            archived,
        ]);
        state
    }

    #[test]
    fn pull_request_badge_counts_nothing_without_pull_requests() {
        let state = state();
        assert_eq!(open_pull_request_count(&state, None), 0);
        assert_eq!(open_pull_request_count(&state, Some("api")), 0);
    }
}
