//! A `localhost` link in a session that runs on another computer
//! (docs/design/cloud-computer.md, "Pages the session runs"). It names a page
//! on that computer, so opening it as written would look on this one.
//!
//! It opens at the preview address that reaches the page over the pairing,
//! wherever web links open. Without one (an older Halterio there, a server
//! outside the session's project, `https`), a Cloud computer's own browser
//! opens it in the side pane. Any other computer's link opens as written: the
//! person may forward the port themselves, and the browser pane says what it
//! is showing.
use super::*;
use crate::browser::model::{own_localhost, preview_address};
use crate::markdown::render::LinkAction;

/// How long a clicked link waits for the page to be found: the first list
/// answers at once, a server started a moment ago is a scan away.
const FIND_PAGE: Duration = Duration::from_millis(1500);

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
        if let Some(page) = self.session_server_address(source, url) {
            self.show_page(page, action, window, cx);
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
                    None if this.cloud_screen_device(cx).as_deref() == Some(device.as_str()) => {
                        this.open_in_cloud_browser(&url, window, cx)
                    }
                    None => this.show_page(url, action, window, cx),
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// The computer `source` runs on, unless it is this one.
    fn other_computer_of(&self, source: &str, cx: &App) -> Option<String> {
        let state = self
            .link_owner(source, cx)
            .map(|(_, state)| state)
            .unwrap_or_else(|| self.state.clone());
        let state = state.read(cx);
        let device = &state.chats.iter().find(|chat| chat.id == source)?.device_id;
        (state.local_device_id.as_deref()? != device).then(|| device.clone())
    }

    /// Open a web address where the person's web links open.
    fn show_page(
        &mut self,
        url: String,
        action: LinkAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let embedded = cfg!(any(target_os = "macos", target_os = "linux", windows));
        if embedded && action == LinkAction::Internal {
            self.set_surfaces_open(true, cx);
            self.add_browser_surface(Some(url), window, cx);
        } else {
            cx.open_url(&url);
        }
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
