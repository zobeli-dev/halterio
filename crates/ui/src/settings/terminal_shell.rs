//! Settings → General → Terminal: the shell new terminal tabs run on a
//! Windows device — Command Prompt, PowerShell or WSL
//! (`halterio_engine::terminal_shell`). The engine that spawns the shell keeps
//! the choice, so the card addresses a device like the Git card does. It shows
//! only while a Windows device is known: elsewhere terminals run `$SHELL`.

use gpui::{AnyElement, Context, Entity, Render, Task, Window, div, prelude::*, px};
use halterio_engine::terminal_shell::{TerminalShell, TerminalShellStatus};
use halterio_rpc::methods;

use super::widgets;
use crate::icons::{self, icon};
use crate::popover::Loadable;
use crate::state::AppState;
use crate::theme::Theme;

/// A Windows device the card can address.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowsDevice {
    id: String,
    name: String,
    local: bool,
}

pub struct TerminalShellCard {
    state: Entity<AppState>,
    /// The Windows device shown; `None` while none is known (nothing renders).
    device: Option<WindowsDevice>,
    device_select: widgets::SelectState,
    shell_select: widgets::SelectState,
    status: Loadable<TerminalShellStatus>,
    saving: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    _devices: gpui::Subscription,
}

/// This device first, then the others in the order they were added. The
/// local engine counts as Windows when the app runs there, even before its
/// device row syncs.
fn windows_devices(state: &AppState) -> Vec<WindowsDevice> {
    let local_id = state.local_device_id.clone();
    let mut devices: Vec<_> = state
        .devices
        .iter()
        .filter(|device| device.platform == "windows")
        .collect();
    devices.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut found: Vec<WindowsDevice> = devices
        .into_iter()
        .map(|device| WindowsDevice {
            id: device.id.clone(),
            name: device.name.clone(),
            local: local_id.as_deref() == Some(device.id.as_str()),
        })
        .collect();
    if cfg!(windows)
        && let Some(id) = local_id
        && !found.iter().any(|device| device.local)
    {
        found.push(WindowsDevice {
            id,
            name: "This device".into(),
            local: true,
        });
    }
    found.sort_by_key(|device| !device.local);
    found
}

