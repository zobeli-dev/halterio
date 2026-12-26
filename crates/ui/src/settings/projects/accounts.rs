//! Settings → Projects → Accounts (Q11): pin a project to one account of an
//! agent that runs accounts side by side (Claude Code, Codex). Pins live on
//! each device the project has a checkout on, since accounts are that
//! device's logins (`SetProjectAccount`, forwarded like the other account
//! calls). A session's own pick in the model picker still wins.

use std::collections::HashMap;

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use halterio_proto::{AgentAccountsSnapshot, HarnessId};
use halterio_rpc::methods;

use super::{ProjectRow, ProjectsPage};
use crate::pickers::account::{account_choices, account_label};
use crate::settings::accounts::{AccountsSnapshotCache, provider_name};
use crate::settings::widgets;
use crate::theme::Theme;

/// One row: an agent with accounts to choose from, on one device.
pub(crate) struct PinRow {
    /// [`AccountsSnapshotCache`] key (`None`: this device).
    pub(crate) device: Option<String>,
    pub(crate) device_name: Option<String>,
    pub(crate) harness: HarnessId,
    /// `(id, label)`, after the "Account in use" choice.
    pub(crate) accounts: Vec<(String, String)>,
    /// The in-use account's label.
    pub(crate) in_use: Option<String>,
    /// The pinned account's index in `accounts`.
    pub(crate) pinned: Option<usize>,
}

/// The rows for `project` from each device's snapshot. Pure.
pub(crate) fn pin_rows(
    project: &str,
    devices: &[(Option<String>, Option<String>)],
    snapshots: &HashMap<Option<String>, AgentAccountsSnapshot>,
) -> Vec<PinRow> {
    let mut rows = Vec::new();
    for (device, device_name) in devices {
        let Some(snapshot) = snapshots.get(device) else {
            continue;
        };
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
            // `None` project: the in-use account as the default.
            let Some((in_use, accounts)) = account_choices(snapshot, harness, None) else {
                continue;
            };
            let pinned_id = snapshot
                .project_accounts
                .iter()
                .find(|pin| pin.project == project && pin.harness == harness)
                .map(|pin| pin.account_id.as_str());
            rows.push(PinRow {
                device: device.clone(),
                device_name: device_name.clone(),
                harness,
                pinned: pinned_id.and_then(|id| accounts.iter().position(|a| a.id == id)),
                in_use: in_use.map(account_label),
                accounts: accounts
                    .iter()
                    .map(|a| (a.id.clone(), account_label(a)))
                    .collect(),
            });
        }
    }
    rows
}

