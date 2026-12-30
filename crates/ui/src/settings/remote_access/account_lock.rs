//! Settings → Remote access → Account lock (docs/design/one-connection-model.md
//! §6, P5): devices waiting to join the account with Approve and Deny, this
//! computer's own wait for an approval, the recovery code shown once, and
//! turning the lock on, off or resetting it. Also: the devices turning it on
//! approves, by name (RC-7); a lock turned on by a device this computer
//! didn't know, to accept (EC-2); "Reset account lock on this computer"; and
//! the devices that joined this week, with Remove. What the rows say is
//! decided in [`crate::account_lock`].

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Task, div, prelude::*, px};
use halterio_rpc::methods;

use super::{RemoteAccessPage, description, mono, row_text};
use crate::account_lock::{self as al, LockStatus, LockToConfirm, LockView, PendingDevice};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::settings::widgets;
use crate::theme::Theme;

/// A lock change waiting to be confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockConfirm {
    TurnOff,
    Reset,
    /// "Reset account lock on this computer" (no approved device needed).
    ResetHere,
}

pub struct LockPageState {
    pub(crate) confirm: Option<LockConfirm>,
    /// "Turn on" was pressed: the devices that stay approved show first.
    pub(crate) turning_on: bool,
    /// The device whose Deny waits to be confirmed.
    pub(crate) confirm_deny: Option<String>,
    pub(crate) recovery_input: Entity<ComposerInput>,
    pub(crate) busy: bool,
    task: Option<Task<()>>,
}

impl LockPageState {
    pub(super) fn new(cx: &mut Context<RemoteAccessPage>) -> (LockPageState, Vec<Subscription>) {
        let recovery_input =
            cx.new(|cx| ComposerInput::new("XXXX-XXXX-XXXX-XXXX-XXXX-XXXX", cx).with_single_line());
        let subscriptions = vec![cx.subscribe(
            &recovery_input,
            |page: &mut RemoteAccessPage, _, event, cx| match event {
                ComposerInputEvent::Submitted => page.recover_with_code(cx),
                ComposerInputEvent::Edited => cx.notify(),
                _ => {}
            },
        )];
        (
            LockPageState {
                confirm: None,
                turning_on: false,
                confirm_deny: None,
                recovery_input,
                busy: false,
                task: None,
            },
            subscriptions,
        )
    }
}

impl RemoteAccessPage {
    fn lock_status(&self, cx: &gpui::App) -> Option<LockStatus> {
        self.model.read(cx).lock().cloned()
    }

    /// The section asks for something, so the page shows it first.
    pub(super) fn lock_needs_attention(&self, cx: &gpui::App) -> bool {
        let model = self.model.read(cx);
        model.recovery_code().is_some() || al::needs_attention(&al::lock_view(model.lock()))
    }

    /// Fixtures: open a lock confirmation (`on`, `off`, `reset`).
    pub fn fixture_lock_confirm(&mut self, what: &str, cx: &mut Context<Self>) {
        self.lock.turning_on = what == "on";
        self.lock.confirm = match what {
            "off" => Some(LockConfirm::TurnOff),
            "reset" => Some(LockConfirm::Reset),
            "reset-here" => Some(LockConfirm::ResetHere),
            _ => None,
        };
        cx.notify();
    }

