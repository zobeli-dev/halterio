//! Cloud desktop and Cloud browser in a session's side pane: the screen of
//! the Cloud computer the session runs on (`crate::cloud_screen`). Offered
//! in the surface picker and the `+` menu only for a session on a Cloud
//! computer.
//!
//! A computer plays each view to one window at a time, so there is one
//! surface per computer and view, shared by every session on that computer:
//! each session keeps its own tab, and they all show the same stream.

use std::collections::HashMap;

use halterio_proto::ScreenView;

use super::*;
use crate::cloud_screen::{CloudScreen, CloudScreenEvent};

#[derive(Default)]
pub(super) struct CloudScreenPane {
    seq: u64,
    screens: HashMap<u64, (Entity<CloudScreen>, Subscription)>,
    /// The surface of each computer (its device id) and view.
    ids: HashMap<(String, ScreenView), u64>,
}

impl Shell {
    /// The Cloud computer the session on screen runs on, as a device, when
    /// its provider's machines have a screen.
    pub(super) fn cloud_screen_device(&self, cx: &App) -> Option<String> {
        if !matches!(self.route, Route::Chat) {
            return None;
        }
        let state = self.state.read(cx);
        let chat = state.selected_chat_row()?;
        (state.is_cloud_computer(&chat.device_id)
            && state
                .listed_cloud_computer(&chat.device_id)
                .is_none_or(|computer| computer.has_screen()))
        .then(|| chat.device_id.clone())
    }

    /// "On Cloud computer", over the picker's rows for that computer.
    pub(super) fn cloud_screen_caption(&self, cx: &App) -> Option<SharedString> {
        let device = self.cloud_screen_device(cx)?;
        let name = self.state.read(cx).cloud_computer_devices.get(&device)?;
        Some(format!("On {name}").into())
    }

    /// The session on screen runs on a Cloud computer whose screen can show.
    pub(super) fn cloud_screen_offered(&self, cx: &App) -> bool {
        self.cloud_screen_device(cx).is_some()
    }

    /// Show the session's Cloud computer in its pane: `view` of it.
    pub(super) fn open_cloud_screen(
        &mut self,
        view: ScreenView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(device) = self.cloud_screen_device(cx) else {
            return;
        };
        let id = match self.cloud_screen.ids.get(&(device.clone(), view)) {
            Some(id) => *id,
            None => {
                self.cloud_screen.seq += 1;
                let id = self.cloud_screen.seq;
                let state = self.state.clone();
                let screen = cx.new(|cx| CloudScreen::new(state, device.clone(), view, window, cx));
                let sub = cx.subscribe_in(&screen, window, move |this, _, event, window, cx| {
                    match event {
                        CloudScreenEvent::Changed => cx.notify(),
                        CloudScreenEvent::Close => {
                            this.close_right_surface(RightSurface::CloudScreen(id), window, cx)
                        }
                        CloudScreenEvent::OpenDesktop => {
                            // Only for the session looking at it.
                            if this.resolved_right_active(cx) == RightSurface::CloudScreen(id) {
                                this.open_cloud_screen(ScreenView::Desktop, window, cx)
                            }
                        }
                    }
                });
                self.cloud_screen.screens.insert(id, (screen, sub));
                self.cloud_screen.ids.insert((device, view), id);
                id
            }
        };
        let key = self.panel_key(cx);
        let tabs = self.right_tabs.entry(key).or_default();
        if !tabs.contains(&RightSurface::CloudScreen(id)) {
            tabs.push(RightSurface::CloudScreen(id));
        }
        self.set_right_active(RightSurface::CloudScreen(id), cx);
        self.set_surfaces_open(true, cx);
    }

    /// The tab's title and icon.
    pub(super) fn cloud_screen_tab(
        &self,
        id: u64,
        cx: &App,
    ) -> Option<(SharedString, &'static str)> {
        let (screen, _) = self.cloud_screen.screens.get(&id)?;
        let view = screen.read(cx).view();
        Some((
            crate::cloud_screen::tab_title(view).into(),
            crate::cloud_screen::tab_icon(view),
        ))
    }