impl TerminalShellCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let devices = cx.observe(&state, |card, _, cx| card.follow_devices(cx));
        let mut card = Self {
            state,
            device: None,
            device_select: widgets::SelectState::default(),
            shell_select: widgets::SelectState::default(),
            status: Loadable::Idle,
            saving: false,
            error: None,
            task: None,
            _devices: devices,
        };
        card.follow_devices(cx);
        card
    }

    /// Keep showing a Windows device while one is known: the chosen one,
    /// else this device, else the first added.
    fn follow_devices(&mut self, cx: &mut Context<Self>) {
        let devices = windows_devices(self.state.read(cx));
        let current = self
            .device
            .as_ref()
            .and_then(|shown| devices.iter().find(|device| device.id == shown.id));
        match current.or(devices.first()).cloned() {
            Some(device) if self.device.as_ref() == Some(&device) => {}
            Some(device) => self.load(device, cx),
            None if self.device.is_some() => {
                self.device = None;
                self.task = None;
                self.status = Loadable::Idle;
                cx.notify();
            }
            None => {}
        }
    }

    /// For fixtures: show `status` as the device's reply.
    #[doc(hidden)]
    pub fn show_status(&mut self, status: TerminalShellStatus, cx: &mut Context<Self>) {
        self.task = None;
        self.saving = false;
        self.status = Loadable::Ready(status);
        cx.notify();
    }

    /// For fixtures: a choice on its way to the device.
    #[doc(hidden)]
    pub fn fixture_saving(&mut self, cx: &mut Context<Self>) {
        self.saving = true;
        cx.notify();
    }

    /// For fixtures: the shell menu open on the current choice.
    #[doc(hidden)]
    pub fn fixture_open_menu(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .status
            .ready()
            .and_then(|s| s.options.iter().position(|o| o.shell == s.shell))
            .unwrap_or(0);
        self.shell_select.open(selected);
        cx.notify();
    }

    fn load(&mut self, device: WindowsDevice, cx: &mut Context<Self>) {
        self.device = Some(device);
        self.status = Loadable::Loading;
        self.error = None;
        self.request(None, cx);
    }

    /// Read (or, with `save`, set) the shown device's choice.
    fn request(&mut self, save: Option<TerminalShell>, cx: &mut Context<Self>) {
        let Some(device) = self.device.clone() else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.status = Loadable::Error(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.saving = save.is_some();
        let (method, mut params) = match save {
            Some(shell) => (
                methods::SET_TERMINAL_SHELL,
                serde_json::json!({ "shell": shell }),
            ),
            None => (methods::GET_TERMINAL_SHELL, serde_json::json!({})),
        };
        // This device's engine answers directly.
        params["targetDeviceId"] = serde_json::json!((!device.local).then_some(device.id));
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| match error {
                    halterio_rpc::RpcError::UnknownMethod(_) => {
                        "Update Halterio on the selected device to change this.".to_string()
                    }
                    _ => crate::user_error::rpc("load the terminal shell setting", &error),
                })
                .and_then(|value| {
                    serde_json::from_value::<TerminalShellStatus>(value)
                        .map_err(|error| crate::user_error::describe("load the terminal shell setting", error))
                });
            this.update(cx, |card, cx| {
                let saving = std::mem::take(&mut card.saving);
                match result {
                    Ok(status) => card.status = Loadable::Ready(status),
                    Err(error) if saving => card.error = Some(error),
                    Err(error) => card.status = Loadable::Error(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn choose(&mut self, shell: TerminalShell, cx: &mut Context<Self>) {
        let Some(status) = self.status.ready() else {
            return;
        };
        if self.saving || !status.supported || status.shell == shell {
            return;
        }
        self.request(Some(shell), cx);
    }

    fn render_device_switcher(
        &self,
        devices: Vec<WindowsDevice>,
        selected: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = theme.text_muted;
        let options = devices.iter().map(|device| {
            let option = widgets::SelectOption::new(device.name.clone()).leading(move || {
                icon(icons::MONITOR)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element()
            });
            if device.local {
                option.detail("You")
            } else {
                option
            }
        });
        widgets::select(
            "terminal-shell-device",
            "Device",
            theme,
            |card: &mut Self| &mut card.device_select,
        )
        .options(options.collect::<Vec<_>>(), selected)
        .menu_width(260.0)
        .heading("Windows devices")
        .on_select(move |card, ix, _, cx| {
            if let Some(device) = devices.get(ix).cloned()
                && card.device.as_ref().map(|d| &d.id) != Some(&device.id)
            {
                card.load(device, cx);
            }
        })
        .render(&self.device_select, cx)
        .into_any_element()
    }
}

impl Render for TerminalShellCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = self.device.clone() else {
            // IM19: the section shows for copy on select on every platform.
            let theme = Theme::of(cx).for_settings_surface();
            let card = widgets::section_card(&theme).mt_0().child(
                crate::terminal::panel::copy_on_select::settings_row(&theme, true, cx),
            );
            return widgets::section(&theme, "Terminal", card).into_any_element();
        };
        let theme = Theme::of(cx).for_settings_surface();
        let devices = windows_devices(self.state.read(cx));
        let status = self.status.ready().cloned();
        let options = status
            .as_ref()
            .map(|s| s.options.clone())
            .unwrap_or_default();
        // A saved choice that's gone (WSL uninstalled) runs Command Prompt.
        let selected = status
            .as_ref()
            .and_then(|s| options.iter().position(|option| option.shell == s.shell))
            .unwrap_or(0);
        let meta = match (&self.status, &status) {
            (_, Some(status)) if !status.supported => {
                "Only Windows devices choose a terminal shell".to_string()
            }
            (_, Some(_)) => options
                .get(selected)
                .map(|option| option.program.clone())
                .unwrap_or_default(),
            (Loadable::Error(_), _) => "Couldn’t load the terminal shell".into(),
            _ => "Loading…".into(),
        };
        let interactive = status.as_ref().is_some_and(|s| s.supported) && !self.saving;

        let mut controls = div().flex_none().flex().items_center().gap(px(8.0));
        if matches!(self.status, Loadable::Error(_)) {
            controls = controls.child(
                widgets::text_action(&theme, widgets::ActionTone::Quiet, "Retry")
                    .id("terminal-shell-retry")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |card, _, _, cx| card.load(shown.clone(), cx))),
            );
        }
        // Name the device whenever it could be another one.
        if devices.len() > 1 || devices.first().is_some_and(|device| !device.local) {
            let selected_device = devices
                .iter()
                .position(|device| Some(&device.id) == self.device.as_ref().map(|d| &d.id))
                .unwrap_or(0);
            controls =
                controls.child(self.render_device_switcher(devices, selected_device, &theme, cx));
        }
        if !options.is_empty() {
            let shells: Vec<TerminalShell> = options.iter().map(|option| option.shell).collect();
            let picker = widgets::select(
                "terminal-shell",
                "Shell for new terminals",
                &theme,
                |card: &mut Self| &mut card.shell_select,
            )
            .options(
                options
                    .iter()
                    .map(|option| widgets::SelectOption::new(option.shell.label())),
                selected,
            )
            .width(176.0)
            .menu_width(220.0)
            .on_select(move |card, ix, _, cx| {
                if let Some(&shell) = shells.get(ix) {
                    card.choose(shell, cx);
                }
            })
            .render(&self.shell_select, cx);
            controls = controls.child(if interactive {
                picker.into_any_element()
            } else {
                div().opacity(0.5).child(picker).into_any_element()
            });
        }

        let error = match &self.status {
            Loadable::Error(error) => Some(error.clone()),
            _ => self.error.clone(),
        };
        let card = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(widgets::row_title(&theme, "Shell for new terminals"))
                            .child(widgets::meta_line(
                                &theme,
                                vec![div().truncate().child(meta).into_any_element()],
                            )),
                    )
                    .child(controls),
            )
            .child(crate::terminal::panel::copy_on_select::settings_row(
                &theme, false, cx,
            ))
            .when_some(error, |card, error| {
                card.child(
                    div()
                        .px(px(16.0))
                        .pb(px(16.0))
                        .child(widgets::error_strip(&theme, error).mt(px(8.0))),
                )
            });
        widgets::section(&theme, "Terminal", card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, platform: &str, minutes: i64) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id.to_uppercase(),
            "platform": platform,
            "lastSeenAt": null,
            "createdAt": chrono::Utc::now() - chrono::TimeDelta::minutes(minutes),
        }))
        .unwrap()
    }

    #[test]
    fn only_windows_devices_are_listed_with_this_device_first() {
        let mut state = AppState::new();
        state.local_device_id = Some("mac".into());
        state.devices = vec![device("mac", "macos", 30), device("studio", "macos", 20)];
        assert!(windows_devices(&state).is_empty() || cfg!(windows));

        state.devices.push(device("old-pc", "windows", 50));
        state.devices.push(device("new-pc", "windows", 10));
        let ids = |state: &AppState| -> Vec<String> {
            windows_devices(state)
                .into_iter()
                .filter(|d| d.id != "mac")
                .map(|d| d.id)
                .collect()
        };
        assert_eq!(ids(&state), ["old-pc", "new-pc"]);

        state.local_device_id = Some("new-pc".into());
        let listed = windows_devices(&state);
        assert_eq!(listed[0].id, "new-pc");
        assert!(listed[0].local);
        assert_eq!(ids(&state), ["new-pc", "old-pc"]);
    }
}
