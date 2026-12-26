//! The session card's "Open in <editor> over SSH" for a checkout on another
//! computer (T13). With an SSH host saved for that computer (Settings →
//! Devices), the row opens the checkout in VS Code, Cursor or Zed through
//! the editor's own SSH remote; without one, a "Set up SSH…" row opens that
//! computer's SSH host dialog. Hosts, paths and arguments: `crate::ssh_remote`.
//!
//! Not for Cloud computers (they have no SSH, HC9) and not for Windows
//! computers, phones or the web.

use super::*;
use crate::external_apps::{self, OpenApp};
use crate::ssh_remote;

/// What the card can offer for a checkout on another computer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteCheckout {
    /// An SSH host is saved: open `path` on `host`.
    Ready { host: String, path: String },
    /// The computer takes SSH but has no host yet.
    NeedsHost { device_id: String },
}

impl Shell {
    /// `chat_id`'s checkout on another computer, when SSH is for it: a Mac
    /// or Linux computer of the person's (not Cloud) with an absolute POSIX
    /// checkout path.
    fn remote_checkout(&self, chat_id: &str, cx: &App) -> Option<RemoteCheckout> {
        let state = self.state.read(cx);
        if state.chat_is_local(chat_id) {
            return None;
        }
        let chat = state.chats.iter().find(|chat| chat.id == chat_id)?;
        let device = state.devices.iter().find(|d| d.id == chat.device_id)?;
        if state.is_cloud_session_device(&device.id)
            || state.is_cloud_computer(&device.id)
            || crate::cloud::is_cloud(device)
            || crate::cloud::is_cloud_account(device)
            || !ssh_remote::platform_offers_ssh(&device.platform)
        {
            return None;
        }
        let path = ssh_remote::remote_path(chat_copy_path(chat)?)?.to_owned();
        Some(match ssh_remote::host_for(&device.id, cx) {
            Some(host) => RemoteCheckout::Ready { host, path },
            None => RemoteCheckout::NeedsHost {
                device_id: device.id.clone(),
            },
        })
    }

    /// Open `chat_id`'s remote checkout over SSH in `app`, or in the editor
    /// used last when `app` can't (Terminal, the file manager). Remembers the
    /// editor like a local open does.
    pub(super) fn open_remote_checkout_in(
        &mut self,
        chat_id: &str,
        app: OpenApp,
        cx: &mut Context<Self>,
    ) {
        let (host, path) = match self.remote_checkout(chat_id, cx) {
            Some(RemoteCheckout::Ready { host, path }) => (host, path),
            Some(RemoteCheckout::NeedsHost { device_id }) => {
                self.set_up_ssh_for(device_id, cx);
                return;
            }
            None => {
                self.show_notice(
                    crate::toast::ToastKind::Info,
                    "This session’s checkout is on another computer",
                    cx,
                );
                return;
            }
        };
        let editor = Some(app)
            .filter(|app| ssh_remote::installed_editors().any(|found| found == *app))
            .or_else(|| ssh_remote::preferred_editor(self.settings.open_in_app.as_deref()));
        let Some(editor) = editor else {
            self.show_notice(
                crate::toast::ToastKind::Info,
                "Install VS Code, Cursor or Zed to open this checkout over SSH",
                cx,
            );
            return;
        };
        if let Err(message) = external_apps::open_remote(editor, &host, &path) {
            self.show_notice(crate::toast::ToastKind::Error, message, cx);
            return;
        }
        if self.settings.open_in_app.as_deref() != Some(editor.key()) {
            self.settings.open_in_app = Some(editor.key().to_owned());
            self.schedule_save(cx);
        }
    }

    /// Settings → Devices with `device_id`'s SSH host dialog open.
    fn set_up_ssh_for(&mut self, device_id: String, cx: &mut Context<Self>) {
        self.open_settings(SettingsSection::Devices, cx);
        if self.devices_page.is_none() {
            let state = self.state.clone();
            self.devices_page = Some(cx.new(|cx| DevicesPage::new(state, cx)));
        }
        if let Some(page) = self.devices_page.clone() {
            page.update(cx, |page, cx| page.open_ssh_host(device_id, cx));
        }
    }

