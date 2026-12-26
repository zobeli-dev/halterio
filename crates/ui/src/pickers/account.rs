//! Q11: the model picker's Account row. Claude Code and Codex keep each
//! account in a config home of its own, so a session can run on another
//! account than the one in use, and two sessions on two accounts can run at
//! once. The row lists the target device's signed-in accounts of the
//! selected agent (from [`AccountsSnapshotCache`], which the composer's
//! usage ring keeps loaded); "Default" follows the project's pin, else the
//! account in use. An existing chat stores its pick in its config
//! (`setChatConfig`); a new chat sends it with its first run.

use super::*;
use crate::settings::accounts::AccountsSnapshotCache;
use halterio_proto::{AgentAccount, AgentAccountsSnapshot, runs_accounts_side_by_side};

/// The Account row's choices: the default (what a session without a pick
/// runs on: `project`'s pin, else the account in use) and every signed-in
/// account of `harness`. `None` when there is nothing to choose: an agent
/// with one login per device, or fewer than two signed-in accounts. Pure.
pub(crate) fn account_choices<'a>(
    snapshot: &'a AgentAccountsSnapshot,
    harness: HarnessId,
    project: Option<&str>,
) -> Option<(Option<&'a AgentAccount>, Vec<&'a AgentAccount>)> {
    if !runs_accounts_side_by_side(harness) {
        return None;
    }
    let accounts: Vec<&AgentAccount> = snapshot
        .accounts
        .iter()
        .filter(|a| a.harness == harness && a.switchable && !a.sign_in_needed)
        .collect();
    if accounts.len() < 2 {
        return None;
    }
    let pinned = project.and_then(|project| {
        snapshot
            .project_accounts
            .iter()
            .find(|pin| pin.project == project && pin.harness == harness)
    });
    let default = pinned
        .and_then(|pin| accounts.iter().find(|a| a.id == pin.account_id))
        .or_else(|| accounts.iter().find(|a| a.active))
        .copied();
    Some((default, accounts))
}

/// How an account reads in the picker: its email, else its name.
pub(crate) fn account_label(account: &AgentAccount) -> String {
    account
        .email
        .clone()
        .or_else(|| account.display_name.clone())
        .unwrap_or_else(|| "Signed in".into())
}

impl Pickers {
    /// The device the composer's accounts belong to, as
    /// [`AccountsSnapshotCache`] keys it (`None`: this device).
    fn accounts_key(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        Self::catalog_device(state).filter(|device| state.local_device_id.as_ref() != Some(device))
    }

    /// The project key of the session's (or the new session's) project.
    pub(super) fn account_project(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let space = match state.selected_chat_row() {
            Some(chat) => {
                let id = chat.space_id.as_deref()?;
                state.spaces.iter().find(|s| s.id == id)
            }
            None => state.selected_space_row(),
        }?;
        Some(halterio_proto::view::project_key(space))
    }

    /// The session's account pick for `harness` (`None`: the default).
    pub(crate) fn picked_account(&self, harness: Option<HarnessId>, cx: &App) -> Option<String> {
        let harness = harness?;
        if let Some(chat) = self.state.read(cx).selected_chat_row() {
            return chat
                .config
                .as_ref()
                .filter(|config| config.harness == harness)
                .and_then(|config| config.account.clone());
        }
        self.config
            .account
            .as_ref()
            .filter(|(picked, _)| *picked == harness)
            .map(|(_, id)| id.clone())
    }

    /// The account the session runs on when it picked one or its project is
    /// pinned to one; `None`: the account in use. For the composer's usage
    /// ring.
    pub(crate) fn session_account(&self, cx: &App) -> Option<String> {
        let harness = self.effective_harness(cx)?;
        if let Some(id) = self.picked_account(Some(harness), cx) {
            return Some(id);
        }
        let project = self.account_project(cx)?;
        let key = self.accounts_key(cx);
        cx.try_global::<AccountsSnapshotCache>()?
            .0
            .get(&key)?
            .project_accounts
            .iter()
            .find(|pin| pin.project == project && pin.harness == harness)
            .map(|pin| pin.account_id.clone())
    }