impl ProjectsPage {
    /// The project's devices as the cache keys them, with a name for each
    /// remote one; listed once each, this device first.
    fn account_devices(
        &self,
        current: &ProjectRow,
        cx: &Context<Self>,
    ) -> Vec<(Option<String>, Option<String>)> {
        let state = self.state.read(cx);
        let mut devices: Vec<(Option<String>, Option<String>)> = Vec::new();
        for device in &current.devices {
            if device.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX) {
                continue;
            }
            let key = (state.local_device_id.as_ref() != Some(device)).then(|| device.clone());
            if devices.iter().any(|(d, _)| *d == key) {
                continue;
            }
            let name = key
                .as_ref()
                .map(|id| state.device_name(id).unwrap_or(id).to_string());
            devices.push((key, name));
        }
        devices.sort_by_key(|(key, _)| key.is_some());
        devices
    }

    /// Ask each device without a cached list for one (once per page).
    fn load_account_lists(
        &mut self,
        devices: &[(Option<String>, Option<String>)],
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        for (device, _) in devices {
            let cached = cx
                .try_global::<AccountsSnapshotCache>()
                .is_some_and(|cache| cache.0.contains_key(device));
            if cached || !self.accounts_requested.insert(device.clone()) {
                continue;
            }
            let mut params = serde_json::json!({ "forceUsage": false });
            if let Some(device) = device {
                params["targetDeviceId"] = serde_json::json!(device);
            }
            let engine = engine.clone();
            let key = device.clone();
            cx.spawn(async move |this, cx| {
                let reply = engine
                    .client()
                    .call(methods::LIST_AGENT_ACCOUNTS, params)
                    .await
                    .ok()
                    .and_then(|v| serde_json::from_value::<AgentAccountsSnapshot>(v).ok());
                this.update(cx, |_, cx| {
                    if let Some(snapshot) = reply {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(key, snapshot);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn pin_account(
        &mut self,
        project: String,
        device: Option<String>,
        harness: HarnessId,
        account_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        let mut params = serde_json::json!({
            "project": project,
            "harness": harness,
            "accountId": account_id,
        });
        if let Some(device) = &device {
            params["targetDeviceId"] = serde_json::json!(device);
        }
        // Show the pick at once; the engine's reply replaces it.
        if let Some(snapshot) = cx
            .default_global::<AccountsSnapshotCache>()
            .0
            .get_mut(&device)
        {
            snapshot
                .project_accounts
                .retain(|pin| !(pin.project == project && pin.harness == harness));
            if let Some(account_id) = account_id {
                snapshot
                    .project_accounts
                    .push(halterio_proto::ProjectAccount {
                        project,
                        harness,
                        account_id,
                    });
            }
        }
        self.pin_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::SET_PROJECT_ACCOUNT, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| {
                    serde_json::from_value::<AgentAccountsSnapshot>(v).map_err(|e| e.to_string())
                });
            this.update(cx, |page, cx| {
                match result {
                    Ok(snapshot) => {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(device, snapshot);
                    }
                    Err(error) => {
                        page.error = Some(crate::user_error::describe("set the project’s account", &error));
                        page.accounts_requested.remove(&device);
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .remove(&device);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The Accounts block, when an agent on one of the project's devices has
    /// accounts to choose from.
    pub(super) fn render_accounts(
        &mut self,
        theme: &Theme,
        current: &ProjectRow,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let devices = self.account_devices(current, cx);
        self.load_account_lists(&devices, cx);
        let snapshots = cx
            .try_global::<AccountsSnapshotCache>()
            .map(|cache| cache.0.clone())
            .unwrap_or_default();
        let rows = pin_rows(&current.key, &devices, &snapshots);
        if rows.is_empty() {
            return None;
        }
        let several_devices = devices.len() > 1;
        let mut card = widgets::section_card(theme).mt_0();
        for (ix, row) in rows.into_iter().enumerate() {
            let key = (row.device.clone(), row.harness);
            let select_key = key.clone();
            let project = current.key.clone();
            let ids: Vec<String> = row.accounts.iter().map(|(id, _)| id.clone()).collect();
            let device = row.device.clone();
            let harness = row.harness;
            let mut options = vec![widgets::SelectOption::new(match &row.in_use {
                Some(label) => format!("Account in use · {label}"),
                None => "Account in use".into(),
            })];
            options.extend(
                row.accounts
                    .iter()
                    .map(|(_, label)| widgets::SelectOption::new(label.clone())),
            );
            let select = widgets::select(
                SharedString::from(format!("project-account-{ix}")),
                "Account",
                theme,
                move |page: &mut Self| page.account_selects.entry(select_key.clone()).or_default(),
            )
            .options(options, row.pinned.map_or(0, |ix| ix + 1))
            .menu_width(280.0)
            .on_select(move |page, choice, _, cx| {
                let account = choice.checked_sub(1).and_then(|ix| ids.get(ix).cloned());
                page.pin_account(project.clone(), device.clone(), harness, account, cx);
            })
            .render(self.account_selects.entry(key).or_default(), cx);
            let title = match (several_devices, &row.device_name) {
                (true, Some(name)) => format!("{} on {name}", provider_name(row.harness)),
                (true, None) => format!("{} on this computer", provider_name(row.harness)),
                _ => provider_name(row.harness).to_string(),
            };
            card = card.child(
                widgets::card_row(theme, ix == 0)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .child(widgets::row_title(theme, title))
                            .child(widgets::meta_line(
                                theme,
                                vec![
                                    div()
                                        .child(
                                            "Sessions in this project run on this account, \
                                             unless one picks its own in the model picker.",
                                        )
                                        .into_any_element(),
                                ],
                            )),
                    )
                    .child(div().flex_none().child(select)),
            );
        }
        Some(widgets::section(theme, "Accounts", card).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::{AgentAccount, ProjectAccount};

    fn account(id: &str, harness: HarnessId, active: bool) -> AgentAccount {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "harness": harness,
            "email": format!("{id}@example.com"),
            "planLabel": null,
            "active": active,
            "switchable": true,
        }))
        .unwrap()
    }

    #[test]
    fn rows_cover_each_device_and_agent_with_a_choice() {
        let mut snapshots = HashMap::new();
        snapshots.insert(
            None,
            AgentAccountsSnapshot {
                accounts: vec![
                    account("own", HarnessId::ClaudeCode, true),
                    account("work", HarnessId::ClaudeCode, false),
                    account("codex", HarnessId::Codex, true),
                ],
                warnings: Vec::new(),
                project_accounts: vec![ProjectAccount {
                    project: "repo:app".into(),
                    harness: HarnessId::ClaudeCode,
                    account_id: "work".into(),
                }],
            },
        );
        snapshots.insert(
            Some("mini".into()),
            AgentAccountsSnapshot {
                accounts: vec![
                    account("a", HarnessId::Codex, true),
                    account("b", HarnessId::Codex, false),
                ],
                warnings: Vec::new(),
                project_accounts: Vec::new(),
            },
        );
        let devices = vec![(None, None), (Some("mini".into()), Some("Mac mini".into()))];
        let rows = pin_rows("repo:app", &devices, &snapshots);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].harness, HarnessId::ClaudeCode);
        assert_eq!(rows[0].pinned, Some(1));
        assert_eq!(rows[0].in_use.as_deref(), Some("own@example.com"));
        assert_eq!(rows[1].device.as_deref(), Some("mini"));
        assert_eq!(rows[1].harness, HarnessId::Codex);
        assert_eq!(rows[1].pinned, None);
        // Another project has no pin.
        assert!(
            pin_rows("repo:other", &devices, &snapshots)[0]
                .pinned
                .is_none()
        );
    }
}
