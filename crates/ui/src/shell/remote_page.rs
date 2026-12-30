//! A `localhost` link in a session that runs on another computer
//! (docs/design/cloud-computer.md, "Pages the session runs"). It names a page
//! on that computer, so opening it as written would look on this one.
//!
//! In the browser pane it opens as written, in a context where localhost is
//! that computer (`browser/there`, on Windows so far). Elsewhere it opens at
//! the preview address that reaches the page over the pairing: the tab looks
//! for it and says when there is none (`browser/other_computer`). For the
//! person's own browser it is looked up here first; without one, a Cloud
//! computer's own browser opens the page, and for any other computer the
//! pane takes over. It never opens as written, except in a WSL distro, whose
//! localhost is this computer's too.
use super::*;
use crate::browser::OtherComputer;
use crate::browser::model::{own_localhost, preview_address};
use crate::markdown::render::LinkAction;

/// How long a link for the person's own browser waits for its page: the
/// first list answers at once, a server started a moment ago is a scan away.
const FIND_PAGE: Duration = Duration::from_millis(2500);

/// Web pages open in the browser pane on this platform.
const EMBEDS: bool = cfg!(any(target_os = "macos", target_os = "linux", windows));

impl Shell {
    /// Open `url` from session `source` if it is a page on another computer.
    /// False: it isn't, and opens like any link.
    pub(super) fn open_remote_page(
        &mut self,
        source: &str,
        url: &str,
        action: LinkAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if action == LinkAction::Copy || own_localhost(url).is_none() {
            return false;
        }
        let Some(device) = self.other_computer_of(source, cx) else {
            return false;
        };
        if action == LinkAction::Internal && self.opens_any_port(device.1.as_ref()) {
            self.show_page(url.to_owned(), action, window, cx);
            return true;
        }
        if let Some(page) = self.session_server_address(source, url) {
            self.show_page(page, action, window, cx);
            return true;
        }
        let (id, device) = device;
        let cloud = self.cloud_screen_device(cx).as_deref() == Some(id.as_str());
        let lists_pages = device.as_ref().is_none_or(|device| {
            device.supports(halterio_proto::capabilities::HOST_PREVIEWS_V1)
        });
        if cloud && !lists_pages {
            // Its Halterio lists no pages; its browser shows them anyway.
            self.open_in_cloud_browser(url, window, cx);
            return true;
        }
        if action == LinkAction::Internal && EMBEDS {
            self.show_page(url.to_owned(), action, window, cx);
            return true;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return false;
        };
        let (chat, url, pane) = (source.to_owned(), url.to_owned(), self.panel_key(cx));
        cx.spawn_in(window, async move |this, cx| {
            let timeout = cx.background_executor().timer(FIND_PAGE);
            let found = {
                let url = url.clone();
                async move {
                    let mut updates = engine
                        .client()
                        .subscribe(
                            methods::WATCH_PREVIEWS,
                            serde_json::json!({ "chatId": chat }),
                        )
                        .await
                        .ok()?;
                    while let Some(value) = updates.recv().await {
                        let page = serde_json::from_value(value)
                            .ok()
                            .and_then(|snapshot| preview_address(&url, &snapshot));
                        if page.is_some() {
                            return page;
                        }
                    }
                    None
                }
            };
            let page = match futures::future::select(Box::pin(found), Box::pin(timeout)).await {
                futures::future::Either::Left((page, _)) => page,
                futures::future::Either::Right(_) => None,
            };
            this.update_in(cx, |this, window, cx| {
                // The person moved on to another session.
                if this.panel_key(cx) != pane {
                    return;
                }
                match page {
                    Some(page) => this.show_page(page, action, window, cx),
                    None if cloud => this.open_in_cloud_browser(&url, window, cx),
                    None if !EMBEDS || device.as_ref().is_some_and(wsl_machines::is_distro) => {
                        cx.open_url(&url)
                    }
                    None => this.show_page(url, LinkAction::Internal, window, cx),
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// The computer the session on screen runs on, for its browser tabs.
    /// None: this one.
    pub(super) fn other_computer(&self, cx: &App) -> Option<OtherComputer> {
        let state = self.state.read(cx);
        let id = &state.selected_chat_row()?.device_id;
        if state.local_device_id.as_deref() == Some(id) {
            return None;
        }
        let device = state.devices.iter().find(|device| device.id == *id);
        Some(OtherComputer {
            name: device.map(|device| device.name.clone()).unwrap_or_default(),
            cloud: self.cloud_screen_device(cx).as_ref() == Some(id),
            shares_ports: device.is_some_and(wsl_machines::is_distro),
        })
    }

    /// Whether the browser pane opens any port of `device` at its own address.
    /// Only for a paired computer: the engine answers for the rest, and the
    /// pane then looks for the page's preview.
    fn opens_any_port(&self, device: Option<&halterio_proto::Device>) -> bool {
        cfg!(windows)
            && self.browser_profile.is_some()
            && device
                .is_some_and(|device| device.supports(halterio_proto::capabilities::HOST_PORTS_V1))
    }

    /// The way to the computer of the session on screen, for its tabs.
    #[cfg(windows)]
    pub(super) fn reach_other_computer(&self, cx: &App) -> Option<crate::browser::Reach> {
        let state = self.state.read(cx);
        let id = &state.selected_chat_row()?.device_id;
        if state.local_device_id.as_deref() == Some(id) {
            return None;
        }
        let device = state.devices.iter().find(|device| device.id == *id);
        if !self.opens_any_port(device) {
            return None;
        }
        Some(crate::browser::Reach {
            engine: state.engine()?.clone(),
            device_id: id.clone(),
            root: self.browser_profile.as_ref()?.for_computer(id),
        })
    }

    /// Where a listed server of the session on screen opens in the pane.
    pub(super) fn server_page(
        &self,
        service: &halterio_proto::PreviewService,
        snapshot: &halterio_proto::PreviewSnapshot,
        cx: &App,
    ) -> String {
        let device = || {
            let devices = &self.state.read(cx).devices;
            devices.iter().find(|device| device.id == service.device_id)
        };
        if snapshot.error.is_some() || (snapshot.remote && self.opens_any_port(device())) {
            // Without the previews' proxy the pane opens the port itself, or
            // says why it can't when the server is on another computer.
            return format!("http://localhost:{}/", service.port);
        }
        service.url(snapshot.proxy_port)
    }

    /// The computer `source` runs on, with its row, unless it is this one.
    fn other_computer_of(
        &self,
        source: &str,
        cx: &App,
    ) -> Option<(String, Option<halterio_proto::Device>)> {
        let state = self
            .link_owner(source, cx)
            .map(|(_, state)| state)
            .unwrap_or_else(|| self.state.clone());
        let state = state.read(cx);
        let id = &state.chats.iter().find(|chat| chat.id == source)?.device_id;
        if state.local_device_id.as_deref()? == id {
            return None;
        }
        let device = state.devices.iter().find(|device| device.id == *id);
        Some((id.clone(), device.cloned()))
    }

    /// Open a web address where the person's web links open.
    fn show_page(
        &mut self,
        url: String,
        action: LinkAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if EMBEDS && action == LinkAction::Internal {
            self.set_surfaces_open(true, cx);
            self.add_browser_surface(Some(url), window, cx);
        } else {
            cx.open_url(&url);
        }
    }

    /// A `localhost` link of the session on screen, opened in the pane.
    #[cfg(feature = "cloud-screen-fixture")]
    pub fn fixture_remote_page(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(url.to_owned(), LinkAction::Internal, window, cx);
    }

    /// Show the session's Cloud browser and open `url` in it.
    pub(super) fn open_in_cloud_browser(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = halterio_proto::ScreenView::Browser;
        self.open_cloud_screen(view, window, cx);
        if let Some(screen) = self
            .cloud_screen_device(cx)
            .and_then(|device| self.cloud_screen_of(&device, view))
        {
            screen.update(cx, |screen, cx| screen.open_link(url, window, cx));
        }
    }
}
