//! A `localhost` address in a session that runs on another computer
//! (docs/design/cloud-computer.md, "Pages the session runs"). It names a page
//! there, so the pane never loads it as written: that would show whatever
//! this computer has on the port. Where the pane can, it opens the address on
//! that computer (`there.rs`). Otherwise it looks for the page's preview
//! address and opens that, or says that there is none and what the person can
//! do.

use std::time::Duration;

use gpui::{AnyElement, Context, FontWeight, IntoElement, Task, Window, div, prelude::*, px};

use super::model::{own_localhost, preview_address};
use super::{BrowserEvent, BrowserSurface};
use crate::settings::widgets::{self, ActionTone};
use crate::theme::Theme;

/// How often the list is looked at, and how many times. A server that just
/// started is a scan (2 s) and its probe away.
const LOOK_EVERY: Duration = Duration::from_millis(250);
const LOOKS: u32 = 24;

/// The computer a tab's session runs on, when it isn't this one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OtherComputer {
    pub name: String,
    /// It has a Cloud browser, which opens its pages itself.
    pub cloud: bool,
    /// Its ports are also this computer's: a WSL distro, whose localhost
    /// Windows forwards. An address without a preview opens as written.
    pub shares_ports: bool,
}

/// An address that is being looked for, or wasn't found.
pub(super) struct Lookup {
    url: String,
    missing: bool,
    _look: Option<Task<()>>,
}

impl Lookup {
    pub(super) fn url(&self) -> &str {
        &self.url
    }
}

/// Whether a preview can carry `url` at all.
fn previewable(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "http"
            && !matches!(url.host(), Some(url::Host::Domain(host)) if host != "localhost")
    })
}

/// Why `url` isn't on screen.
fn reason(url: &str, computer: &str, any_port: bool, proxy_error: Option<&str>) -> String {
    let port = own_localhost(url).unwrap_or_default();
    if any_port {
        return format!(
            "Nothing answered on port {port} of {computer}. Check that the server is running there and that the computer is on."
        );
    }
    if let Some(error) = proxy_error {
        return error.to_owned();
    }
    if !previewable(url) {
        return format!(
            "Halterio opens plain http://localhost pages from {computer}, and this address is something else."
        );
    }
    format!(
        "Halterio found no page on port {port} of {computer}. Check that the server is running there, in a project Halterio knows, and that both computers have the latest Halterio."
    )
}

impl BrowserSurface {
    /// The computer the tab's session runs on; None on this one.
    pub fn set_other_computer(&mut self, computer: Option<OtherComputer>) {
        self.remote = computer.is_some();
        self.other_computer = computer.unwrap_or_default();
    }

    /// `url` as this computer reaches it: itself, or a page's preview
    /// address. None when the pane looks for it, or says it isn't there.
    pub(super) fn reachable(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.lookup = None;
        if !self.remote || self.embedded || own_localhost(&url).is_none() {
            return Some(url);
        }
        #[cfg(windows)]
        if self.go_there(&url, window, cx) {
            return None;
        }
        if let Some(page) = preview_address(&url, &self.previews) {
            return Some(page);
        }
        self.look_for(url, window, cx);
        None
    }

    pub(super) fn look_for(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show_lookup(&url, cx);
        let shares_ports = self.other_computer.shares_ports;
        if !previewable(&url) {
            if shares_ports {
                self.open_page(url, window, cx);
                return;
            }
            self.give_up(url, window, cx);
        } else {
            let wanted = url.clone();
            let look = cx.spawn_in(window, async move |this, cx| {
                for look in 1..=LOOKS {
                    cx.background_executor().timer(LOOK_EVERY).await;
                    let done = this.update_in(cx, |this, window, cx| {
                        if let Some(page) = preview_address(&wanted, &this.previews) {
                            this.open_page(page, window, cx);
                            return true;
                        }
                        if look < LOOKS {
                            return false;
                        }
                        if shares_ports {
                            this.open_page(wanted.clone(), window, cx);
                        } else if let Some(lookup) = &mut this.lookup {
                            lookup.missing = true;
                            cx.notify();
                        }
                        true
                    });
                    if done.unwrap_or(true) {
                        return;
                    }
                }
            });
            self.wait_for(url, look, window, cx);
        }
    }

    /// Say that `url` is looked for, until `look` opens it.
    pub(super) fn wait_for(
        &mut self,
        url: String,
        look: Task<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_lookup(url, Some(look), window, cx);
    }

    /// Say that `url` isn't there.
    pub(super) fn give_up(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.set_lookup(url, None, window, cx);
    }