    /// The Account row, when the selected agent has accounts to choose from.
    pub(super) fn account_group(&self, cx: &App) -> Option<SettingGroup> {
        if self.title.is_some() {
            return None;
        }
        let harness = self.effective_harness(cx)?;
        let key = self.accounts_key(cx);
        let snapshot = cx.try_global::<AccountsSnapshotCache>()?.0.get(&key)?;
        let project = self.account_project(cx);
        let (default, accounts) = account_choices(snapshot, harness, project.as_deref())?;
        let picked = self
            .picked_account(Some(harness), cx)
            .filter(|id| accounts.iter().any(|a| &a.id == id));
        let mut choices = vec![SettingChoice {
            label: match default {
                Some(account) => format!("Default · {}", account_label(account)),
                None => "Default".into(),
            },
            reasoning: None,
            value: String::new(),
            selected: picked.is_none(),
            // Its label already says so: no "Default" badge beside it.
            default: false,
        }];
        choices.extend(accounts.into_iter().map(|account| SettingChoice {
            label: account_label(account),
            reasoning: None,
            value: account.id.clone(),
            selected: picked.as_deref() == Some(account.id.as_str()),
            default: false,
        }));
        Some(SettingGroup {
            id: ModelSetting::Account,
            label: "Account".into(),
            choices,
        })
    }

    /// Fixtures: open the Account row's choices.
    pub fn fixture_open_account_menu(&mut self, cx: &mut Context<Self>) {
        self.open_setting(SettingScope::Tray, ModelSetting::Account, cx);
    }

    /// Run the session on `account_id` (`""`: the default).
    pub(super) fn pick_account(&mut self, account_id: String, cx: &mut Context<Self>) {
        let account = (!account_id.is_empty()).then_some(account_id);
        if self.state.read(cx).selected_chat.is_some() {
            // The person's model with its effort and options, not what stood
            // in for it on the account it leaves.
            let model = self.chosen_model_id(cx).map(str::to_owned);
            let saved = self
                .missing_model_note(cx)
                .and_then(|_| self.state.read(cx).selected_chat_row()?.config.clone());
            self.update_chat_config(cx, move |config| {
                if let Some(saved) = saved.filter(|saved| saved.harness == config.harness) {
                    config.reasoning = saved.reasoning;
                    config.model_options = saved.model_options;
                }
                config.account = account;
                config.model = model.or(config.model.take());
            });
        } else {
            self.config.account = match (self.effective_harness(cx), account) {
                (Some(harness), Some(id)) => Some((harness, id)),
                _ => None,
            };
        }
        self.sync_account_models(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::ProjectAccount;

    fn account(id: &str, harness: HarnessId, active: bool, signed_in: bool) -> AgentAccount {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "harness": harness,
            "email": format!("{id}@example.com"),
            "planLabel": null,
            "active": active,
            "switchable": signed_in,
            "signInNeeded": !signed_in,
        }))
        .unwrap()
    }

    #[test]
    fn choices_list_signed_in_accounts_and_follow_the_project_pin() {
        let mut snapshot = AgentAccountsSnapshot {
            accounts: vec![
                account("own", HarnessId::ClaudeCode, true, true),
                account("work", HarnessId::ClaudeCode, false, true),
                account("old", HarnessId::ClaudeCode, false, false),
                account("codex", HarnessId::Codex, true, true),
            ],
            warnings: Vec::new(),
            project_accounts: Vec::new(),
        };
        let (default, accounts) =
            account_choices(&snapshot, HarnessId::ClaudeCode, Some("repo:x")).unwrap();
        assert_eq!(default.map(|a| a.id.as_str()), Some("own"));
        let ids: Vec<_> = accounts.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["own", "work"]);
        // One Codex account: nothing to choose.
        assert!(account_choices(&snapshot, HarnessId::Codex, None).is_none());
        // Agents with one login per device never get the row.
        assert!(account_choices(&snapshot, HarnessId::Cursor, None).is_none());

        snapshot.project_accounts.push(ProjectAccount {
            project: "repo:x".into(),
            harness: HarnessId::ClaudeCode,
            account_id: "work".into(),
        });
        let (default, _) =
            account_choices(&snapshot, HarnessId::ClaudeCode, Some("repo:x")).unwrap();
        assert_eq!(default.map(|a| a.id.as_str()), Some("work"));
        let (default, _) =
            account_choices(&snapshot, HarnessId::ClaudeCode, Some("repo:y")).unwrap();
        assert_eq!(default.map(|a| a.id.as_str()), Some("own"));
    }
}
