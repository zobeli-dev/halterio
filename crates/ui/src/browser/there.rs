//! Pages of another computer at their own address (docs/design/
//! cloud-computer.md, "Pages the session runs"). In a session that runs
//! elsewhere, `localhost` is that computer: its pages load in a browser
//! context of their own, whose proxy on this computer reaches any loopback
//! port there. The address stays `http://localhost:5173`, so the page's
//! cookies, sign-ins, calls to other ports and hot reload work as they do
//! there.
//!
//! Only its loopback is open there. A page that leads elsewhere continues in
//! the ordinary context, where the person's sign-ins are, and one that leads
//! back to `localhost` returns.

use std::path::PathBuf;

use gpui::{Context, Task, Window};

use super::model::{Area, preview_address};
use super::{BrowserSurface, native};
use crate::state::EngineHandle;

/// How long a context whose browser is still closing is waited for.
const CLOSING: u32 = 50;
const CLOSING_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// Addresses kept for Back across the two contexts.
const TRAIL: usize = 20;

/// What it takes to open another computer's pages here.
#[derive(Clone)]
pub struct Reach {
    pub engine: EngineHandle,
    pub device_id: String,
    /// Where that computer's pages keep their data.
    pub root: PathBuf,
}

/// `OpenComputerProxy`'s answer.
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
pub(super) struct Way {
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl Way {
    pub fn proxy(&self) -> Option<reqwest::Proxy> {
        let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{}", self.port)).ok()?;
        Some(proxy.basic_auth(&self.username, &self.password))
    }
}

/// The way to the other computer, open while the tab lives.
pub(super) struct There {
    way: Way,
    data: native::BrowserData,
    /// Ends the way when dropped, and says when it ended by itself.
    _open: Task<()>,
}

#[derive(Default)]
pub(super) struct Travel {
    reach: Option<Reach>,
    there: Option<There>,
    /// The page on screen is the other computer's.
    pub on: bool,
    /// Where the tab was before it changed contexts, for Back.
    trail: Vec<String>,
}

impl BrowserSurface {
    /// Open `localhost` pages through `reach`; None leaves them to previews.
    pub fn set_reach(&mut self, reach: Option<Reach>) {
        self.travel.reach = reach;
    }

    /// The tab can open any port of the computer its session runs on.
    pub(super) fn opens_any_port(&self) -> bool {
        self.travel.reach.is_some()
    }

    /// The other computer's page is on screen.
    pub(super) fn is_there(&self) -> bool {
        self.travel.on
    }

    pub(super) fn way_there(&self) -> Option<Way> {
        let there = self.travel.there.as_ref().filter(|_| self.travel.on)?;
        Some(there.way.clone())
    }

    /// Where a page of this tab may go before it changes contexts.
    pub(super) fn area(&self, there: bool) -> Area {
        match (there, self.opens_any_port()) {
            (true, _) => Area::Computer,
            (false, true) => Area::Elsewhere,
            (false, false) => Area::Anywhere,
        }
    }

    /// Load `url`, a `localhost` address, as the other computer means it.
    /// False: this tab has no way there.
    pub(super) fn go_there(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(reach) = self.travel.reach.clone() else {
            return false;
        };
        let url = as_localhost(url);
        if self.travel.there.is_some() {
            self.open_there(url, window, cx);
            return true;
        }
        let finding = cx.spawn_in(window, {
            let url = url.clone();
            async move |this, cx| {
                let found = find_way(&reach).await;
                let Some((way, updates)) = found else {
                    // Not paired with it, or an older engine: its previews may
                    // still have the page.
                    this.update_in(cx, |this, window, cx| this.look_for(url, window, cx))
                        .ok();
                    return;
                };
                let data = native::BrowserData::for_computer(reach.root.clone(), way.clone());
                for _ in 0..CLOSING {
                    if !data.closing() {
                        break;
                    }
                    cx.background_executor().timer(CLOSING_EVERY).await;
                }
                this.update_in(cx, |this, window, cx| {
                    let open = cx.spawn_in(window, async move |this, cx| {
                        let mut updates = updates;
                        while updates.recv().await.is_some() {}
                        this.update_in(cx, |this, window, cx| this.way_ended(window, cx))
                            .ok();
                    });
                    this.travel.there = Some(There {
                        way,
                        data,
                        _open: open,
                    });
                    this.open_there(url, window, cx);
                })
                .ok();
            }
        });
        self.wait_for(url, finding, window, cx);
        true
    }

    fn open_there(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.enter(true, cx);
        self.open_page(url, window, cx);
    }

    /// Change contexts: the page on screen can't come along.
    pub(super) fn enter(&mut self, there: bool, cx: &mut Context<Self>) {
        if self.travel.on != there {
            self.leave_page(cx);
            self.travel.on = there;
        }
    }

    /// The data the page on screen lives in.
    pub(super) fn page_data(&self) -> native::BrowserData {
        match &self.travel.there {
            Some(there) if self.travel.on => there.data.clone(),
            _ => self.context.data.clone(),
        }
    }

    /// This computer's engine closed the way (it restarted): its next one is
    /// at another port, so the page starts over there.
    fn way_ended(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel.there = None;
        if self.travel.on {
            self.enter(false, cx);
            if let Some(url) = self.page.url.clone() {
                self.navigate(&url, window, cx);
            }
        }
    }

    /// The page went where its context doesn't lead.
    pub(super) fn cross_over(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(from) = self.page.url.clone().filter(|from| from != url) {
            self.travel.trail.push(from);
            if self.travel.trail.len() > TRAIL {
                self.travel.trail.remove(0);
            }
        }
        self.navigate(url, window, cx);
    }

    pub(super) fn can_cross_back(&self) -> bool {
        !self.travel.trail.is_empty()
    }

    /// Back to the context the tab came from.
    pub(super) fn cross_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.travel.trail.pop() {
            self.navigate(&url, window, cx);
        }
    }

    /// The address on screen as the person's own browser reaches it.
    pub(super) fn external_address(&self) -> Option<String> {
        let url = self.page.url.clone()?;
        if self.travel.on {
            preview_address(&url, &self.previews)
        } else {
            Some(url)
        }
    }
}

/// Ask this computer's engine for the way; the subscription keeps it open and
/// closes it when dropped.
async fn find_way(reach: &Reach) -> Option<(Way, halterio_rpc::RpcSubscription)> {
    let mut updates = reach
        .engine
        .client()
        .subscribe_scoped(
            halterio_rpc::methods::OPEN_COMPUTER_PROXY,
            serde_json::json!({ "deviceId": reach.device_id }),
        )
        .await
        .ok()?;
    let way = serde_json::from_value(updates.recv().await?).ok()?;
    Some((way, updates))
}

/// `0.0.0.0`, which dev servers print, is no address to open.
fn as_localhost(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .filter(|url| matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_unspecified()))
        .and_then(|mut url| url.set_host(Some("localhost")).ok().map(|()| url.into()))
        .unwrap_or_else(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_a_server_prints_opens() {
        assert_eq!(
            as_localhost("http://0.0.0.0:5173/a?b=1#c"),
            "http://localhost:5173/a?b=1#c"
        );
        for kept in ["http://localhost:5173/", "https://127.0.0.1:8443/a"] {
            assert_eq!(as_localhost(kept), kept);
        }
    }
}
