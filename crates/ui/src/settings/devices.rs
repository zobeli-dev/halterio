//! Settings → Devices (feature-inventory §1.5): the device registry — name,
//! platform, last-seen, an Online/Offline badge, a "This device" badge, click-to-copy id,
//! a Rename dialog (Mutate renameDevice), and Remove for an offline device
//! (Mutate removeDevice; a stale reinstall or dev checkout). A Cloud device
//! reads "Cloud" and, while its sandbox sleeps, "Asleep" rather than a
//! last-seen time.
//!
//! Mesh (docs/design/mesh.md, M3): whether agents may start chats on the
//! person's other devices at all, and per device whether it takes work from
//! agents elsewhere. Synced switches any device may change; every engine
//! enforces them.
//!
//! SSH host (T13, `devices/ssh.rs`): per other Mac or Linux computer, the host
//! its checkouts open over in an editor. Local to this computer.

mod ssh;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use std::time::Duration;

use halterio_proto::WorkspaceScope;
use halterio_proto::mesh::MeshSettings;
use halterio_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// A device that pinged within this window shows a presence dot (engines
/// heartbeat every 15s; 70s tolerates a couple of missed beats).
pub const DEVICE_ONLINE_WINDOW_SECS: i64 = 70;

/// Presence: last-seen within the online window (future timestamps count). Pure.
pub fn device_online(last_seen: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last_seen
        .is_some_and(|at| now.signed_duration_since(at).num_seconds() <= DEVICE_ONLINE_WINDOW_SECS)
}

/// Compact last-seen line. Pure.
pub fn format_last_seen(last_seen: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(at) = last_seen else {
        return "never seen".to_string();
    };
    let secs = now.signed_duration_since(at).num_seconds();
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// Scope-aware copy: a local registry describes only the active local
/// workspace and must not imply that account device metadata is already live.
pub fn devices_subtitle(scope: Option<WorkspaceScope>) -> &'static str {
    match scope {
        Some(WorkspaceScope::Local) => "Devices in this local workspace.",
        Some(WorkspaceScope::Synced) => "Devices synced to this workspace.",
        Some(WorkspaceScope::Development) | None => "Devices in this workspace.",
    }
}

struct RenameDialog {
    device_id: String,
    input: Entity<ComposerInput>,
    _events: Subscription,
}

pub struct DevicesPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    rename: Option<RenameDialog>,
    ssh: Option<ssh::SshHostDialog>,
    /// Device id whose id-chip shows "Copied" right now.
    copied: Option<String>,
    error: Option<SharedString>,
    task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    /// One CloudStatus read per visit (kept alive, never polled).
    _cloud_task: Option<Task<()>>,
    /// `None` until the engine answers; an engine from before Mesh M3 never
    /// does, and the section stays hidden.
    mesh: Option<MeshSettings>,
    _mesh_task: Option<Task<()>>,
    /// WSL distros (Windows; hidden elsewhere).
    wsl: Entity<crate::settings::wsl::WslSection>,
    /// CPU, memory and disk per computer, read only while this page shows.
    resources: Entity<crate::settings::device_resources::DeviceResources>,
    /// Each computer's Halterio and agent updates, and "Update all" (T15).
    updates: Entity<crate::settings::device_updates::DeviceUpdatesSection>,
    _observe: Subscription,
    _observe_resources: Subscription,
}

