//! Settings → Devices → a computer's SSH host (T13): what the session card's
//! "Open in <editor> over SSH" connects to. Typed by the person, kept in
//! this computer's settings and never synced (`crate::ssh_remote`).

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, div, prelude::*, px};

use super::DevicesPage;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::ssh_remote;
use crate::theme::Theme;

pub(super) struct SshHostDialog {
    device_id: String,
    device_name: String,
    input: Entity<ComposerInput>,
    /// Whether a host is saved now (the dialog then offers Remove).
    saved: bool,
    /// Why the last Save was refused, and the text it refused: the reason
    /// goes once the text changes.
    error: Option<(SharedString, String)>,
    _events: Subscription,
}

/// Whether a device row offers an SSH host: another Mac or Linux computer
/// of the person's, not a Cloud computer.
pub(super) fn offers_ssh(device: &halterio_proto::Device, is_local: bool, is_cloud: bool) -> bool {
    !is_local && !is_cloud && ssh_remote::platform_offers_ssh(&device.platform)
}

impl DevicesPage {
    /// Open `device_id`'s SSH host dialog, filled with the saved host.
    pub fn open_ssh_host(&mut self, device_id: String, cx: &mut Context<Self>) {
        let device_name = self
            .state
            .read(cx)
            .device_name(&device_id)
            .unwrap_or("this computer")
            .to_owned();
        let saved = ssh_remote::host_for(&device_id, cx);
        let input = cx.new(|cx| ComposerInput::new(ssh_remote::HOST_PLACEHOLDER, cx));
        if let Some(host) = saved.clone() {
            input.update(cx, |input, cx| input.set_text(host, cx));
        }
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| match event {
            ComposerInputEvent::Submitted => this.submit_ssh_host(cx),
            ComposerInputEvent::Edited => {
                let Some(dialog) = this.ssh.as_mut() else {
                    return;
                };
                let text = dialog.input.read(cx).text().to_string();
                if dialog
                    .error
                    .as_ref()
                    .is_some_and(|(_, refused)| *refused != text)
                {
                    dialog.error = None;
                    cx.notify();
                }
            }
            _ => {}
        });
        self.ssh = Some(SshHostDialog {
            device_id,
            device_name,
            input,
            saved: saved.is_some(),
            error: None,
            _events: events,
        });
        cx.notify();
    }

    /// Fixtures: type `text` into the open SSH dialog and press Save.
    pub fn fixture_submit_ssh_host(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = &self.ssh {
            let input = dialog.input.clone();
            input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        }
        self.submit_ssh_host(cx);
    }

    pub(super) fn dismiss_ssh_host(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ssh.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn submit_ssh_host(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.ssh.as_mut() else {
            return;
        };
        let text = dialog.input.read(cx).text().to_string();
        let device_id = dialog.device_id.clone();
        match ssh_remote::set_host(&device_id, Some(&text), cx) {
            Ok(()) => self.ssh = None,
            Err(reason) => {
                if let Some(dialog) = self.ssh.as_mut() {
                    dialog.error = Some((reason.into(), text));
                }
            }
        }
        cx.notify();
    }

    fn remove_ssh_host(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.ssh.take() else {
            return;
        };
        let _ = ssh_remote::set_host(&dialog.device_id, None, cx);
        cx.notify();
    }

    pub(super) fn render_ssh_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.ssh.as_ref()?;
        let input = dialog.input.clone();
        let error = dialog.error.as_ref().map(|(reason, _)| reason.clone());
        let saved = dialog.saved;
        let body = format!(
            "Open {}’s checkouts in VS Code, Cursor or Zed over SSH. Use a host your SSH \
             setup already reaches; Halterio sets up no keys. Kept on this computer only.",
            dialog.device_name
        );
        let focus_ring = theme.accent;
        let button = |id: &'static str, tone, label: &'static str| {
            widgets::text_action(&theme, tone, label)
                .id(id)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(move |s| s.border_2().border_color(focus_ring).opacity(1.0))
        };
        let card = popover::dialog_card(&theme)
            .id("ssh-host-card")
            .role(gpui::Role::Dialog)
            .aria_label("SSH host")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss_ssh_host(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "SSH host"))
            .child(div().mt(px(8.0)).child(popover::dialog_body(&theme, body)))
            .child(
                div()
                    .mt(px(12.0))
                    .child(popover::dialog_field(input.into_any_element())),
            )
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .id("ssh-host-error")
                        .mt(px(6.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.danger)
                        .child(error),
                )
            })
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .when(saved, |el| {
                        el.child(
                            button("ssh-host-remove", widgets::ActionTone::QuietDanger, "Remove")
                                .on_click(cx.listener(|this, _, _, cx| this.remove_ssh_host(cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button("ssh-host-cancel", widgets::ActionTone::Quiet, "Cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.dismiss_ssh_host(cx);
                            }),
                        ),
                    )
                    .child(
                        button("ssh-host-save", widgets::ActionTone::Solid, "Save")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_ssh_host(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("ssh-host-dialog", viewport, card))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(platform: &str) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": "dev", "name": "Studio", "platform": platform, "lastSeenAt": null,
        }))
        .unwrap()
    }

    #[test]
    fn only_other_macs_and_linux_computers_offer_an_ssh_host() {
        assert!(offers_ssh(&device("macos"), false, false));
        assert!(offers_ssh(&device("linux"), false, false));
        assert!(!offers_ssh(&device("macos"), true, false), "this computer");
        assert!(!offers_ssh(&device("linux"), false, true), "a Cloud computer");
        assert!(!offers_ssh(&device("windows"), false, false));
        assert!(!offers_ssh(&device("ios"), false, false));
    }

    #[gpui::test]
    fn a_refused_host_keeps_the_dialog_open_with_the_reason(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.devices = vec![device("linux")];
            state
        });
        let page = cx.new(|cx| DevicesPage::new(state, cx));
        page.update(cx, |page, cx| {
            page.open_ssh_host("dev".into(), cx);
            page.fixture_submit_ssh_host("-oProxyCommand=calc", cx);
            let dialog = page.ssh.as_ref().expect("still open");
            assert!(dialog.error.is_some());
            assert_eq!(ssh_remote::host_for("dev", cx), None);
        });
        // The edit that put the refused text there doesn't clear its reason.
        cx.run_until_parked();
        page.update(cx, |page, cx| {
            assert!(page.ssh.as_ref().unwrap().error.is_some());
            page.fixture_submit_ssh_host(" me@box ", cx);
            assert!(page.ssh.is_none());
            assert_eq!(ssh_remote::host_for("dev", cx).as_deref(), Some("me@box"));

            // Reopened, it is filled in and offers Remove.
            page.open_ssh_host("dev".into(), cx);
            let dialog = page.ssh.as_ref().unwrap();
            assert!(dialog.saved);
            assert_eq!(dialog.input.read(cx).text().to_string(), "me@box");
            page.remove_ssh_host(cx);
            assert_eq!(ssh_remote::host_for("dev", cx), None);
        });
    }
}
