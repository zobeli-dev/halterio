//! Settings → Cloud → Sandboxes (docs/design/cloud-sandboxes.md §6): what a
//! sandbox is, and who may use them: a
//! switch per Cloud computer (`enabled`, on that computer's engine) and one
//! for this computer (`localSessions`). Each switch is read from and written
//! to its own engine (`Get`/`SetCloudSandboxSettings`, forwarded), on a
//! click only; nothing is saved while the page draws.

use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Context, SharedString, Task, div, prelude::*, px};
use halterio_proto::CloudProviderUse;
use halterio_proto::cloud_sandbox::{CloudSandboxList, CloudSandboxSettings};
use halterio_proto::cloud_use::older_limit;
use halterio_rpc::methods;

use super::{CloudPage, CloudPageEvent};
use crate::cloud_providers as words;
use crate::settings::widgets;
use crate::theme::Theme;

/// The key of this computer's own switches.
const LOCAL: &str = "";

/// An older edge's own limits: "16 at once, up to 8 for one session." One
/// from before several per session says no `sessionLimit` (one each). `None`
/// where the edge has none.
pub(super) fn limit_text(limit: u32, session_limit: u32) -> Option<String> {
    let limit = older_limit(limit)?;
    Some(match older_limit(session_limit) {
        Some(per @ 2..) => format!("{limit} at once, up to {per} for one session."),
        _ => format!("{limit} at once."),
    })
}

#[derive(Default)]
pub(super) struct SandboxSettings {
    /// `CloudSandboxes`; `None` (or not `available`) hides the card.
    pub(super) list: Option<CloudSandboxList>,
    /// Each engine's switches, by device id (this computer: [`LOCAL`]).
    settings: HashMap<String, CloudSandboxSettings>,
    /// Asked, so not asked again while the page lives.
    asked: HashSet<String>,
    /// A switch whose write is on its way.
    saving: HashSet<String>,
    tasks: Vec<Task<()>>,
}

impl CloudPage {
    pub(super) fn load_sandboxes(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let list = engine
                .client()
                .call_as::<CloudSandboxList>(methods::CLOUD_SANDBOXES, serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| {
                match list {
                    Ok(list) => {
                        page.state
                            .update(cx, |state, cx| state.see_cloud_use(list.r#use.as_ref(), cx));
                        page.sandboxes.list = Some(list).filter(|list| list.available);
                    }
                    // The edge in trouble says nothing about them: what the
                    // page knew stays.
                    Err(error) => tracing::debug!(%error, "sandbox list read failed"),
                }
                page.load_sandbox_switches(cx);
                cx.notify();
            })
            .ok();
        });
        self.sandboxes.tasks.push(task);
    }