    fn set_lookup(
        &mut self,
        url: String,
        look: Option<Task<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_lookup(&url, cx);
        self.lookup = Some(Lookup {
            url,
            missing: look.is_none(),
            _look: look,
        });
        window.focus(&self.focus, cx);
        cx.emit(BrowserEvent::Changed);
        cx.notify();
    }

    /// Clear the page for `url`, which has none yet.
    fn show_lookup(&mut self, url: &str, cx: &mut Context<Self>) {
        self.leave_page(cx);
        self.page = super::model::PageState {
            url: Some(url.to_owned()),
            ..Default::default()
        };
        self.address
            .update(cx, |input, cx| input.set_text(url.to_owned(), cx));
        self.address_edited = false;
        self.validation = None;
    }

    /// The other computer's name, for a sentence.
    pub(super) fn computer(&self) -> &str {
        match self.other_computer.name.trim() {
            "" => "the other computer",
            name => name,
        }
    }

    /// Whether what shows was asked of the computer itself.
    fn asked_there(&self) -> bool {
        #[cfg(windows)]
        return self.is_there();
        #[cfg(not(windows))]
        false
    }

    /// What shows instead of the page while it is looked for or missing.
    pub(super) fn lookup_body(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lookup = self.lookup.as_ref()?;
        let port = own_localhost(&lookup.url).unwrap_or_default();
        let computer = self.computer();
        let (title, text) = if lookup.missing {
            (
                format!("Can’t open localhost:{port}"),
                reason(
                    &lookup.url,
                    computer,
                    self.asked_there(),
                    self.previews.error.as_deref(),
                ),
            )
        } else {
            (
                format!("Looking for localhost:{port}…"),
                format!("It runs on {computer}."),
            )
        };
        let button = |id: &'static str, label: &'static str, filled: bool| {
            let tone = if filled {
                ActionTone::Filled
            } else {
                ActionTone::Quiet
            };
            widgets::text_action(theme, tone, label)
                .id(id)
                .role(gpui::Role::Button)
                .debug_selector(move || id.into())
        };
        let cloud = self.other_computer.cloud;
        let actions = div()
            .mt(px(6.0))
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(8.0))
            .when(cloud, |el| {
                el.child(
                    button("browser-open-in-cloud", "Open in Cloud browser", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(lookup) = &this.lookup {
                                cx.emit(BrowserEvent::CloudBrowser(lookup.url.clone()));
                            }
                        }),
                    ),
                )
            })
            .child(
                button("browser-look-again", "Try again", !cloud).on_click(cx.listener(
                    |this, _, window, cx| {
                        if let Some(lookup) = this.lookup.take() {
                            this.navigate(&lookup.url, window, cx);
                        }
                    },
                )),
            )
            // For a port the person forwards themselves.
            .child(
                button("browser-open-here", "Open on this computer", false).on_click(cx.listener(
                    |this, _, window, cx| {
                        if let Some(lookup) = this.lookup.take() {
                            #[cfg(windows)]
                            this.enter(false, cx);
                            this.open_page(lookup.url, window, cx);
                        }
                    },
                )),
            );
        Some(
            div()
                .id("browser-lookup")
                .debug_selector(|| "browser-lookup".into())
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .p(px(24.0))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(340.0))
                        .text_center()
                        .text_size(crate::typography::ui_rems(12.0))
                        .line_height(px(19.0))
                        .text_color(theme.text_muted)
                        .child(text),
                )
                .when(lookup.missing, |el| el.child(actions))
                .into_any_element(),
        )
    }

    /// The address that is looked for, and whether it is given up.
    #[cfg(test)]
    pub(crate) fn looking_for(&self) -> Option<(&str, bool)> {
        self.lookup
            .as_ref()
            .map(|lookup| (lookup.url.as_str(), lookup.missing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_names_the_port_and_the_computer() {
        let closed = reason("https://localhost:5173/a", "Studio", true, Some("7331"));
        assert!(closed.contains("answered on port 5173 of Studio"), "{closed}");
        let missing = reason("http://localhost:5173/a", "Studio", false, None);
        assert!(missing.contains("port 5173 of Studio"), "{missing}");
        for url in ["https://localhost:5173/", "http://admin.localhost:5173/"] {
            assert!(!previewable(url));
            assert!(reason(url, "Studio", false, None).contains("plain http://localhost"));
        }
        assert!(previewable("http://127.0.0.1:5173/"));
        // The previews' own trouble explains more than a missing page.
        assert_eq!(
            reason("http://localhost:5173/", "Studio", false, Some("Port 7331 is taken.")),
            "Port 7331 is taken."
        );
    }
}
