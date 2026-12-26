//! The Computer surface: the app (or screen) a chat's agent is using through
//! Computer Use, live in that session's side pane. It shows the latest image
//! the agent saw, which app it is in and what it just did, and a Stop button
//! that turns Computer Use off.
//!
//! Once Computer Use is used from this app, the first time a chat's agent
//! looks at something the pane opens on this surface for that chat (once per
//! chat per app run); the surface picker opens it by hand. Everything shown
//! comes from [`ComputerUseFeed`].

use super::*;
use crate::computer_use_feed::ComputerUseFeed;
use halterio_engine::computer_use::{ComputerUseView, FrameKind, PermissionKind};

pub(super) struct ComputerPane {
    feed: Option<Entity<ComputerUseFeed>>,
    /// Chats whose pane already opened on the surface by itself.
    opened: std::collections::HashSet<String>,
    _feed_sub: Option<Subscription>,
}

impl ComputerPane {
    pub(super) fn new(state: Entity<AppState>, cx: &mut Context<Shell>) -> Self {
        if !crate::computer_use_command::offered() {
            return Self {
                feed: None,
                opened: Default::default(),
                _feed_sub: None,
            };
        }
        let feed = crate::computer_use_feed::feed(&state, cx);
        let sub = cx.observe(&feed, |shell: &mut Shell, _, cx| shell.on_computer_feed(cx));
        Self {
            feed: Some(feed),
            opened: Default::default(),
            _feed_sub: Some(sub),
        }
    }
}

impl Shell {
    fn computer_view<'a>(&self, cx: &'a App) -> Option<&'a ComputerUseView> {
        self.computer.feed.as_ref()?.read(cx).view()
    }

    /// The view belongs to the chat on screen.
    fn computer_is_ours(&self, view: &ComputerUseView) -> bool {
        !self.active_chat.is_empty() && view.owner.as_deref() == Some(self.active_chat.as_str())
    }

    pub(super) fn computer_tab_title(&self, cx: &App) -> SharedString {
        match self.computer_view(cx) {
            Some(view) if self.computer_is_ours(view) => match &view.app {
                Some(app) => format!("Computer · {app}").into(),
                None => "Computer · Screen".into(),
            },
            _ => "Computer".into(),
        }
    }

    pub(super) fn computer_busy(&self, cx: &App) -> bool {
        self.computer_view(cx)
            .is_some_and(|view| view.busy && self.computer_is_ours(view))
    }

    /// Show the Computer surface in this chat's pane.
    pub(super) fn open_computer_surface(&mut self, cx: &mut Context<Self>) {
        crate::computer_use_feed::start(cx);
        let key = self.panel_key(cx);
        let tabs = self.right_tabs.entry(key).or_default();
        if !tabs.contains(&RightSurface::Computer) {
            tabs.push(RightSurface::Computer);
        }
        self.set_right_active(RightSurface::Computer, cx);
        self.set_surfaces_open(true, cx);
    }

    /// Show `view` on the surface, for the fixture.
    pub fn fixture_show_computer(&mut self, view: ComputerUseView, cx: &mut Context<Self>) {
        if let Some(feed) = self.computer.feed.clone() {
            feed.update(cx, |feed, cx| feed.show(view, cx));
        }
        self.open_computer_surface(cx);
    }

    /// Open the surface the first time this chat's agent looks at something.
    fn on_computer_feed(&mut self, cx: &mut Context<Self>) {
        let owned_frame = self
            .computer_view(cx)
            .is_some_and(|view| self.computer_is_ours(view) && view.frame.is_some());
        if owned_frame && self.computer.opened.insert(self.active_chat.clone()) {
            self.open_computer_surface(cx);
        }
        cx.notify();
    }

    pub(super) fn render_computer_surface(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let view = self.computer_view(cx).cloned().unwrap_or_default();
        let image = self
            .computer
            .feed
            .as_ref()
            .and_then(|feed| feed.read(cx).image());
        let ours = self.computer_is_ours(&view);
        let muted = theme.text_muted;
        let note = |text: String| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(muted)
                .child(SharedString::from(text))
        };

        let title = if !view.enabled {
            "Computer Use is off".to_string()
        } else if !ours {
            "Computer".to_string()
        } else {
            match (&view.app, view.frame.as_ref().map(|f| f.kind)) {
                (Some(app), _) => format!("{app} · in the background"),
                (None, Some(FrameKind::Zoom)) => "Screen · zoomed in".into(),
                (None, Some(_)) => "Screen".into(),
                (None, None) => "Waiting for the agent".into(),
            }
        };
        let status = if !view.enabled {
            None
        } else if ours && view.busy {
            Some(crate::settings::widgets::badge_active(&theme, "Working"))
        } else if ours {
            Some(crate::settings::widgets::badge(&theme, "Idle"))
        } else {
            None
        };
        let accent = theme.accent;
        let stop = view.enabled.then(|| {
            crate::settings::widgets::ghost_action(&theme)
                .id("computer-surface-stop")
                .role(gpui::Role::Button)
                .aria_label("Stop Computer Use")
                .tab_index(0)
                .focus_visible(move |s| s.border_2().border_color(accent))
                .cursor_pointer()
                .child("Stop")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(feed) = this.computer.feed.clone() {
                        feed.update(cx, |feed, cx| feed.set_enabled(false, cx));
                    }
                }))
        });
        let toolbar = crate::surface_chrome::toolbar(&theme)
            .child(
                icon(icons::LAPTOP)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(title)),
            )
            .children(status)
            .children(stop);

        let computer = if cfg!(target_os = "macos") {
            "Mac"
        } else {
            "PC"
        };
        let body: AnyElement = if !view.enabled {
            centered(note(format!(
                "Agents can use apps on this {computer} in the background once Computer Use is \
                 on: start a task with /computer-use, or turn it on in Settings → Computer Use."
            )))
        } else if !ours && view.owner.is_some() {
            centered(note(
                "Computer Use is working for another session. Its view shows there.".into(),
            ))
        } else {
            match image {
                Some(image) if ours => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .bg(theme.wash(0.06))
                            .child(
                                gpui::img(image)
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Contain),
                            ),
                    )
                    .children(view.last_action.clone().map(|a| note(format!("Last: {a}"))))
                    .children(
                        view.last_note
                            .clone()
                            .filter(|text| !text.is_empty())
                            .map(note),
                    )
                    .into_any_element(),
                _ => centered(note(empty_message(&view, computer))),
            }
        };
        div()
            .id("computer-surface")
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

/// What the surface says before there's an image to show.
fn empty_message(view: &ComputerUseView, computer: &str) -> String {
    let no_capture = view
        .permissions
        .iter()
        .any(|p| p.kind == PermissionKind::ScreenRecording && !p.granted);
    if no_capture {
        return "Allow Screen Recording for Halterio in System Settings to see the app the agent \
                is using here."
            .into();
    }
    format!(
        "Nothing yet. When the agent looks at an app, its window shows here while it works in \
         the background, and you can keep using your {computer}."
    )
}

fn centered(content: gpui::Div) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(div().max_w(px(320.0)).text_center().child(content))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use halterio_engine::computer_use::Permission;

    use super::*;

    #[test]
    fn the_empty_surface_names_a_missing_permission() {
        let mut view = ComputerUseView::default();
        assert!(empty_message(&view, "Mac").starts_with("Nothing yet"));
        view.permissions = vec![Permission {
            kind: PermissionKind::ScreenRecording,
            granted: false,
        }];
        assert!(empty_message(&view, "Mac").contains("Screen Recording"));
    }
}