    /// `ChangeAccountLock {action, …}`; `done` names what happened, for the
    /// toast.
    pub(crate) fn change_lock(
        &mut self,
        params: serde_json::Value,
        action: &'static str,
        done: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.lock.busy {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.lock.busy = true;
        let model = self.model.clone();
        self.lock.task = Some(cx.spawn(async move |this, cx| {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Changed {
                status: LockStatus,
                recovery_code: Option<String>,
            }
            let changed = engine
                .client()
                .call_as::<Changed>(methods::CHANGE_ACCOUNT_LOCK, params)
                .await;
            this.update(cx, |page, cx| {
                page.lock.busy = false;
                page.lock.confirm = None;
                page.lock.turning_on = false;
                page.lock.confirm_deny = None;
                match changed {
                    Ok(changed) => {
                        model.update(cx, |model, cx| {
                            if let Some(code) = changed.recovery_code {
                                model.set_recovery_code(Some(code), cx);
                            }
                            model.set_lock(changed.status, cx);
                        });
                        if let Some(done) = done {
                            crate::toast::success(cx, done);
                        }
                    }
                    Err(err) => page.error = Some(crate::user_error::describe(action, err).into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn approve_join(&mut self, device: &PendingDevice, cx: &mut Context<Self>) {
        let done = format!("{} joined your account.", device.name);
        self.change_lock(
            // MB-3: the engine signs only the keys whose code is on screen.
            serde_json::json!({
                "action": "approve",
                "deviceId": device.device_id,
                "joinCode": device.join_code,
            }),
            "approve the device",
            Some(done),
            cx,
        );
    }

    pub(crate) fn deny_join(&mut self, device_id: String, cx: &mut Context<Self>) {
        self.change_lock(
            serde_json::json!({ "action": "deny", "deviceId": device_id }),
            "deny the device",
            Some("Denied. That device can\u{2019}t join your account.".into()),
            cx,
        );
    }

    pub(crate) fn recover_with_code(&mut self, cx: &mut Context<Self>) {
        let code = self.lock.recovery_input.read(cx).text().trim().to_string();
        if code.is_empty() {
            return;
        }
        self.lock
            .recovery_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.change_lock(
            serde_json::json!({ "action": "recover", "code": code }),
            "use the recovery code",
            // The model says "This computer is approved" when the status flips.
            None,
            cx,
        );
    }

    fn dismiss_recovery_code(&mut self, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.set_recovery_code(None, cx));
    }

    /// The section, while signed in to a server with the device directory.
    pub(super) fn render_account_lock(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self.lock_status(cx);
        let view = al::lock_view(status.as_ref());
        if view == LockView::Hidden {
            return None;
        }
        let status = status.unwrap_or_default();
        let mut column = div().flex().flex_col().gap(px(8.0));
        if let Some(code) = self.model.read(cx).recovery_code().map(str::to_string) {
            column = column.child(self.render_recovery_code(theme, &code, cx));
        }
        if let Some(reason) = &status.refused {
            column = column.child(widgets::warning_strip(
                theme,
                format!(
                    "Your Halterio server listed an account lock change this computer didn\u{2019}t accept: {reason}. \
                     It keeps the lock as it was."
                ),
            ));
        }
        let card = match &view {
            LockView::Hidden => return None,
            LockView::Off => self.render_off(theme, &status.listed, cx),
            LockView::Confirm { lock } => self.render_confirm(theme, lock, cx),
            LockView::OffElsewhere => widgets::section_card(theme)
                .mt(px(0.0))
                .child(self.render_reset_here(theme, true, al::OFF_ELSEWHERE_COPY, cx))
                .into_any_element(),
            LockView::Waiting { code } => {
                // What the account's device list says of each computer now.
                let state = self.state.read(cx);
                let now = chrono::Utc::now();
                let mut approvers = status.approvers.clone();
                for device in &mut approvers {
                    device.offline |=
                        device.kind == "computer" && !state.device_online(&device.device_id, now);
                }
                self.render_waiting(theme, code, &approvers, cx)
            }
            LockView::On { pending } => self.render_on(theme, &status, pending, cx),
        };
        column = column.child(card);
        if !status.recent.is_empty() {
            column = column.child(self.render_recent(theme, &status.recent, cx));
        }
        Some(column.into_any_element())
    }

    /// A device's row: its icon, name and kind.
    fn device_heading(theme: &Theme, device: &PendingDevice, title: SharedString) -> gpui::Div {
        let icon = match device.kind.as_str() {
            "phone" => crate::icons::SMARTPHONE,
            "browser" => crate::icons::GLOBE,
            "cloud" => crate::icons::CLOUD,
            _ => crate::icons::LAPTOP,
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                crate::icons::icon(icon)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(widgets::row_title(theme, title))
                    .child(description(theme, al::kind_label(device))),
            )
    }

    /// A lock turned on by a device this computer didn't know (EC-2):
    /// accept it here, or leave it.
    fn render_confirm(
        &mut self,
        theme: &Theme,
        lock: &LockToConfirm,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, copy) = al::confirm_copy(lock);
        let sig = lock.sig.clone();
        let busy = self.lock.busy;
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                widgets::card_row(theme, true)
                    .flex_col()
                    .items_start()
                    .gap(px(12.0))
                    .child(row_text(theme, title, copy))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .child(Self::device_heading(
                                theme,
                                &lock.by,
                                lock.by.name.clone().into(),
                            ))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Solid, "Accept")
                                    .id("account-lock-accept")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .aria_label(format!(
                                        "Accept account lock from {}",
                                        lock.by.name
                                    ))
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .when(busy, |el| el.opacity(0.5).cursor_default())
                                    .when(!busy, |el| {
                                        el.on_click(cx.listener(move |page, _, _, cx| {
                                            page.change_lock(
                                                serde_json::json!({ "action": "confirmLock", "sig": sig }),
                                                "accept account lock",
                                                Some("Account lock is on for this computer.".into()),
                                                cx,
                                            )
                                        }))
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Devices that joined the account this week, with Remove (RC-7).
    fn render_recent(
        &mut self,
        theme: &Theme,
        recent: &[PendingDevice],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = widgets::section_card(theme)
            .mt(px(0.0))
            .child(widgets::card_row(theme, true).child(row_text(
            theme,
            "New devices on your account",
            "Signed in during the last week. Remove any you don\u{2019}t know: it loses access to \
                 every computer of your account.",
        )));
        for (ix, device) in recent.iter().enumerate() {
            let confirming = self.lock.confirm_deny.as_deref() == Some(device.device_id.as_str());
            let id = device.device_id.clone();
            let action = if confirming {
                widgets::text_action(theme, widgets::ActionTone::Danger, "Remove")
                    .id(("account-recent-remove-confirm", ix))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Remove {} from your account", device.name))
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.change_lock(
                            serde_json::json!({ "action": "deny", "deviceId": id }),
                            "remove the device",
                            Some(
                                "Removed. That device can\u{2019}t reach your computers any more."
                                    .into(),
                            ),
                            cx,
                        )
                    }))
            } else {
                widgets::text_action(theme, widgets::ActionTone::QuietDanger, "Remove")
                    .id(("account-recent-remove", ix))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Remove {} from your account", device.name))
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.lock.confirm_deny = Some(id.clone());
                        cx.notify();
                    }))
            };
            card = card.child(
                widgets::card_row(theme, false)
                    .child(Self::device_heading(
                        theme,
                        device,
                        device.name.clone().into(),
                    ))
                    .child(div().flex_none().child(action)),
            );
        }
        card.into_any_element()
    }

    /// "Turn on" asks first, naming the `devices` that stay approved.
    fn render_turn_on(
        &mut self,
        theme: &Theme,
        devices: &[PendingDevice],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = widgets::section_card(theme).mt(px(0.0)).child(
            widgets::card_row(theme, true)
                .child(row_text(
                    theme,
                    "Turn on account lock?",
                    al::turn_on_copy(devices),
                ))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                                .id("account-lock-enable-cancel")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.lock.turning_on = false;
                                    cx.notify();
                                })),
                        )
                        .child(self.turn_on_button(theme, cx)),
                ),
        );
        // RC-7: the devices turning it on approves, by name, not a count.
        for device in devices {
            card = card.child(widgets::card_row(theme, false).child(Self::device_heading(
                theme,
                device,
                device.name.clone().into(),
            )));
        }
        card.into_any_element()
    }

    fn turn_on_button(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let busy = self.lock.busy;
        widgets::text_action(theme, widgets::ActionTone::Solid, "Turn on")
            .id("account-lock-enable")
            .tab_index(0)
            .role(gpui::Role::Button)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .when(busy, |el| el.opacity(0.5).cursor_default())
            .when(!busy, |el| {
                el.on_click(cx.listener(|page, _, _, cx| {
                    page.change_lock(
                        serde_json::json!({ "action": "enable" }),
                        "turn on account lock",
                        Some("Account lock is on.".into()),
                        cx,
                    )
                }))
            })
    }

    fn render_off(
        &mut self,
        theme: &Theme,
        devices: &[PendingDevice],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.lock.turning_on {
            return self.render_turn_on(theme, devices, cx);
        }
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                widgets::card_row(theme, true)
                    .child(row_text(
                        theme,
                        "Off",
                        "A device joins your account as soon as you sign in on it, and your \
                         computers tell you when one does. Turn this on so a new one also needs \
                         approval from a device you already use.",
                    ))
                    .child(
                        div().flex_none().child(
                            widgets::text_action(theme, widgets::ActionTone::Filled, "Turn on")
                                .id("account-lock-turn-on")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .focus_visible(|s| s.border_2().border_color(theme.accent))
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.lock.turning_on = true;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_waiting(
        &mut self,
        theme: &Theme,
        code: &str,
        approvers: &[al::ApproverDevice],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_recover =
            !self.lock.recovery_input.read(cx).text().trim().is_empty() && !self.lock.busy;
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                widgets::card_row(theme, true)
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(row_text(
                        theme,
                        "Approve this sign-in on another device",
                        al::waiting_copy(approvers),
                    ))
                    .when(!approvers.is_empty(), |el| {
                        el.child(join_code(theme, cx, code))
                    }),
            )
            .child(
                widgets::card_row(theme, false)
                    .child(row_text(
                        theme,
                        "Use a recovery code",
                        "No other device at hand? The recovery code approves this computer. \
                         Then approve your other waiting devices from here.",
                    ))
                    .child(
                        div()
                            .flex_none()
                            .w(px(260.0))
                            .child(self.lock.recovery_input.clone()),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Filled, "Approve")
                            .id("account-lock-recover")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .when(!can_recover, |el| el.opacity(0.5).cursor_default())
                            .when(can_recover, |el| {
                                el.on_click(
                                    cx.listener(|page, _, _, cx| page.recover_with_code(cx)),
                                )
                            }),
                    ),
            )
            .child(self.render_reset_here(
                theme,
                false,
                (
                    "Not your lock?",
                    "If you didn\u{2019}t turn account lock on, reset it on this computer. No other \
                     device is needed.",
                ),
                cx,
            ))
            .into_any_element()
    }

    /// "Reset account lock on this computer" (EC-2): forget the lock this
    /// computer pinned, with no approved device. The row says `why`, then
    /// asks first.
    fn render_reset_here(
        &mut self,
        theme: &Theme,
        first_row: bool,
        why: (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let confirming = self.lock.confirm == Some(LockConfirm::ResetHere);
        let busy = self.lock.busy;
        let actions = div().flex_none().flex().items_center().gap(px(4.0));
        let actions = if confirming {
            actions
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                        .id("account-lock-reset-here-cancel")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.lock.confirm = None;
                            cx.notify();
                        })),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Danger, "Reset here")
                        .id("account-lock-reset-here-confirm")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .when(busy, |el| el.opacity(0.5).cursor_default())
                        .when(!busy, |el| {
                            el.on_click(cx.listener(|page, _, _, cx| {
                                page.change_lock(
                                    serde_json::json!({ "action": "resetHere" }),
                                    "reset account lock",
                                    Some("This computer forgot its account lock.".into()),
                                    cx,
                                )
                            }))
                        }),
                )
        } else {
            actions.child(
                widgets::text_action(theme, widgets::ActionTone::QuietDanger, "Reset here")
                    .id("account-lock-reset-here")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.lock.confirm = Some(LockConfirm::ResetHere);
                        cx.notify();
                    })),
            )
        };
        let (title, copy) = if confirming {
            ("Reset account lock on this computer?", al::RESET_HERE_COPY)
        } else {
            why
        };
        widgets::card_row(theme, first_row)
            .child(row_text(theme, title, copy))
            .child(actions)
    }

    fn render_on(
        &mut self,
        theme: &Theme,
        status: &LockStatus,
        pending: &[PendingDevice],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = widgets::section_card(theme).mt(px(0.0));
        for (ix, device) in pending.iter().enumerate() {
            card = card.child(self.render_request(theme, ix, device, cx));
        }
        let copy = if status.has_recovery_code {
            "New devices need approval from one of yours. A recovery code can approve one when \
             none is at hand. Turn it off to let a device join as soon as you sign in on it."
        } else {
            "New devices need approval from one of yours. Make a recovery code in case none is at \
             hand, or turn it off to let a device join as soon as you sign in on it."
        };
        let confirm = self.lock.confirm;
        let actions = match confirm {
            Some(which) => {
                let (label, action, done) = match which {
                    LockConfirm::TurnOff => ("Turn off", "disable", "Account lock is off."),
                    LockConfirm::Reset => ("Reset", "reset", "Account lock was reset."),
                    LockConfirm::ResetHere => (
                        "Reset here",
                        "resetHere",
                        "This computer forgot its account lock.",
                    ),
                };
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                            .id("account-lock-cancel")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.lock.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Danger, label)
                            .id("account-lock-confirm")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.change_lock(
                                    serde_json::json!({ "action": action }),
                                    match action {
                                        "reset" | "resetHere" => "reset account lock",
                                        _ => "turn off account lock",
                                    },
                                    Some(done.into()),
                                    cx,
                                )
                            })),
                    )
            }
            None => div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "New recovery code")
                        .id("account-lock-new-code")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.change_lock(
                                serde_json::json!({ "action": "newRecoveryCode" }),
                                "make a recovery code",
                                None,
                                cx,
                            )
                        })),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::QuietDanger, "Reset")
                        .id("account-lock-reset")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.lock.confirm = Some(LockConfirm::Reset);
                            cx.notify();
                        })),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::QuietDanger, "Turn off")
                        .id("account-lock-disable")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.lock.confirm = Some(LockConfirm::TurnOff);
                            cx.notify();
                        })),
                ),
        };
        let (title, copy): (&str, SharedString) = match confirm {
            Some(LockConfirm::TurnOff) => (
                "Turn off account lock?",
                "Any device you sign in on joins your account at once, also the ones waiting now. \
                 Your computers still tell you when one joins."
                    .into(),
            ),
            Some(LockConfirm::Reset) => (
                "Reset account lock?",
                "Only this computer stays approved. Every other device, Cloud computers included, \
                 has to be approved again, and the old recovery code stops working."
                    .into(),
            ),
            Some(LockConfirm::ResetHere) => (
                "Reset account lock on this computer?",
                al::RESET_HERE_COPY.into(),
            ),
            None => ("On", copy.into()),
        };
        card.child(
            widgets::card_row(theme, pending.is_empty())
                .child(row_text(theme, title, copy))
                .child(actions),
        )
        .into_any_element()
    }

    fn render_request(
        &mut self,
        theme: &Theme,
        ix: usize,
        device: &PendingDevice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let confirming = self.lock.confirm_deny.as_deref() == Some(device.device_id.as_str());
        let busy = self.lock.busy;
        let approve = device.clone();
        let deny_id = device.device_id.clone();
        let actions = if confirming {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Keep")
                        .id(("account-lock-keep", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.lock.confirm_deny = None;
                            cx.notify();
                        })),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Danger, "Deny")
                        .id(("account-lock-deny-confirm", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label(format!("Deny {}", device.name))
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(
                            cx.listener(move |page, _, _, cx| page.deny_join(deny_id.clone(), cx)),
                        ),
                )
        } else {
            let confirm_id = device.device_id.clone();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::QuietDanger, "Deny")
                        .id(("account-lock-deny", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label(format!("Deny {}", device.name))
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.lock.confirm_deny = Some(confirm_id.clone());
                            cx.notify();
                        })),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Solid, "Approve")
                        .id(("account-lock-approve", ix))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .aria_label(format!("Approve {}", device.name))
                        .focus_visible(|s| s.border_2().border_color(theme.accent))
                        .when(busy, |el| el.opacity(0.5).cursor_default())
                        .when(!busy, |el| {
                            el.on_click(
                                cx.listener(move |page, _, _, cx| page.approve_join(&approve, cx)),
                            )
                        }),
                )
        };
        let name = if device.name.trim().is_empty() {
            "the device".to_string()
        } else {
            device.name.trim().to_string()
        };
        let icon = match device.kind.as_str() {
            "phone" => crate::icons::SMARTPHONE,
            "browser" => crate::icons::GLOBE,
            "cloud" => crate::icons::CLOUD,
            _ => crate::icons::LAPTOP,
        };
        let hint: SharedString = if confirming {
            "Deny it if you didn\u{2019}t just sign in on it. It can\u{2019}t ask again.".into()
        } else {
            format!("Approve it only if {name} shows this code.").into()
        };
        widgets::card_row(theme, ix == 0)
            .flex_col()
            .items_start()
            .gap(px(12.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_none()
                            .size(px(36.0))
                            .rounded(px(9.0))
                            .bg(theme.warning.opacity(0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::icons::icon(icon)
                                    .size(px(18.0))
                                    .text_color(theme.warning),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(widgets::row_title(theme, al::join_title(device)))
                            .child(description(theme, al::kind_label(device))),
                    ),
            )
            .child(join_code(theme, cx, &device.join_code))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(description(theme, hint)),
                    )
                    .child(actions),
            )
            .into_any_element()
    }

    fn render_recovery_code(
        &mut self,
        theme: &Theme,
        code: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy_code = code.to_string();
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                widgets::card_row(theme, true)
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(row_text(
                        theme,
                        "Save your recovery code",
                        "It\u{2019}s shown this once. With it, a new device can approve itself when \
                         none of yours is at hand. Keep it somewhere safe, like a password manager.",
                    ))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(16.0))
                            .text_color(theme.text)
                            .child(mono(cx, SharedString::from(code.to_string()))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Copy")
                                    .id("account-lock-copy-code")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            copy_code.clone(),
                                        ));
                                        crate::toast::success(cx, "Copied the recovery code.");
                                    })),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Solid, "I saved it")
                                    .id("account-lock-saved-code")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.dismiss_recovery_code(cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// A join code in its groups of four, large, on an inset plate, so it can
/// be checked against the other device's screen at a glance.
fn join_code(theme: &Theme, cx: &gpui::App, code: &str) -> gpui::Div {
    let mut plate = div()
        .w_full()
        .max_w(px(420.0))
        .px(px(18.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(theme.input_bg)
        .border_1()
        .border_color(theme.border)
        .flex()
        .justify_between()
        .gap(px(14.0))
        .text_size(crate::typography::ui_rems(20.0))
        .text_color(theme.text);
    for group in code.split('-') {
        plate = plate.child(mono(cx, SharedString::from(group.to_string())));
    }
    plate
}