impl DevicesPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        // Read the Cloud account once per visit: the Cloud row reads from it
        // (on while Cloud is enabled), not from a heartbeat.
        let cloud_task = {
            let state_ref = state.read(cx);
            state_ref
                .cloud_enabled()
                .then(|| state_ref.engine().cloned())
                .flatten()
        }
        .map(|engine| {
            let state = state.clone();
            cx.spawn(async move |_, cx| {
                if let Ok(status) = crate::cloud::fetch_status(engine).await {
                    state.update(cx, |state, cx| state.set_cloud_status(status, cx));
                }
            })
        });
        let mesh_task = state.read(cx).engine().cloned().map(|engine| {
            cx.spawn(async move |this, cx| {
                let Ok(mut rx) = engine
                    .client()
                    .subscribe_scoped(methods::WATCH_MESH_SETTINGS, serde_json::json!({}))
                    .await
                else {
                    return;
                };
                while let Some(value) = rx.recv().await {
                    let Ok(settings) = serde_json::from_value::<MeshSettings>(value) else {
                        continue;
                    };
                    let applied = this.update(cx, |page, cx| {
                        page.mesh = Some(settings);
                        cx.notify();
                    });
                    if applied.is_err() {
                        return;
                    }
                }
            })
        });
        let wsl = cx.new(|cx| crate::settings::wsl::WslSection::new(state.clone(), cx));
        let resources =
            cx.new(|_| crate::settings::device_resources::DeviceResources::new(state.clone()));
        let observe_resources = cx.observe(&resources, |_, _, cx| cx.notify());
        let updates = cx
            .new(|_| crate::settings::device_updates::DeviceUpdatesSection::new(state.clone()));
        Self {
            state,
            scroll: widgets::PageScroll::default(),
            rename: None,
            ssh: None,
            copied: None,
            error: None,
            task: None,
            copy_task: None,
            _cloud_task: cloud_task,
            mesh: None,
            _mesh_task: mesh_task,
            wsl,
            resources,
            updates,
            _observe: observe,
            _observe_resources: observe_resources,
        }
    }

    /// Fixtures and tests: the per-computer resource figures.
    pub fn resources(&self) -> &Entity<crate::settings::device_resources::DeviceResources> {
        &self.resources
    }

    /// Fixtures and tests: the Updates section.
    pub fn updates(&self) -> &Entity<crate::settings::device_updates::DeviceUpdatesSection> {
        &self.updates
    }

    /// Fixtures and tests: the WSL section, to feed it distros.
    pub fn wsl_section(&self) -> &Entity<crate::settings::wsl::WslSection> {
        &self.wsl
    }

    /// Fixtures and tests: the Mesh switches as the engine would send them.
    pub fn fixture_mesh(&mut self, settings: MeshSettings, cx: &mut Context<Self>) {
        self.mesh = Some(settings);
        cx.notify();
    }

    /// Flip a Mesh switch: the account-wide one (`device: None`) or one
    /// device's. Shown at once; the engine's watch confirms it.
    pub(crate) fn toggle_mesh(&mut self, device: Option<String>, cx: &mut Context<Self>) {
        let Some(settings) = self.mesh.as_mut() else {
            return;
        };
        let params = match &device {
            None => {
                settings.agents = !settings.agents;
                serde_json::json!({ "op": "setMesh", "agents": settings.agents })
            }
            Some(device) => {
                let takes_work = !settings.takes_work(device);
                if takes_work {
                    settings.refusing.retain(|d| d != device);
                } else {
                    settings.refusing.push(device.clone());
                    settings.refusing.sort();
                }
                serde_json::json!({ "op": "setMesh", "deviceId": device, "takesWork": takes_work })
            }
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            cx.notify();
            return;
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(err) = result {
                    page.error = Some(crate::user_error::rpc("change Mesh", &err).into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn open_rename(
        &mut self,
        device_id: String,
        current: String,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new("Device name", cx));
        input.update(cx, |input, cx| input.set_text(current, cx));
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_rename(cx);
            }
        });
        self.rename = Some(RenameDialog {
            device_id,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Escape that reached Settings unclaimed closes the rename dialog first,
    /// so it never closes Settings under the dialog. Returns whether it did.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_ssh_host(cx) {
            return true;
        }
        if self.rename.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.rename.take() else {
            return;
        };
        let name = dialog.input.read(cx).text().trim().to_string();
        if name.is_empty() {
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = serde_json::json!({
            "op": "renameDevice",
            "deviceId": dialog.device_id,
            "name": name,
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(err) = result {
                    page.error = Some(crate::user_error::rpc("rename the computer", &err).into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Tombstone an offline device's row. It comes back if that device
    /// opens Halterio again, so there is no confirmation.
    fn remove_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = serde_json::json!({ "op": "removeDevice", "deviceId": device_id });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(err) = result {
                    page.error = Some(crate::user_error::rpc("remove the computer", &err).into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn copy_id(&mut self, device_id: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(device_id.clone()));
        self.copied = Some(device_id);
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |page, cx| {
                page.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_rename_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.rename.as_ref()?;
        let input = dialog.input.clone();
        let card = popover::dialog_card(&theme)
            .id("rename-device-card")
            .role(gpui::Role::Dialog)
            .aria_label("Rename device")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.rename = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Rename device"))
            .child(
                div()
                    .mt(px(12.0))
                    .child(popover::dialog_field(input.into_any_element())),
            )
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Quiet, "Cancel")
                            .id("rename-cancel")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rename = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::text_action(&theme, widgets::ActionTone::Solid, "Rename")
                            .id("rename-save")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(|this, _, _, cx| this.submit_rename(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("rename-device-dialog", viewport, card))
    }

    /// The Mesh card: the account-wide switch, then one per device (this one
    /// first). `None` while the engine hasn't said, or when only this device
    /// is listed.
    fn render_mesh(
        &mut self,
        theme: &Theme,
        devices: &[(String, String)],
        local_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let settings = self.mesh.clone()?;
        if devices.len() < 2 {
            return None;
        }
        let accent = theme.accent;
        let switch = |id: gpui::ElementId,
                      key: String,
                      label: String,
                      on: bool,
                      interactive: bool,
                      device: Option<String>,
                      cx: &mut Context<Self>| {
            let el = div()
                .id(id)
                .flex_none()
                .w(px(widgets::SWITCH_WIDTH))
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .role(gpui::Role::Switch)
                .aria_label(label)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .child(widgets::toggle_switch(theme, on, key));
            if !interactive {
                return el
                    .opacity(0.5)
                    .aria_description("Unavailable while Mesh is off");
            }
            let on_key = device.clone();
            el.tab_index(0)
                .focus_visible(move |style| style.border_2().border_color(accent))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_mesh(device.clone(), cx)))
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                    if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        this.toggle_mesh(on_key.clone(), cx);
                    }
                }))
        };
        let text = |title: String, copy: &'static str| {
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(theme, title))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                        .line_height(crate::typography::ui_rems(16.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(copy)),
                )
        };
        let mut card = widgets::section_card(theme).mt(px(8.0)).child(
            widgets::card_row(theme, true)
                .child(text(
                    "Let agents start side chats on my other devices".into(),
                    "An agent can run side chats on your other devices and the computers you \
                     control, and read their replies.",
                ))
                .child(switch(
                    "mesh-agents".into(),
                    "mesh-agents".into(),
                    "Let agents start side chats on my other devices".into(),
                    settings.agents,
                    true,
                    None,
                    cx,
                )),
        );
        let mut ordered: Vec<&(String, String)> = devices.iter().collect();
        ordered.sort_by_key(|(id, _)| Some(id.as_str()) != local_id);
        for (ix, (id, name)) in ordered.into_iter().enumerate() {
            let is_local = Some(id.as_str()) == local_id;
            let title = if is_local {
                format!("{name} (this device)")
            } else {
                name.clone()
            };
            card = card.child(
                widgets::card_row(theme, false)
                    .child(text(title, "Takes work from agents on other devices"))
                    .child(switch(
                        ("mesh-device", ix).into(),
                        format!("mesh-device-{ix}"),
                        format!("{name} takes work from agents on other devices"),
                        settings.agents && settings.takes_work(id),
                        settings.agents,
                        Some(id.clone()),
                        cx,
                    )),
            );
        }
        Some(card)
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for DevicesPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// Human platform label (halterio settings.devices.tsx `platformLabel`).
pub fn platform_label(platform: &str) -> &str {
    match platform {
        "macos" | "darwin" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        "web" => "Web",
        "ios" => "iOS",
        "android" => "Android",
        halterio_proto::CLOUD_PLATFORM => crate::cloud::CLOUD_LABEL,
        other => other,
    }
}

/// Short device id for the click-to-copy chip (`abcd1234…wxyz`).
pub fn short_id(id: &str) -> String {
    if id.len() > 12 {
        format!("{}…{}", &id[..8], &id[id.len() - 4..])
    } else {
        id.to_string()
    }
}

impl Render for DevicesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        // On screen: read each computer's figures until this stops rendering.
        self.resources.update(cx, |r, cx| r.viewed(cx));
        self.updates.update(cx, |u, cx| u.viewed(cx));
        let theme = Theme::of(cx).for_settings_surface();
        let now = Utc::now();
        // Cloud's per-session machines are not listed; the Cloud row stands
        // for them.
        let (devices, local_id, workspace_scope) = {
            let state = self.state.read(cx);
            (
                state
                    .listed_devices()
                    .map(|d| (d.clone(), state.device_presence(&d.id, now)))
                    .collect::<Vec<_>>(),
                state.local_device_id.clone(),
                state.workspace_scope,
            )
        };
        let copied = self.copied.clone();
        let usage: std::collections::HashMap<String, Vec<String>> = {
            let resources = self.resources.read(cx);
            devices
                .iter()
                // Only a computer that is there now: a reading taken before it
                // went offline would pass for a current one.
                .filter(|(d, presence)| {
                    local_id.as_deref() == Some(d.id.as_str())
                        || matches!(presence, crate::cloud::Presence::Online)
                })
                .filter_map(|(d, _)| {
                    let parts = resources.figures(&d.id)?.fragments();
                    (!parts.is_empty()).then(|| (d.id.clone(), parts))
                })
                .collect()
        };
        // Cloud machines run their own sessions; Mesh is about the person's.
        let mesh_devices: Vec<(String, String)> = devices
            .iter()
            .filter(|(d, _)| !crate::cloud::is_cloud(d))
            .map(|(d, _)| (d.id.clone(), d.name.clone()))
            .collect();
        let dialog = self
            .render_rename_dialog(window.viewport_size(), cx)
            .or_else(|| self.render_ssh_dialog(window.viewport_size(), cx));
        let ssh_hosts = crate::settings::current(cx).ssh_hosts;
        let cloud_computers = self.state.read(cx).cloud_computer_devices.clone();
        // Split into this device and the rest; each renders as rows in one
        // block, like every other settings page.
        let (local, others): (Vec<_>, Vec<_>) = devices
            .into_iter()
            .enumerate()
            .partition(|(_, (device, _))| local_id.as_deref() == Some(device.id.as_str()));
        let device_row = |ix: usize,
                          (device, presence): (halterio_proto::Device, crate::cloud::Presence),
                          first: bool| {
            let is_cloud = crate::cloud::is_cloud(&device);
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let id_copied = copied.as_deref() == Some(device.id.as_str());
            let copy_id = device.id.clone();
            let rename_id = device.id.clone();
            let rename_name = device.name.clone();
            let remove_id = device.id.clone();
            let ssh_id = device.id.clone();
            // A Cloud computer's engine reports plain "linux" (HC9: no SSH).
            let offers_ssh = ssh::offers_ssh(
                &device,
                is_local,
                is_cloud || cloud_computers.contains_key(&device.id),
            );
            let ssh_host = ssh_hosts.get(&device.id).filter(|_| offers_ssh);
            // Only a plain offline device: a live one would vanish while
            // running, and the edge owns Cloud rows.
            let removable = !is_local && !is_cloud && presence.warns();
            let mut meta: Vec<AnyElement> = vec![
                div()
                    .child(SharedString::from(if is_cloud {
                        crate::cloud::CLOUD_LABEL.to_string()
                    } else {
                        platform_label(&device.platform).to_string()
                    }))
                    .into_any_element(),
            ];
            if let Some(version) = device.version.as_deref().filter(|v| !v.is_empty()) {
                meta.push(
                    div()
                        .child(SharedString::from(widgets::halterio_version(version)))
                        .into_any_element(),
                );
            }
            if let Some(host) = ssh_host {
                meta.push(
                    div()
                        .child(SharedString::from(format!("SSH {host}")))
                        .into_any_element(),
                );
            }
            // Presence only says something about other devices.
            if !is_local {
                meta.push(
                    if matches!(
                        presence,
                        crate::cloud::Presence::Online | crate::cloud::Presence::Available
                    ) {
                        div()
                            .text_color(theme.success_muted)
                            .child(SharedString::from(presence.label()))
                            .into_any_element()
                    } else if !presence.warns() {
                        // A Cloud machine that is asleep or starting answers on
                        // its own; its last heartbeat is not news.
                        div()
                            .child(SharedString::from(presence.label()))
                            .into_any_element()
                    } else {
                        div()
                            .child(SharedString::from(format!(
                                "Last seen {}",
                                format_last_seen(device.last_seen_at, now)
                            )))
                            .into_any_element()
                    },
                );
            }
            let resource_line = usage.get(&device.id).map(|parts| {
                widgets::meta_line(
                    &theme,
                    parts
                        .iter()
                        .map(|part| div().child(SharedString::from(part.clone())).into_any_element())
                        .collect(),
                )
                .mt(px(2.0))
            });
            widgets::card_row(&theme, first)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(&theme, device.name.clone()))
                        .child(widgets::meta_line(&theme, meta))
                        .children(resource_line),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            widgets::text_action(
                                &theme,
                                widgets::ActionTone::Quiet,
                                if id_copied { "Copied" } else { "Copy ID" },
                            )
                            .id(("device-id", ix))
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Copy device ID {}", device.id))
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_id(copy_id.clone(), cx);
                                },
                            )),
                        )
                        .child(
                            widgets::text_action(&theme, widgets::ActionTone::Quiet, "Rename")
                                .id(("device-rename", ix))
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .aria_label(format!("Rename {}", device.name))
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_rename(rename_id.clone(), rename_name.clone(), cx);
                                })),
                        )
                        .when(offers_ssh, |el| {
                            el.child(
                                widgets::text_action(&theme, widgets::ActionTone::Quiet, "SSH")
                                    .id(("device-ssh", ix))
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .aria_label(format!("SSH host for {}", device.name))
                                    .tooltip(widgets::text_tooltip(
                                        "Open this computer’s checkouts in an editor over SSH",
                                    ))
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_ssh_host(ssh_id.clone(), cx);
                                    })),
                            )
                        })
                        .when(removable, |el| {
                            el.child(
                                widgets::text_action(&theme, widgets::ActionTone::QuietDanger, "Remove")
                                    .id(("device-remove", ix))
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .aria_label(format!("Remove {}", device.name))
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_device(remove_id.clone(), cx);
                                    })),
                            )
                        }),
                )
                .into_any_element()
        };
        let local_block = (!local.is_empty()).then(|| {
            let mut block = widgets::section_card(&theme).mt(px(8.0));
            for (n, (ix, device)) in local.into_iter().enumerate() {
                block = block.child(device_row(ix, device, n == 0));
            }
            block
        });
        let others_block = if others.is_empty() {
            widgets::section_card(&theme).mt(px(8.0)).child(
                widgets::card_row(&theme, true).child(
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(
                            "Sign in on another device to see it here.",
                        )),
                ),
            )
        } else {
            let mut block = widgets::section_card(&theme).mt(px(8.0));
            for (n, (ix, device)) in others.into_iter().enumerate() {
                block = block.child(device_row(ix, device, n == 0));
            }
            block
        };
        let mesh_block = self.render_mesh(&theme, &mesh_devices, local_id.as_deref(), cx);
        let card = div()
            .flex()
            .flex_col()
            .when_some(local_block, |el, block| {
                el.child(widgets::section_label(&theme, "This device").mt(px(32.0)))
                    .child(block)
            })
            // A local-only workspace never has other devices to list.
            .when(workspace_scope != Some(WorkspaceScope::Local), |el| {
                el.child(widgets::section_label(&theme, "Other devices").mt(px(32.0)))
                    .child(others_block)
            })
            .child(self.updates.clone())
            .when_some(mesh_block, |el, block| {
                el.child(widgets::section_label(&theme, "Mesh").mt(px(32.0)))
                    .child(block)
            })
            .child(self.wsl.clone());

        let scrollbar = popover::rail(self, "devices-page-scrollbar", &theme, cx);
        div()
            .id("devices-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("devices-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "Devices", None))
                                .child(widgets::page_subtitle(
                                    &theme,
                                    devices_subtitle(workspace_scope),
                                ))
                                .child(card),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .when_some(dialog, |el, dialog| el.child(dialog))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn presence_window() {
        let now = Utc::now();
        assert!(device_online(Some(now - TimeDelta::seconds(10)), now));
        assert!(device_online(Some(now - TimeDelta::seconds(70)), now));
        assert!(!device_online(Some(now - TimeDelta::seconds(71)), now));
        assert!(!device_online(None, now));
        // Clock skew (future) counts as online.
        assert!(device_online(Some(now + TimeDelta::seconds(30)), now));
    }

    #[test]
    fn last_seen_formatting() {
        let now = Utc::now();
        assert_eq!(format_last_seen(None, now), "never seen");
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::seconds(30)), now),
            "just now"
        );
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::minutes(5)), now),
            "5m ago"
        );
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::hours(3)), now),
            "3h ago"
        );
        assert_eq!(
            format_last_seen(Some(now - TimeDelta::days(2)), now),
            "2d ago"
        );
    }

    #[test]
    fn cloud_platform_reads_cloud() {
        assert_eq!(platform_label("cloud"), "Cloud");
        assert_eq!(platform_label("darwin"), "macOS");
    }

    /// Requests the page sends, and a way to answer its streams.
    struct Wire {
        runtime: tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
    }

    impl Wire {
        /// The next request, past the WSL and Updates sections' own watches
        /// (their tests are in `settings::wsl` and `settings::device_updates`).
        fn next(&mut self, cx: &mut gpui::TestAppContext) -> Option<serde_json::Value> {
            cx.run_until_parked();
            loop {
                let text = self.requests.try_recv().ok()?;
                let request: serde_json::Value = serde_json::from_str(&text).unwrap();
                if ![
                    methods::WATCH_WSL_DISTROS,
                    methods::UPDATE_STATUS,
                    methods::WATCH_HARNESS_UPDATES,
                ]
                .contains(&request["method"].as_str().unwrap_or_default())
                {
                    return Some(request);
                }
            }
        }

        fn item(
            &self,
            request: &serde_json::Value,
            item: serde_json::Value,
            cx: &mut gpui::TestAppContext,
        ) {
            let frame = serde_json::json!({ "id": request["id"], "item": item }).to_string();
            let replies = self.replies.clone();
            self.runtime.block_on(async move {
                replies.send(frame).await.unwrap();
                tokio::task::yield_now().await;
            });
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn mesh_switches_follow_the_engine_and_write_back(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        let mut wire = Wire {
            runtime,
            requests,
            replies,
        };
        let _guard = wire.runtime.enter();
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.set_test_engine(engine);
                state
            });
            DevicesPage::new(state, cx)
        });
        let watch = wire.next(cx).expect("WatchMeshSettings");
        assert_eq!(watch["method"], "WatchMeshSettings");
        wire.item(
            &watch,
            serde_json::json!({ "agents": true, "refusing": ["dev-b"] }),
            cx,
        );
        window
            .update(cx, |page, _, cx| {
                let mesh = page.mesh.clone().unwrap();
                assert!(mesh.agents && !mesh.takes_work("dev-b"));
                page.toggle_mesh(Some("dev-b".into()), cx);
                assert!(
                    page.mesh.as_ref().unwrap().takes_work("dev-b"),
                    "shown at once"
                );
            })
            .unwrap();
        let write = wire.next(cx).expect("Mutate");
        assert_eq!(write["method"], "Mutate");
        assert_eq!(
            write["params"],
            serde_json::json!({ "op": "setMesh", "deviceId": "dev-b", "takesWork": true })
        );
        window
            .update(cx, |page, _, cx| page.toggle_mesh(None, cx))
            .unwrap();
        let write = wire.next(cx).expect("Mutate");
        assert_eq!(
            write["params"],
            serde_json::json!({ "op": "setMesh", "agents": false })
        );
    }

    #[test]
    fn local_subtitle_does_not_claim_synced_metadata() {
        let copy = devices_subtitle(Some(WorkspaceScope::Local));
        assert!(copy.contains("local workspace"));
        assert!(!copy.contains("synced"));
    }
}
