//! Settings → Remote access → Computers you control (design §6, "Desktop
//! controller"; RC3): pair this computer with another one by its link or
//! code, then see each one's connection. A paired computer's projects and
//! sessions join the sidebar as one of this computer's devices.
//!
//! While the Connect form is open, the engine browses mDNS (RC3b) and the form
//! lists the computers it finds, so a typed code needs no address typed.

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Task, div, prelude::*, px};
use halterio_rpc::methods;

use super::{RemoteAccessPage, description, mono, row_text};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::remote_access::RemoteHost;
use crate::settings::widgets;
use crate::theme::Theme;

/// Where a connect attempt is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attempt {
    Connecting,
    /// The other computer has the request; its person decides. This
    /// computer shows the key it reached, to compare there.
    Waiting {
        fingerprint: String,
        address: String,
    },
}

/// A computer advertising remote access on this network (`WatchNearbyHosts`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyHost {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub paired: bool,
}

pub struct HostsState {
    /// `None` until the engine answered: an older one has no controller.
    pub(crate) list: Option<Vec<RemoteHost>>,
    pub(crate) form_open: bool,
    pub(crate) offer_input: Entity<ComposerInput>,
    pub(crate) address_input: Entity<ComposerInput>,
    pub(crate) attempt: Option<Attempt>,
    /// Unpaired computers found on this network while the form is open.
    pub(crate) nearby: Vec<NearbyHost>,
    /// The host waiting for "Forget" to be confirmed.
    pub(crate) confirm_forget: Option<String>,
    watch_task: Option<Task<()>>,
    /// Holds `WatchNearbyHosts` open, and so the engine's browsing.
    nearby_task: Option<Task<()>>,
    add_task: Option<Task<()>>,
    forget_task: Option<Task<()>>,
}

impl HostsState {
    pub(super) fn new(cx: &mut Context<RemoteAccessPage>) -> (HostsState, Vec<Subscription>) {
        let offer_input = cx.new(|cx| {
            ComposerInput::new("halterio://pair?\u{2026} or ABCD-EFGH-JKMN", cx).with_single_line()
        });
        let address_input = cx.new(|cx| ComposerInput::new("192.168.1.20", cx).with_single_line());
        let on_input = |page: &mut RemoteAccessPage,
                        event: &ComposerInputEvent,
                        cx: &mut Context<RemoteAccessPage>| match event {
            ComposerInputEvent::Submitted => page.connect_host(cx),
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        };
        let subscriptions = vec![
            cx.subscribe(&offer_input, move |page, _, event, cx| {
                on_input(page, event, cx)
            }),
            cx.subscribe(&address_input, move |page, _, event, cx| {
                on_input(page, event, cx)
            }),
        ];
        (
            HostsState {
                list: None,
                form_open: false,
                offer_input,
                address_input,
                attempt: None,
                nearby: Vec::new(),
                confirm_forget: None,
                watch_task: None,
                nearby_task: None,
                add_task: None,
                forget_task: None,
            },
            subscriptions,
        )
    }
}

/// Whether `text` is a pairing link rather than a typed code.
pub(crate) fn is_link(text: &str) -> bool {
    text.trim_start().starts_with("halterio://")
}

impl RemoteAccessPage {
    /// Fixtures and tests: the paired computers and a connect attempt.
    pub fn fixture_hosts(
        &mut self,
        hosts: Vec<RemoteHost>,
        attempt: Option<Attempt>,
        cx: &mut Context<Self>,
    ) {
        self.hosts.list = Some(hosts);
        self.hosts.form_open = attempt.is_some();
        self.hosts.attempt = attempt;
        cx.notify();
    }

    /// Fixtures and tests: an open form with computers found nearby.
    pub fn fixture_nearby(&mut self, nearby: Vec<NearbyHost>, cx: &mut Context<Self>) {
        self.hosts.form_open = true;
        self.hosts.nearby = nearby.into_iter().filter(|h| !h.paired).collect();
        cx.notify();
    }

    pub(super) fn watch_hosts(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.hosts.watch_task = Some(cx.spawn(async move |this, cx| {
            #[derive(serde::Deserialize)]
            struct Hosts {
                hosts: Vec<RemoteHost>,
            }
            let Ok(mut rx) = engine
                .client()
                .subscribe_scoped(methods::WATCH_REMOTE_HOSTS, serde_json::json!({}))
                .await
            else {
                return;
            };
            while let Some(value) = rx.recv().await {
                let Ok(hosts) = serde_json::from_value::<Hosts>(value) else {
                    continue;
                };
                let applied = this.update(cx, |page, cx| {
                    page.hosts.list = Some(hosts.hosts);
                    cx.notify();
                });
                if applied.is_err() {
                    return;
                }
            }
        }));
    }

