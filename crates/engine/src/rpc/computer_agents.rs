//! Which agents another computer can run now: what it has, who is signed in
//! there, and the API keys saved for Cloud. A Cloud chat asks before it goes
//! to a Cloud computer (`super::cloud_computer_chat`), a continued session
//! before it goes to any (`super::chat_continuation`).

use super::*;
use crate::registry::{HarnessDescriptor, descriptor_enabled};
use halterio_proto::chat_continuation::ContinuationRefusal;
use halterio_proto::providers::signs_in;
use halterio_proto::{AgentAccountsSnapshot, ChatConfig, HarnessId, SandboxLevel};

/// `ListHarnesses` / `ListAgentAccounts` on the computer.
const CATALOG_DEADLINE: Duration = Duration::from_secs(30);

pub(super) struct ComputerAgents {
    harnesses: Vec<HarnessDescriptor>,
    /// `None`: the computer couldn't say.
    accounts: Option<AgentAccountsSnapshot>,
    /// The agents an API key saved for Cloud covers. `None`: the vault
    /// didn't answer.
    keys: Option<Vec<HarnessId>>,
}

impl ComputerAgents {
    /// Agents that can run there: enabled, and signed in on the machine or
    /// covered by a key. When the computer can't say who is signed in, every
    /// enabled agent counts (the run then says what's missing).
    pub(super) fn ready(&self) -> Vec<HarnessId> {
        let keys = self.keys.as_deref().unwrap_or_default();
        self.harnesses
            .iter()
            .filter(|d| d.installed && descriptor_enabled(d))
            .filter(|d| {
                let Some(snapshot) = &self.accounts else {
                    return true;
                };
                !signs_in(d.id)
                    || keys.contains(&d.id)
                    || snapshot
                        .accounts
                        .iter()
                        .any(|a| a.harness == d.id && a.active)
            })
            .map(|d| d.id)
            .collect()
    }

    /// Why a session with this config, held to `held_at` by its own engine,
    /// can't go on at `computer` (docs/design/continue-on-another-computer.md
    /// §5.2, 28 to 32). Stricter than [`Self::ready`]: nobody is there to
    /// see its first run fail.
    pub(super) fn refusal(
        &self,
        config: Option<&ChatConfig>,
        held_at: Option<SandboxLevel>,
        computer: &str,
    ) -> Option<ContinuationRefusal> {
        // What a session with no config of its own runs on.
        let harness = config.map_or(HarnessId::ClaudeCode, |config| config.harness);
        let agent = self.harnesses.iter().find(|d| d.id == harness);
        let Some(agent) = agent.filter(|agent| agent.installed) else {
            return Some(ContinuationRefusal::agent_not_installed(harness, computer));
        };
        if !descriptor_enabled(agent) {
            return Some(ContinuationRefusal::agent_turned_off(harness, computer));
        }
        if signs_in(harness) {
            let by_key = self.keys.as_ref().map(|keys| keys.contains(&harness));
            let on_the_machine = self.accounts.as_ref().map(|snapshot| {
                snapshot
                    .accounts
                    .iter()
                    .any(|a| a.harness == harness && a.active && !a.sign_in_needed)
            });
            match (by_key, on_the_machine) {
                (Some(true), _) | (_, Some(true)) => {}
                (Some(false), Some(false)) => {
                    return Some(ContinuationRefusal::agent_signed_out(harness, computer));
                }
                _ => return Some(ContinuationRefusal::agent_unknown(harness, computer)),
            }
        }
        let asked = config.map_or(SandboxLevel::DangerFullAccess, |config| config.sandbox);
        let level = held_at.map_or(asked, |held| held.narrowest(asked));
        let held = held_at.is_some_and(|held| held != SandboxLevel::DangerFullAccess);
        // `Can edit` is a plain default that runs as it always did, unless
        // the engine holds the session to it.
        let promised = held || level == SandboxLevel::ReadOnly;
        (promised && !agent.enforces_sandbox)
            .then(|| ContinuationRefusal::level_not_held(harness, level, computer, held))
    }
}

/// A `ListAgentAccounts` reply. `None`: it can't be read.
fn known_accounts(mut reply: serde_json::Value) -> Option<AgentAccountsSnapshot> {
    let lists = reply.as_object_mut()?;
    for name in ["accounts", "warnings", "projectAccounts"] {
        if let Some(list) = lists.get_mut(name) {
            *list = of_known_agents(list.take(), "harness");
        }
    }
    serde_json::from_value(reply).ok()
}

/// `list` without what is about an agent only a newer build knows, which
/// its entries name in `key`: no session here runs it.
fn of_known_agents(mut list: serde_json::Value, key: &str) -> serde_json::Value {
    if let Some(entries) = list.as_array_mut() {
        entries.retain(|entry| HarnessId::deserialize(&entry[key]).is_ok());
    }
    list
}

impl EngineRpc {
    /// The agents of `device`, this computer included. A Cloud computer is
    /// started if it sleeps. `Err` when its list didn't come; with `retry`
    /// it is asked for once more ([`Self::computer_ready_harnesses`]).
    pub(super) async fn agents_on(
        &self,
        device: &str,
        cloud: bool,
        retry: bool,
    ) -> Result<ComputerAgents, RpcError> {
        let list = || async {
            let reply = self
                .catalog(
                    device,
                    cloud,
                    methods::LIST_HARNESSES,
                    serde_json::json!({}),
                )
                .await?;
            serde_json::from_value(of_known_agents(reply, "id"))
                .map_err(|err| RpcError::Failed(format!("{}: {err}", methods::LIST_HARNESSES)))
        };
        let harnesses = match list().await {
            Err(_) if retry => list().await?,
            listed => listed?,
        };
        let accounts = self
            .catalog(
                device,
                cloud,
                methods::LIST_AGENT_ACCOUNTS,
                serde_json::json!({ "forceUsage": false }),
            )
            .await
            .ok()
            .and_then(known_accounts);
        let keys = if cloud {
            crate::cloud_accounts::ready_harnesses(&self.cloud()).await
        } else {
            Some(Vec::new())
        };
        Ok(ComputerAgents {
            harnesses,
            accounts,
            keys,
        })
    }

    async fn catalog(
        &self,
        device: &str,
        cloud: bool,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<serde_json::Value, RpcError> {
        params["targetDeviceId"] = serde_json::json!(device);
        let asked = async {
            if cloud {
                self.call_computer(device, method, params).await
            } else {
                self.call_on(device, method, params).await
            }
        };
        tokio::time::timeout(CATALOG_DEADLINE, asked)
            .await
            .unwrap_or_else(|_| {
                Err(RpcError::Transport(format!(
                    "no reply from device {device} for {method}"
                )))
            })
    }
}

#[cfg(test)]
#[path = "computer_agents_tests.rs"]
mod tests;