    /// Read the switches of this computer and of every Cloud computer that
    /// can answer now (running and connected here).
    pub(super) fn load_sandbox_switches(&mut self, cx: &mut Context<Self>) {
        if self.sandboxes.list.is_none() {
            return;
        }
        let mut targets = vec![LOCAL.to_string()];
        if let Some(list) = &self.computers {
            targets.extend(
                list.computers
                    .iter()
                    .filter(|c| c.is_ready() && self.is_paired(c))
                    .filter_map(|c| c.device_id.clone()),
            );
        }
        for target in targets {
            if !self.sandboxes.asked.insert(target.clone()) {
                continue;
            }
            let Some(engine) = self.state.read(cx).engine().cloned() else {
                return;
            };
            let mut params = serde_json::json!({});
            if target != LOCAL {
                params["targetDeviceId"] = target.clone().into();
            }
            let task = cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call_as::<CloudSandboxSettings>(methods::GET_CLOUD_SANDBOX_SETTINGS, params)
                    .await;
                this.update(cx, |page, cx| {
                    match result {
                        Ok(settings) => {
                            page.sandboxes.settings.insert(target, settings);
                        }
                        // An engine without the call, or asleep: no switch,
                        // and asked again on the next visit.
                        Err(_) => {
                            page.sandboxes.asked.remove(&target);
                        }
                    }
                    cx.notify();
                })
                .ok();
            });
            self.sandboxes.tasks.push(task);
        }
    }

    fn set_sandbox_switch(&mut self, target: String, on: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(before) = self.sandboxes.settings.get(&target).copied() else {
            return;
        };
        if !self.sandboxes.saving.insert(target.clone()) {
            return;
        }
        let mut after = before;
        let mut params = if target == LOCAL {
            after.local_sessions = on;
            serde_json::json!({ "localSessions": on })
        } else {
            after.enabled = on;
            serde_json::json!({ "enabled": on })
        };
        if target != LOCAL {
            params["targetDeviceId"] = target.clone().into();
        }
        // Shown at once; put back if the engine says no.
        self.sandboxes.settings.insert(target.clone(), after);
        self.error = None;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CloudSandboxSettings>(methods::SET_CLOUD_SANDBOX_SETTINGS, params)
                .await;
            this.update(cx, |page, cx| {
                page.sandboxes.saving.remove(&target);
                match result {
                    Ok(settings) => {
                        page.sandboxes.settings.insert(target, settings);
                    }
                    Err(error) => {
                        page.sandboxes.settings.insert(target, before);
                        page.error = Some(
                            crate::user_error::rpc("change who can use sandboxes", &error).into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.sandboxes.tasks.push(task);
    }

    /// Fixtures: the sandboxes and each engine's switches (`""` for
    /// this computer).
    pub fn fixture_sandboxes(
        &mut self,
        list: CloudSandboxList,
        switches: Vec<(String, CloudSandboxSettings)>,
        cx: &mut Context<Self>,
    ) {
        self.sandboxes.list = Some(list);
        self.sandboxes.asked = switches.iter().map(|(id, _)| id.clone()).collect();
        self.sandboxes.settings = switches.into_iter().collect();
        cx.notify();
    }

    fn sandbox_switch(
        &mut self,
        target: &str,
        title: String,
        note: Option<SharedString>,
        unreachable: &'static str,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = self.sandboxes.settings.get(target).copied();
        let on = settings.is_some_and(|s| {
            if target == LOCAL {
                s.local_sessions
            } else {
                s.enabled
            }
        });
        let ready = settings.is_some();
        let saving = self.sandboxes.saving.contains(target);
        let key = if target == LOCAL { "local" } else { target };
        let id = SharedString::from(format!("cloud-sandbox-switch-{key}"));
        let target = target.to_string();
        let accent = theme.accent;
        let note = if ready {
            note
        } else {
            Some(unreachable.into())
        };
        let switch = widgets::toggle_switch(theme, on, id.clone())
            .id(id)
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label(SharedString::from(title.clone()))
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
            .when(!ready || saving, |el| el.opacity(0.5))
            .when(ready && !saving, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_sandbox_switch(target.clone(), !on, cx)
                    }))
            });
        widgets::card_row(theme, first)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, title))
                    .when_some(note, |el, note| {
                        el.child(widgets::meta_line(
                            theme,
                            vec![super::text(theme.text_muted, note)],
                        ))
                    }),
            )
            .child(switch)
            .into_any_element()
    }

    /// The card, after Cloud computers; `None` while the edge doesn't offer
    /// sandboxes.
    pub(super) fn render_sandboxes(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.sandboxes.list.as_ref().filter(|list| list.limit > 0)?;
        let mut about = "A short-lived Cloud machine of a session’s own, where its agent runs builds, tests and servers. It stops by itself when idle.".to_string();
        if let Some(set) = &list.r#use {
            if set.sandbox_idle_minutes.is_none() {
                about = "A short-lived Cloud machine of a session’s own, where its agent runs builds, tests and servers.".into();
            }
        } else if let Some(limits) = limit_text(list.limit, list.session_limit) {
            about = format!("{about} {limits}");
        }
        let mut card = widgets::section_card(theme).mt_0();
        let link = widgets::text_link(theme, "See what’s running")
            .id("cloud-sandboxes-overview")
            .tab_index(0)
            .role(gpui::Role::Link)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(CloudPageEvent::OpenCloudOverview)));
        card = card.child(
            widgets::card_row(theme, true)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(theme, "What a sandbox is"))
                        .child(widgets::meta_line(
                            theme,
                            vec![super::text(theme.text_muted, about)],
                        )),
                )
                .child(link),
        );
        let computers: Vec<(String, String, &'static str)> = self
            .computers
            .as_ref()
            .map(|list| {
                list.computers
                    .iter()
                    .filter(|c| c.state != "deleting")
                    .filter_map(|c| {
                        let unreachable = if c.is_busy() {
                            "This can change once it’s running."
                        } else if !c.is_ready() {
                            "Start it to change this."
                        } else if !self.is_paired(c) {
                            "Connect it to change this."
                        } else {
                            "Couldn’t read its setting."
                        };
                        Some((c.device_id.clone()?, c.name.clone(), unreachable))
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (device, name, unreachable) in computers {
            card = card.child(self.sandbox_switch(
                &device,
                format!("Agents on {name} can use sandboxes"),
                None,
                unreachable,
                false,
                theme,
                cx,
            ));
        }
        // Off a Cloud computer, a sandbox is the part that costs something:
        // at a provider of the person's, where there are any.
        let billed = {
            let state = self.state.read(cx);
            state.cloud_providers().map(|list| {
                let account = words::connection_for(list, CloudProviderUse::Sandboxes)
                    .map(|c| state.cloud_provider_name(&c.provider));
                words::billed_text(account.as_deref()).into()
            })
        };
        card = card.child(self.sandbox_switch(
            LOCAL,
            "Agents on this computer can use sandboxes".into(),
            billed,
            "Couldn’t read this computer’s setting.",
            false,
            theme,
            cx,
        ));
        Some(widgets::section(theme, "Sandboxes", card).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_older_edges_limits_read_with_its_numbers() {
        assert_eq!(
            super::limit_text(16, 8).unwrap(),
            "16 at once, up to 8 for one session."
        );
        assert_eq!(super::limit_text(2, 0).unwrap(), "2 at once.");
        // An edge without limits, read by a background service from before
        // the setting.
        assert_eq!(super::limit_text(1000, 1000), None);
    }
}