    pub(crate) fn open_connect_form(&mut self, cx: &mut Context<Self>) {
        self.hosts.form_open = true;
        self.watch_nearby(cx);
        cx.notify();
    }

    fn close_connect_form(&mut self, cx: &mut Context<Self>) {
        self.hosts.form_open = false;
        self.hosts.nearby_task = None;
        self.hosts.nearby.clear();
        cx.notify();
    }

    fn watch_nearby(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.hosts.nearby_task = Some(cx.spawn(async move |this, cx| {
            #[derive(serde::Deserialize)]
            struct Nearby {
                hosts: Vec<NearbyHost>,
            }
            // An older engine has no mDNS: the form just has no list.
            let Ok(mut rx) = engine
                .client()
                .subscribe_scoped(methods::WATCH_NEARBY_HOSTS, serde_json::json!({}))
                .await
            else {
                return;
            };
            while let Some(value) = rx.recv().await {
                let Ok(nearby) = serde_json::from_value::<Nearby>(value) else {
                    continue;
                };
                let applied = this.update(cx, |page, cx| {
                    page.hosts.nearby = nearby.hosts.into_iter().filter(|h| !h.paired).collect();
                    cx.notify();
                });
                if applied.is_err() {
                    return;
                }
            }
        }));
    }

    /// Fill the address from a computer found nearby.
    pub(crate) fn use_nearby(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(address) = self
            .hosts
            .nearby
            .get(ix)
            .and_then(|h| h.addresses.first().cloned())
        else {
            return;
        };
        self.hosts
            .address_input
            .update(cx, |input, cx| input.set_text(address, cx));
        cx.notify();
    }

