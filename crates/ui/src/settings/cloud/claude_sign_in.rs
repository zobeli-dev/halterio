//! Whether Claude is signed in on a Cloud computer, for its row in Settings →
//! Cloud. A computer usually comes up with the person's sign-ins from its
//! cloud provider, so the row asks for one only when the computer says there
//! is none; otherwise it leads to its sign-ins quietly.

use std::collections::{HashMap, HashSet};

use gpui::{Context, Task};
use halterio_proto::{AgentAccountsSnapshot, CLOUD_ACCOUNTS_DEVICE, HarnessId};
use halterio_rpc::methods;

use super::CloudPage;

#[derive(Default)]
pub(super) struct ClaudeSignIns {
    /// By device id; [`CLOUD_ACCOUNTS_DEVICE`] is the plan or key saved for
    /// every Cloud computer. Absent: not known.
    signed_in: HashMap<String, bool>,
    asked: HashSet<String>,
    tasks: Vec<Task<()>>,
}

impl ClaudeSignIns {
    /// The computer said that nothing there can run Claude. Not when it
    /// hasn't answered: asking for a sign-in that is there reads as a fault.
    pub(super) fn missing(&self, device: &str) -> bool {
        self.signed_in.get(device) == Some(&false)
            && self.signed_in.get(CLOUD_ACCOUNTS_DEVICE) != Some(&true)
    }

    fn learn(&mut self, device: String, accounts: &AgentAccountsSnapshot) {
        let signed_in = accounts
            .accounts
            .iter()
            .any(|account| account.harness == HarnessId::ClaudeCode && account.active);
        self.signed_in.insert(device, signed_in);
    }
}

impl CloudPage {
    /// Ask each running, paired computer once per visit (the page is rebuilt
    /// on every one), and what is saved for all of them.
    pub(super) fn load_claude_sign_ins(&mut self, cx: &mut Context<Self>) {
        let mut devices: Vec<String> = self
            .computers
            .iter()
            .flat_map(|list| &list.computers)
            .filter(|computer| computer.is_ready() && self.is_paired(computer))
            .filter_map(|computer| computer.device_id.clone())
            .collect();
        if devices.is_empty() {
            return;
        }
        devices.push(CLOUD_ACCOUNTS_DEVICE.into());
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        for device in devices {
            if !self.claude.asked.insert(device.clone()) {
                continue;
            }
            let engine = engine.clone();
            let task = cx.spawn(async move |this, cx| {
                let accounts = engine
                    .client()
                    .call_as::<AgentAccountsSnapshot>(
                        methods::LIST_AGENT_ACCOUNTS,
                        serde_json::json!({ "targetDeviceId": device, "forceUsage": false }),
                    )
                    .await;
                this.update(cx, |page, cx| {
                    match accounts {
                        Ok(accounts) => page.claude.learn(device, &accounts),
                        // Asleep or just coming up: asked again with the next
                        // read of the computers.
                        Err(_) => {
                            page.claude.asked.remove(&device);
                        }
                    }
                    cx.notify();
                })
                .ok();
            });
            self.claude.tasks.push(task);
        }
    }

    /// Fixtures and tests: what `device` answered.
    pub fn fixture_claude_signed_in(
        &mut self,
        device: &str,
        signed_in: bool,
        cx: &mut Context<Self>,
    ) {
        self.claude.signed_in.insert(device.into(), signed_in);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts(harness: &str, active: bool) -> AgentAccountsSnapshot {
        serde_json::from_value(serde_json::json!({
            "accounts": [{ "id": "a", "harness": harness, "active": active }],
            "warnings": [],
        }))
        .unwrap()
    }

    #[test]
    fn a_sign_in_is_asked_for_only_when_there_is_none() {
        let mut claude = ClaudeSignIns::default();
        assert!(!claude.missing("cc"), "not known yet");
        claude.learn("cc".into(), &accounts("claude-code", true));
        assert!(!claude.missing("cc"));
        claude.learn("cc".into(), &accounts("claude-code", false));
        assert!(claude.missing("cc"), "signed out there");
        claude.learn("cc".into(), &accounts("codex", true));
        assert!(claude.missing("cc"), "another agent's sign-in");
        // A plan or key saved for Cloud runs Claude on every computer.
        claude.learn(
            CLOUD_ACCOUNTS_DEVICE.into(),
            &accounts("claude-code", true),
        );
        assert!(!claude.missing("cc"));
    }
}