    /// The card's rows for a checkout on another computer: "Open in <editor>
    /// over SSH" with its editor list, or "Set up SSH…". Nothing when SSH
    /// isn't for this computer or no editor is installed here.
    pub(super) fn session_info_open_in_remote_rows(
        &mut self,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(remote) = self.remote_checkout(chat_id, cx) else {
            return Vec::new();
        };
        external_apps::ensure_icons(cx);
        let Some(app) = ssh_remote::preferred_editor(self.settings.open_in_app.as_deref()) else {
            return Vec::new();
        };
        let (host, path) = match remote {
            RemoteCheckout::Ready { host, path } => (host, path),
            RemoteCheckout::NeedsHost { device_id } => {
                let row = ssh_remote::set_up_row(theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.set_up_ssh_for(device_id.clone(), cx);
                    },
                ));
                return vec![row.into_any_element()];
            }
        };
        let expanded = self.open_in_expanded;
        let open_id = chat_id.to_owned();
        let row = ssh_remote::open_row(
            theme,
            app,
            &host,
            &path,
            expanded,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.open_in_expanded = !this.open_in_expanded;
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_in_expanded = false;
            this.close_session_info_overlay(cx);
            this.open_remote_checkout_in(&open_id, app, cx);
        }));
        let mut rows = vec![row.into_any_element()];
        if expanded {
            let mut list = ssh_remote::editor_list(theme);
            for choice in ssh_remote::installed_editors() {
                let chat_id = chat_id.to_owned();
                list = list.child(ssh_remote::editor_row(theme, choice, choice == app).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.open_in_expanded = false;
                        this.close_session_info_overlay(cx);
                        this.open_remote_checkout_in(&chat_id, choice, cx);
                    }),
                ));
            }
            rows.push(list.into_any_element());
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    fn device(id: &str, platform: &str) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "platform": platform, "lastSeenAt": Utc::now(),
        }))
        .unwrap()
    }

    fn chat(id: &str, device_id: &str, cwd: &str) -> halterio_proto::Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "deviceId": device_id, "archived": false,
            "createdAt": Utc::now(), "cwd": cwd,
        }))
        .unwrap()
    }

    fn shell(dir: &std::path::Path, cx: &mut Context<Shell>) -> Shell {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.local_device_id = Some("laptop".into());
            state.devices = vec![
                device("laptop", "macos"),
                device("studio", "macos"),
                device("box", "linux"),
                device("pc", "windows"),
                device("cloud", halterio_proto::CLOUD_PLATFORM),
                // A Cloud computer's engine reports plain "linux".
                device("hosted", "linux"),
            ];
            state
                .cloud_computer_devices
                .insert("hosted".into(), "computer-1".into());
            state.chats = vec![
                chat("here", "laptop", "/Users/me/repo"),
                chat("studio", "studio", "/Users/me/repo"),
                chat("box", "box", "/home/me/repo"),
                chat("pc", "pc", "C:\\Users\\me\\repo"),
                chat("cloud", "cloud", "/home/user/repo"),
                chat("odd", "box", "/home/me/a&calc"),
                chat("hosted", "hosted", "/home/user/repo"),
            ];
            state
        });
        Shell::new(
            state,
            EngineBootConfig {
                data_dir: dir.into(),
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: halterio_proto::HarnessId::Mock,
            },
            cx,
        )
    }

    fn init(cx: &mut TestAppContext, dir: &std::path::Path, prefs: settings::UiSettings) {
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            settings::init(prefs, dir, cx);
        });
    }

    #[gpui::test]
    fn only_another_mac_or_linux_computer_gets_the_ssh_rows(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = settings::UiSettings::default();
        prefs.ssh_hosts.insert("studio".into(), "me@studio".into());
        prefs.ssh_hosts.insert("cloud".into(), "me@cloud".into());
        prefs.ssh_hosts.insert("pc".into(), "me@pc".into());
        prefs.ssh_hosts.insert("hosted".into(), "me@hosted".into());
        init(cx, dir.path(), prefs);
        let (shell, cx) = cx.add_window_view(|_, cx| shell(dir.path(), cx));
        shell.read_with(cx, |shell, cx| {
            assert_eq!(shell.remote_checkout("here", cx), None, "this computer");
            assert_eq!(
                shell.remote_checkout("studio", cx),
                Some(RemoteCheckout::Ready {
                    host: "me@studio".into(),
                    path: "/Users/me/repo".into(),
                })
            );
            assert_eq!(
                shell.remote_checkout("box", cx),
                Some(RemoteCheckout::NeedsHost {
                    device_id: "box".into()
                })
            );
            assert_eq!(shell.remote_checkout("pc", cx), None, "Windows");
            assert_eq!(shell.remote_checkout("cloud", cx), None, "Cloud");
            assert_eq!(shell.remote_checkout("odd", cx), None, "path with &");
            assert_eq!(shell.remote_checkout("hosted", cx), None, "Cloud computer");
        });
    }

    #[gpui::test]
    fn set_up_ssh_opens_that_computers_dialog_in_settings(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        init(cx, dir.path(), settings::UiSettings::default());
        let (shell, cx) = cx.add_window_view(|_, cx| shell(dir.path(), cx));
        shell.update(cx, |shell, cx| {
            shell.debug_gate = Some(GatePhase::Ready);
            shell.open_remote_checkout_in("box", OpenApp::VsCode, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear());
        let page = shell.read_with(cx, |shell, _| {
            assert_eq!(shell.route, Route::Settings(SettingsSection::Devices));
            shell.devices_page.clone().expect("Devices page")
        });
        // Escape closes the SSH dialog first, then nothing more.
        assert!(page.update(cx, |page, cx| page.dismiss_on_escape(cx)));
        assert!(!page.update(cx, |page, cx| page.dismiss_on_escape(cx)));
    }
}