    pub(super) fn cloud_screen_busy(&self, id: u64, cx: &App) -> bool {
        self.cloud_screen
            .screens
            .get(&id)
            .is_some_and(|(screen, _)| screen.read(cx).busy())
    }

    /// A session closed its tab. The surface goes once no session shows it.
    pub(super) fn close_cloud_screen(&mut self, id: u64, cx: &mut Context<Self>) {
        let shown = self
            .right_tabs
            .values()
            .any(|tabs| tabs.contains(&RightSurface::CloudScreen(id)));
        if shown {
            return;
        }
        if let Some((screen, _)) = self.cloud_screen.screens.remove(&id) {
            // Ends the stream now, whatever still holds the entity.
            screen.update(cx, |screen, cx| screen.close(cx));
        }
        self.cloud_screen.ids.retain(|_, other| *other != id);
    }

    /// A session is gone: its tabs no longer hold a surface open.
    pub(super) fn forget_cloud_screens(&mut self, panel_key: &str, cx: &mut Context<Self>) {
        let Some(tabs) = self.right_tabs.get_mut(panel_key) else {
            return;
        };
        let mut closed = Vec::new();
        tabs.retain(|surface| match surface {
            RightSurface::CloudScreen(id) => {
                closed.push(*id);
                false
            }
            _ => true,
        });
        for id in closed {
            self.close_cloud_screen(id, cx);
        }
    }

    /// Tell each surface whether it is the one on screen. Returns whether a
    /// native page may be showing.
    pub(super) fn sync_cloud_screen_presentation(
        &mut self,
        active: bool,
        dragging: bool,
        resize_inset: Pixels,
        occlusion: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.cloud_screen.screens.is_empty() {
            return false;
        }
        let selected = self.resolved_right_active(cx);
        let keymap = self.settings.keymap.clone();
        let screens: Vec<(u64, Entity<CloudScreen>)> = self
            .cloud_screen
            .screens
            .iter()
            .map(|(id, (screen, _))| (*id, screen.clone()))
            .collect();
        let mut native = false;
        for (id, screen) in screens {
            let shown = active && selected == RightSurface::CloudScreen(id);
            screen.update(cx, |screen, cx| {
                screen.set_presented(
                    shown,
                    dragging,
                    resize_inset,
                    occlusion,
                    &keymap,
                    window,
                    cx,
                );
                native |= screen.shows_native_page();
            });
        }
        native
    }

    /// The surface showing `view` of the computer `device`, if one is open.
    pub(super) fn cloud_screen_of(
        &self,
        device: &str,
        view: ScreenView,
    ) -> Option<Entity<CloudScreen>> {
        let id = self.cloud_screen.ids.get(&(device.to_owned(), view))?;
        self.cloud_screen
            .screens
            .get(id)
            .map(|(screen, _)| screen.clone())
    }

    pub(super) fn render_cloud_screen(&self, id: u64) -> Option<AnyElement> {
        self.cloud_screen
            .screens
            .get(&id)
            .map(|(screen, _)| screen.clone().into_any_element())
    }

    /// The surface picker of a session on a Cloud computer, for fixtures.
    #[cfg(feature = "cloud-screen-fixture")]
    pub fn fixture_cloud_screen_picker(&mut self, cx: &mut Context<Self>) {
        self.set_surfaces_open(true, cx);
    }

    /// Open `view` of the session's Cloud computer, for fixtures.
    #[cfg(feature = "cloud-screen-fixture")]
    pub fn fixture_cloud_screen(
        &mut self,
        view: ScreenView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<CloudScreen>> {
        self.open_cloud_screen(view, window, cx);
        let device = self.cloud_screen_device(cx)?;
        self.cloud_screen_of(&device, view)
    }
}