    pub(crate) fn connect_host(&mut self, cx: &mut Context<Self>) {
        if self.hosts.attempt.is_some() {
            return;
        }
        let offer = self.hosts.offer_input.read(cx).text().trim().to_string();
        let mut address = self.hosts.address_input.read(cx).text().trim().to_string();
        if offer.is_empty() {
            return;
        }
        // A code with one computer found nearby: that one.
        if address.is_empty()
            && !is_link(&offer)
            && let [only] = self.hosts.nearby.as_slice()
            && let Some(first) = only.addresses.first()
        {
            address = first.clone();
        }
        let params = if is_link(&offer) {
            serde_json::json!({
                "link": offer,
                "address": (!address.is_empty()).then_some(address),
            })
        } else if address.is_empty() {
            self.error = Some(
                "With a code, also enter the other computer\u{2019}s address. \
                 It\u{2019}s under Listening on in its Remote access settings."
                    .into(),
            );
            cx.notify();
            return;
        } else {
            serde_json::json!({ "code": offer, "address": address })
        };
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.hosts.attempt = Some(Attempt::Connecting);
        self.hosts.add_task = Some(cx.spawn(async move |this, cx| {
            let mut events = match engine
                .client()
                .subscribe_scoped(methods::ADD_REMOTE_HOST, params)
                .await
            {
                Ok(events) => events,
                Err(err) => {
                    this.update(cx, |page, cx| {
                        page.hosts.attempt = None;
                        page.error = Some(crate::user_error::describe("connect", err).into());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            while let Some(event) = events.recv().await {
                let done = this
                    .update(cx, |page, cx| page.apply_connect_event(&event, cx))
                    .unwrap_or(true);
                if done {
                    return;
                }
            }
            this.update(cx, |page, cx| {
                if page.hosts.attempt.take().is_some() {
                    page.error = Some("The connection dropped before pairing finished. Try again.".into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// One `AddRemoteHost` event; true once the attempt is over.
    pub(crate) fn apply_connect_event(
        &mut self,
        event: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let text = |key: &str| event[key].as_str().unwrap_or_default().to_string();
        let done = match event["event"].as_str() {
            Some("waiting") => {
                self.hosts.attempt = Some(Attempt::Waiting {
                    fingerprint: text("fingerprint"),
                    address: text("address"),
                });
                false
            }
            Some("paired") => {
                let name = event["host"]["name"].as_str().unwrap_or("The computer");
                crate::toast::success(
                    cx,
                    format!("Paired with {name}. Its sessions show in the sidebar."),
                );
                self.close_connect_form(cx);
                for input in [&self.hosts.offer_input, &self.hosts.address_input] {
                    input.update(cx, |input, cx| input.set_text(String::new(), cx));
                }
                true
            }
            _ => {
                self.error = Some(
                    event["message"]
                        .as_str()
                        .unwrap_or("Pairing failed.")
                        .to_string()
                        .into(),
                );
                true
            }
        };
        if done {
            self.hosts.attempt = None;
        }
        cx.notify();
        done
    }

    /// Stop waiting: dropping the stream closes the connection, and the
    /// other computer burns its offer.
    pub(crate) fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        self.hosts.add_task = None;
        self.hosts.attempt = None;
        cx.notify();
    }

    pub(crate) fn forget_host(&mut self, host_id: String, cx: &mut Context<Self>) {
        self.hosts.confirm_forget = None;
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.hosts.forget_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::REMOVE_REMOTE_HOST,
                    serde_json::json!({ "hostId": host_id }),
                )
                .await;
            if let Err(err) = result {
                this.update(cx, |page, cx| {
                    page.error = Some(crate::user_error::rpc("forget the computer", &err).into());
                    cx.notify();
                })
                .ok();
            }
        }));
        cx.notify();
    }

    /// The platform a paired computer's own device row reports.
    fn host_platform(&self, host_id: &str, cx: &gpui::App) -> String {
        self.state
            .read(cx)
            .devices
            .iter()
            .find(|d| d.id == host_id)
            .map(|d| d.platform.clone())
            .unwrap_or_default()
    }

    /// `None` while the engine hasn't answered (or can't: an older one).
    pub(super) fn render_hosts(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hosts = self.hosts.list.clone()?;
        let now = self.now();
        let mut card = widgets::section_card(theme).mt(px(0.0));
        for (ix, host) in hosts.iter().enumerate() {
            card = card.child(self.render_host_row(theme, ix, host, now, cx));
        }
        card = card.child(self.render_connect(theme, hosts.is_empty(), cx));
        Some(card.into_any_element())
    }

    fn render_host_row(
        &mut self,
        theme: &Theme,
        ix: usize,
        host: &RemoteHost,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let connected = host.state == "connected";
        let state = SharedString::from(crate::remote_access::host_state_label(host, now));
        let presence: AnyElement = if connected {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_color(theme.success_muted)
                .child(div().size(px(6.0)).rounded_full().bg(theme.success))
                .child(state)
                .into_any_element()
        } else {
            div().child(state).into_any_element()
        };
        let meta = vec![
            presence,
            div()
                .child(SharedString::from(crate::remote_access::scopes_summary(
                    host.scopes,
                )))
                .into_any_element(),
        ];
        let platform = self.host_platform(&host.id, cx);
        let confirming = self.hosts.confirm_forget.as_deref() == Some(host.id.as_str());
        let forget_id = host.id.clone();
        let actions = if confirming {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Keep")
                        .id(("remote-host-keep", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.hosts.confirm_forget = None;
                            cx.notify();
                        })),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Danger, "Forget")
                        .id(("remote-host-forget-confirm", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label(format!("Forget {}", host.name))
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.forget_host(forget_id.clone(), cx)
                        })),
                )
        } else {
            div().flex_none().child(
                widgets::text_action(theme, widgets::ActionTone::QuietDanger, "Forget")
                    .id(("remote-host-forget", ix))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Forget {}", host.name))
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.hosts.confirm_forget = Some(forget_id.clone());
                        cx.notify();
                    })),
            )
        };
        let note = if confirming {
            Some(format!(
                "{} disappears from the sidebar here. It stays paired on that computer until \
                 you revoke it there.",
                host.name
            ))
        } else if matches!(host.state.as_str(), "revoked" | "refused") {
            Some(
                "Forget it, then pair again from that computer\u{2019}s Remote access settings."
                    .to_string(),
            )
        } else {
            None
        };
        div()
            .when(ix > 0, |el| {
                el.border_t_1().border_color(widgets::row_divider(theme))
            })
            .mx(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .min_h(px(36.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(widgets::row_tile(
                        theme,
                        crate::remote_access::platform_icon(&platform),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(widgets::row_title(theme, host.name.clone()))
                            .child(widgets::meta_line(theme, meta)),
                    )
                    .child(actions),
            )
            .when_some(note, |el, note| {
                el.child(div().pl(px(36.0)).child(description(theme, note)))
            })
            .into_any_element()
    }

    fn render_connect(&mut self, theme: &Theme, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let divider = |el: gpui::Div| {
            el.when(!first, |el| {
                el.border_t_1().border_color(widgets::row_divider(theme))
            })
        };
        if let Some(Attempt::Waiting {
            fingerprint,
            address,
        }) = self.hosts.attempt.clone()
        {
            return divider(div().mx(px(16.0)))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(widgets::row_title(
                    theme,
                    format!("Waiting for {address} to approve\u{2026}"),
                ))
                .child(description(
                    theme,
                    "Approve this computer there. Its approval sheet should show this key \
                     for itself:",
                ))
                .child(
                    mono(cx, fingerprint)
                        .text_size(crate::typography::ui_rems(16.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text),
                )
                .child(description(
                    theme,
                    "If it shows a different key, cancel: something else answered at that \
                     address.",
                ))
                .child(
                    div().mt(px(6.0)).flex().flex_row().child(
                        widgets::text_action(theme, widgets::ActionTone::Filled, "Cancel")
                            .id("remote-host-cancel")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| page.cancel_connect(cx))),
                    ),
                )
                .into_any_element();
        }
        if !self.hosts.form_open {
            return divider(widgets::card_row(theme, true))
                .child(row_text(
                    theme,
                    "Connect to another computer",
                    "Start pairing on the other computer, then paste its link or type its code \
                     here. Its projects and sessions show up in your sidebar.",
                ))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Solid, "Connect")
                        .id("remote-host-open")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| page.open_connect_form(cx))),
                )
                .into_any_element();
        }
        let connecting = self.hosts.attempt.is_some();
        let offer = self.hosts.offer_input.read(cx).text().to_string();
        let can_connect = !connecting && !offer.trim().is_empty();
        let nearby = self.hosts.nearby.clone();
        let address_hint = if is_link(&offer) {
            "Optional with a link: tried before the addresses in it."
        } else if nearby.len() == 1 {
            "Optional: the computer found on this network is used."
        } else if !nearby.is_empty() {
            "Pick a computer found on this network, or type its address."
        } else {
            "Needed with a code. It\u{2019}s under Listening on in the other computer\u{2019}s \
             Remote access settings."
        };
        let typed = self.hosts.address_input.read(cx).text().trim().to_string();
        let found = (!nearby.is_empty()).then(|| {
            let mut row = div().flex().flex_row().flex_wrap().gap(px(6.0));
            for (ix, host) in nearby.iter().enumerate() {
                let address = host.addresses.first().cloned().unwrap_or_default();
                let chosen = !typed.is_empty() && typed == address;
                let label = format!("{} \u{b7} {address}", host.name);
                row = row.child(
                    widgets::text_action(
                        theme,
                        if chosen {
                            widgets::ActionTone::Solid
                        } else {
                            widgets::ActionTone::Filled
                        },
                        label,
                    )
                    .id(("remote-host-nearby", ix))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Use {} at {address}", host.name))
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |page, _, _, cx| page.use_nearby(ix, cx))),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(description(theme, "On this network"))
                .child(row)
        });
        divider(div().mx(px(16.0)))
            .py(px(14.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(widgets::row_title(theme, "Connect to another computer"))
            .child(description(theme, "Pairing link or code"))
            .child(popover::dialog_field(
                self.hosts.offer_input.clone().into_any_element(),
            ))
            .child(description(theme, "Address").mt(px(4.0)))
            .child(popover::dialog_field(
                self.hosts.address_input.clone().into_any_element(),
            ))
            .child(description(theme, address_hint))
            .when_some(found, |el, found| el.child(found))
            .child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(
                            theme,
                            if can_connect {
                                widgets::ActionTone::Solid
                            } else {
                                widgets::ActionTone::Filled
                            },
                            if connecting {
                                "Connecting\u{2026}"
                            } else {
                                "Connect"
                            },
                        )
                        .id("remote-host-connect")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .when(!can_connect, |el| el.opacity(0.5).cursor_default())
                        .when(can_connect, |el| {
                            el.on_click(cx.listener(|page, _, _, cx| page.connect_host(cx)))
                        }),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                            .id("remote-host-form-cancel")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.cancel_connect(cx);
                                page.close_connect_form(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
