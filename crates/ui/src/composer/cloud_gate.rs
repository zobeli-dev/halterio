//! A send to Cloud that needs the person first (docs/design/cloud-providers.md
//! §1): nothing is connected (or there is nothing to connect yet), the provider
//! has to be connected again, or it makes their first Cloud computer. The message stays in the composer and a
//! notice over it says why, with the button that leads on. It goes away by
//! itself once nothing stands in the way. A send the provider itself refused
//! gets the same buttons on its failure notice.

use gpui::AnyElement;
use halterio_proto::CloudProviderProblem;

use super::*;
use crate::cloud_providers::{CloudGate, of_name, open_cloud_settings};

/// The held send: whose draft it was, and how it goes once it may.
#[derive(Default)]
pub(super) struct CloudHold {
    key: Option<String>,
    background: bool,
}

/// What a failed send's notice offers when the cloud provider was the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ProviderFix {
    /// Settings → Cloud, where it is connected.
    Settings(&'static str),
    /// The provider's own billing page.
    Billing { label: SharedString, url: String },
}

/// The fix for `message`, or `None` when no provider was the reason.
/// `billing`: the provider's name and billing page, when known.
pub(super) fn provider_fix(
    message: &str,
    billing: Option<(String, String)>,
) -> Option<ProviderFix> {
    Some(match halterio_proto::cloud_provider_problem(message)? {
        CloudProviderProblem::NotConnected => ProviderFix::Settings("Connect a cloud provider"),
        CloudProviderProblem::NeedsReconnect => ProviderFix::Settings("Reconnect"),
        CloudProviderProblem::Refused => match billing {
            Some((name, url)) => ProviderFix::Billing {
                label: format!("{} billing page", of_name(&name)).into(),
                url,
            },
            None => ProviderFix::Settings("Open Settings"),
        },
    })
}

impl Composer {
    /// What this draft's send needs first, when it goes to Cloud.
    pub(super) fn cloud_gate(&self, cx: &App) -> Option<CloudGate> {
        let state = self.state.read(cx);
        match state.selected_chat.as_deref() {
            Some(chat) => state.cloud_gate_for_chat(chat),
            None => {
                let pickers = self.pickers.read(cx);
                pickers
                    .runs_on_cloud(cx)
                    .then(|| state.cloud_gate(pickers.cloud_target(cx).as_deref()))
                    .flatten()
            }
        }
    }

    /// Hold a send that needs the person first, and say so. Sending again
    /// over the first computer's notice agrees to it, like its button.
    pub(super) fn hold_for_cloud(&mut self, background: bool, cx: &mut Context<Self>) -> bool {
        let shown = self.held_gate(cx);
        let Some(gate) = self.cloud_gate(cx) else {
            return false;
        };
        if matches!(gate, CloudGate::FirstComputer { .. }) && shown.is_some() {
            self.cloud_hold = CloudHold::default();
            self.state
                .update(cx, |state, _| state.agree_first_computer());
            return false;
        }
        self.cloud_hold = CloudHold {
            key: Some(self.current_key.clone()),
            background,
        };
        cx.notify();
        true
    }

    /// The notice to show: this draft's send was held, and still would be.
    pub(super) fn held_gate(&self, cx: &App) -> Option<CloudGate> {
        if self.cloud_hold.key.as_deref() != Some(self.current_key.as_str()) {
            return None;
        }
        self.cloud_gate(cx)
    }

    /// The engine found no Cloud computer and made none: this window's list
    /// was out of date, so the person was never asked. The draft at `key`
    /// (given back) is held behind that question, as if it had been asked
    /// first. Returns whether it is.
    pub(super) fn hold_for_first_computer(
        &mut self,
        message: &str,
        key: &str,
        background: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !halterio_proto::cloud_chats::needs_first_computer(message)
            || !self
                .state
                .update(cx, |state, cx| state.first_cloud_computer_needed(cx))
        {
            return false;
        }
        self.cloud_hold = CloudHold {
            key: Some(key.to_string()),
            background,
        };
        true
    }

    fn settle_cloud_gate(&mut self, gate: &CloudGate, cx: &mut Context<Self>) {
        match gate {
            // Nothing to do about it here: the notice has no button.
            CloudGate::Unavailable => {}
            CloudGate::Connect | CloudGate::Reconnect { .. } => cx.defer(open_cloud_settings),
            // The notice shows, so this agrees to it and sends.
            CloudGate::FirstComputer { .. } => self.submit(self.cloud_hold.background, cx),
        }
    }

    /// The held send's notice.
    pub(super) fn render_cloud_hold(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let gate = self.held_gate(cx)?;
        let this = cx.entity().downgrade();
        let settle = gate.clone();
        let button = gate.action().map(|label| {
            crate::cloud_plan_connect::action_button(label, theme, move |_, _, cx| {
                this.update(cx, |composer, cx| composer.settle_cloud_gate(&settle, cx))
                    .ok();
            })
        });
        Some(
            crate::notice::notice_chip_with_action(
                theme,
                true,
                gate.label(),
                gate.message(),
                NoticeChipIcon::Plain,
                button,
            )
            .id("composer-cloud-hold")
            .debug_selector(|| "composer-cloud-hold".into())
            .mx(px(4.0))
            .mt(px(6.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.cloud_hold = CloudHold::default();
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    /// The visible failure's way on, when the cloud provider was the reason.
    pub(super) fn failure_provider_fix(&self, cx: &App) -> Option<ProviderFix> {
        provider_fix(
            &self.visible_failure()?,
            self.state.read(cx).cloud_billing_url(),
        )
    }

    /// The failure notice's button for `fix`.
    pub(super) fn provider_fix_button(&self, fix: ProviderFix, theme: &Theme) -> AnyElement {
        let label: SharedString = match &fix {
            ProviderFix::Settings(label) => (*label).into(),
            ProviderFix::Billing { label, .. } => label.clone(),
        };
        crate::cloud_plan_connect::action_button(label, theme, move |_, _, cx| match &fix {
            ProviderFix::Settings(_) => cx.defer(open_cloud_settings),
            ProviderFix::Billing { url, .. } => crate::settings::accounts::open_login_url(url, cx),
        })
    }

    /// Fixtures: `text` sent to Cloud from the new-session composer: held
    /// when something stands in the way, or failed with `failure`.
    pub fn fixture_cloud_send(
        &mut self,
        text: &str,
        failure: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.pickers
            .update(cx, |pickers, cx| pickers.fixture_pick_cloud(cx));
        self.input.update(cx, |input, cx| input.set_text(text, cx));
        match failure {
            Some(failure) => self.failure = Some(failure.into()),
            None => self.submit(false, cx),
        }
        cx.notify();
    }
}

#[cfg(test)]
#[path = "cloud_gate_tests.rs"]
mod tests;
