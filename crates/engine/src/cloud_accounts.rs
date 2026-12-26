//! Settings → Providers for Cloud: the user's own API keys (Claude Code:
//! `anthropic-key`; Codex: `openai-key`) and, for Claude Code, a Claude plan
//! token (below), kept by the vault, one of them active: every Cloud machine
//! uses it from its next turn when it has no sign-in of its own. This
//! device's engine answers the account calls for
//! them (`ListAgentAccounts`, `ActivateAgentAccount`, `ForgetAgentAccount`)
//! from the vault, in two places:
//!
//! - **A Cloud computer's card** (the usual place): the page passes
//!   [`CLOUD_KEYS_PARAM`] with its calls to the computer. The list is the
//!   machine's own accounts plus the keys, marked "All Cloud machines";
//!   switching to or removing a key goes to the vault, everything else to
//!   the machine. A sign-in on the computer wins over a key there (the
//!   credential broker's order), so a key reads as in use only while the
//!   machine has no active account of that agent.
//! - **[`CLOUD_ACCOUNTS_DEVICE`]**, the fallback "Cloud" entry while the
//!   user has Cloud but no computer yet: the keys alone.
//!
//! **A Claude plan for every Cloud machine** (docs/design/agent-sign-in.md
//! §3.6): a sign-in for Claude Code aimed at [`CLOUD_ACCOUNTS_DEVICE`] runs
//! `claude setup-token` on this device
//! ([`AgentAccounts::start_claude_plan_token`]) and stores the one-year token
//! it prints in the vault, next to the API keys. Machines an agent starts
//! have nobody to sign them in, so this is how a plan reaches them.
//!
//! Sign-in sessions are never stored for Cloud (§3.4): `claude auth login`
//! and a ChatGPT plan are signed in on the Cloud computer itself, by the
//! CLI, so a Codex sign-in aimed at [`CLOUD_ACCOUNTS_DEVICE`] answers with
//! where to do that instead.

use halterio_proto::{
    AgentAccount, AgentAccountsSnapshot, AgentAuthKind, CLOUD_ACCOUNTS_DEVICE, HarnessId,
    VaultAccount, VaultConnectionStatus, VaultProvider,
};
use halterio_rpc::{RpcError, RpcReply, methods, parse_params};
use serde::Deserialize;

use crate::agent_accounts::{AgentAccounts, PlanTokenSave};
use crate::cloud_client::CloudClient;

/// What a ChatGPT sign-in aimed at Cloud answers: it signs in where the
/// agent runs.
pub(crate) const CLOUD_SIGN_IN: &str = "Cloud keeps API keys only for this agent. To use a \
     ChatGPT plan, add a Cloud computer and sign in on its card in Settings → Providers.";

/// The vault's kind for a Claude plan token (`edge/vault/src/providers/keys.ts`).
pub(crate) const CLAUDE_PLAN_KIND: &str = "claude-plan";

/// The param the Providers page sends with its account calls to a Cloud
/// computer: answer with (and for) the Cloud API keys too.
pub(crate) const CLOUD_KEYS_PARAM: &str = "cloudKeys";

/// What marks a key row on a Cloud computer's card.
pub(crate) const KEY_SCOPE: &str = "All Cloud machines";

/// The account calls answered here when aimed at [`CLOUD_ACCOUNTS_DEVICE`].
pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_AGENT_ACCOUNTS
            | methods::ACTIVATE_AGENT_ACCOUNT
            | methods::FORGET_AGENT_ACCOUNT
            | methods::START_AGENT_LOGIN
            | methods::COMPLETE_AGENT_LOGIN
            | methods::POLL_AGENT_LOGIN
            | methods::CANCEL_AGENT_LOGIN
    )
}

/// The vault provider behind a Cloud harness card: its API key.
fn key_provider(harness: HarnessId) -> Option<VaultProvider> {
    match harness {
        HarnessId::ClaudeCode => Some(VaultProvider::AnthropicKey),
        HarnessId::Codex => Some(VaultProvider::OpenaiKey),
        _ => None,
    }
}

const CLOUD_HARNESSES: [HarnessId; 2] = [HarnessId::ClaudeCode, HarnessId::Codex];

fn failed(error: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountParams {
    harness: HarnessId,
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartParams {
    harness: HarnessId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginParams {
    login_id: String,
    #[serde(default)]
    code: String,
}

/// Start a Claude plan for every Cloud machine: `claude setup-token` on this
/// device, its token saved for the account's Cloud device.
async fn start_claude_plan(
    cloud: CloudClient,
    accounts: &AgentAccounts,
) -> Result<RpcReply, RpcError> {
    // Find out where the token goes before anyone signs in.
    let device = cloud
        .status()
        .await
        .map_err(failed)?
        .device_id
        .ok_or_else(|| RpcError::Failed("Turn Cloud on in Settings → Cloud first.".into()))?;
    let save: PlanTokenSave = Box::new(move |token, plan| {
        Box::pin(async move {
            cloud
                .put_claude_plan_token(&token, plan.as_deref(), vec![device])
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        })
    });
    let start = accounts
        .start_claude_plan_token(save)
        .await
        .map_err(failed)?;
    RpcReply::value(&start)
}

/// Answer one account call for Cloud. `accounts` is this device's own
/// sign-in service, which runs the Claude plan sign-in.
pub(crate) async fn dispatch(
    cloud: CloudClient,
    accounts: AgentAccounts,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    match method {
        methods::LIST_AGENT_ACCOUNTS => RpcReply::value(&snapshot(&cloud).await?),
        methods::ACTIVATE_AGENT_ACCOUNT => {
            let p: AccountParams = parse_params(params)?;
            let (provider, slot) = account_ref(p.harness, &p.account_id)?;
            cloud
                .vault_activate(provider, Some(slot))
                .await
                .map_err(failed)?;
            RpcReply::value(&snapshot(&cloud).await?)
        }
        methods::FORGET_AGENT_ACCOUNT => {
            let p: AccountParams = parse_params(params)?;
            let (provider, slot) = account_ref(p.harness, &p.account_id)?;
            cloud.vault_forget(provider, slot).await.map_err(failed)?;
            RpcReply::value(&snapshot(&cloud).await?)
        }
        methods::START_AGENT_LOGIN => {
            let p: StartParams = parse_params(params)?;
            if p.harness != HarnessId::ClaudeCode {
                return Err(RpcError::Failed(CLOUD_SIGN_IN.into()));
            }
            start_claude_plan(cloud, &accounts).await
        }
        methods::POLL_AGENT_LOGIN => {
            let p: LoginParams = parse_params(params)?;
            RpcReply::value(&accounts.poll_login(&p.login_id).await.map_err(failed)?)
        }
        methods::COMPLETE_AGENT_LOGIN => {
            let p: LoginParams = parse_params(params)?;
            accounts
                .complete_login(&p.login_id, &p.code)
                .await
                .map_err(failed)?;
            RpcReply::value(&snapshot(&cloud).await?)
        }
        methods::CANCEL_AGENT_LOGIN => {
            let p: LoginParams = parse_params(params)?;
            accounts.cancel_login(&p.login_id);
            RpcReply::value(&serde_json::json!({ "ok": true }))
        }
        other => Err(RpcError::UnknownMethod(other.to_string())),
    }
}

fn not_cloud() -> RpcError {
    RpcError::Failed("Cloud runs Codex and Claude Code only".into())
}

/// `"{provider}:{slot}"` → the card's key provider and slot.
fn account_ref(harness: HarnessId, account_id: &str) -> Result<(VaultProvider, &str), RpcError> {
    let key = key_provider(harness).ok_or_else(not_cloud)?;
    let (provider, slot) = account_id
        .split_once(':')
        .and_then(|(p, slot)| Some((VaultProvider::parse(p)?, slot)))
        .filter(|(p, slot)| *p == key && !slot.is_empty())
        .ok_or_else(|| RpcError::Failed(format!("Unknown Cloud account {account_id}")))?;
    Ok((provider, slot))
}

/// Cloud's accounts as the Providers page renders a device's.
async fn snapshot(cloud: &CloudClient) -> Result<AgentAccountsSnapshot, RpcError> {
    let mut out = Vec::new();
    for harness in CLOUD_HARNESSES {
        let key = key_provider(harness).ok_or_else(not_cloud)?;
        for account in &cloud.vault_accounts(key).await.map_err(failed)? {
            out.push(to_agent_account(harness, key, account));
        }
    }
    Ok(AgentAccountsSnapshot {
        project_accounts: Vec::new(),
        accounts: out,
        warnings: Vec::new(),
    })
}

fn to_agent_account(
    harness: HarnessId,
    provider: VaultProvider,
    account: &VaultAccount,
) -> AgentAccount {
    let reconnect = account.status == VaultConnectionStatus::NeedsReconnect;
    let plan = provider == VaultProvider::AnthropicKey && account.kind == CLAUDE_PLAN_KIND;
    let name = match provider {
        VaultProvider::AnthropicKey if plan => "Claude plan",
        VaultProvider::AnthropicKey => "Anthropic API key",
        _ => "OpenAI API key",
    };
    AgentAccount {
        id: format!("{}:{}", provider.as_str(), account.slot),
        harness,
        email: None,
        display_name: Some(
            format!("{name} {}", account.account.as_deref().unwrap_or_default())
                .trim_end()
                .to_string(),
        ),
        plan_label: Some(KEY_SCOPE.into()),
        active: account.active,
        usage_windows: Vec::new(),
        usage_fetched_at: None,
        usage_error: reconnect.then(|| {
            if plan {
                "This Claude plan token expired or was removed — connect your plan again".into()
            } else {
                "Cloud can no longer use this key — add it again".into()
            }
        }),
        organization: None,
        auth_kind: Some(if plan {
            AgentAuthKind::Oauth
        } else {
            AgentAuthKind::ApiKey
        }),
        switchable: !reconnect,
        saved_at: Some(account.updated_at),
        provider: None,
        sign_in_needed: false,
        device_login: false,
    }
}

/// The harnesses Cloud can run now: an active key that still works. `None`
/// when the vault can't be read.
pub(crate) async fn ready_harnesses(cloud: &CloudClient) -> Option<Vec<HarnessId>> {
    let vault = cloud.vault_status().await.ok().filter(|v| v.available)?;
    Some(ready_from(&vault))
}

fn ready_from(vault: &halterio_proto::VaultStatus) -> Vec<HarnessId> {
    let ready = |provider: VaultProvider| {
        vault.connections.iter().any(|c| {
            c.provider == provider
                && c.status == VaultConnectionStatus::Connected
                // An older vault holds one account and no `hasActive`.
                && (c.has_active || c.accounts == 0)
        })
    };
    CLOUD_HARNESSES
        .into_iter()
        .filter(|harness| key_provider(*harness).is_some_and(ready))
        .collect()
}

/// An account call to a Cloud computer that also covers the Cloud API keys.
pub(crate) fn wants_keys(method: &str, params: &serde_json::Value) -> bool {
    matches!(
        method,
        methods::LIST_AGENT_ACCOUNTS
            | methods::ACTIVATE_AGENT_ACCOUNT
            | methods::FORGET_AGENT_ACCOUNT
    ) && params
        .get(CLOUD_KEYS_PARAM)
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// Whether an account call names a Cloud API key (`anthropic-key:…`,
/// `openai-key:…`) rather than one of the machine's accounts (whose ids
/// have no `:`).
pub(crate) fn names_key(params: &serde_json::Value) -> bool {
    let p: Result<AccountParams, _> = serde_json::from_value(params.clone());
    p.is_ok_and(|p| account_ref(p.harness, &p.account_id).is_ok())
}

/// The vault's side of a key call to a Cloud computer: switch to or forget
/// the key.
pub(crate) async fn key_call(
    cloud: &CloudClient,
    method: &str,
    params: serde_json::Value,
) -> Result<(), RpcError> {
    let p: AccountParams = parse_params(params)?;
    let (provider, slot) = account_ref(p.harness, &p.account_id)?;
    match method {
        methods::ACTIVATE_AGENT_ACCOUNT => cloud
            .vault_activate(provider, Some(slot))
            .await
            .map(drop)
            .map_err(failed),
        methods::FORGET_AGENT_ACCOUNT => cloud
            .vault_forget(provider, slot)
            .await
            .map(drop)
            .map_err(failed),
        other => Err(RpcError::UnknownMethod(other.to_string())),
    }
}

/// Add the Cloud API keys to a Cloud computer's accounts. A key is in use
/// only while the machine has no active account of its agent: the
/// machine's own sign-in wins (credentials.rs, `BrokerMode::Computer`). A
/// vault that can't be read leaves the machine's list as it is.
pub(crate) async fn add_keys(cloud: &CloudClient, machine: &mut AgentAccountsSnapshot) {
    match snapshot(cloud).await {
        Ok(keys) => merge_keys(machine, keys.accounts),
        Err(error) => tracing::warn!(%error, "Cloud API keys unavailable for a Cloud computer"),
    }
}

fn merge_keys(machine: &mut AgentAccountsSnapshot, keys: Vec<AgentAccount>) {
    for mut key in keys {
        let signed_in = machine
            .accounts
            .iter()
            .any(|a| a.harness == key.harness && a.active);
        key.active &= !signed_in;
        machine.accounts.push(key);
    }
}

/// Whether `target` is Cloud as the Providers page addresses it.
pub(crate) fn is_cloud_accounts_target(target: &str) -> bool {
    target == CLOUD_ACCOUNTS_DEVICE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(slot: &str, active: bool) -> VaultAccount {
        VaultAccount {
            slot: slot.into(),
            status: VaultConnectionStatus::Connected,
            active,
            kind: "api-key".into(),
            account: Some("…abcd".into()),
            authorized_devices: vec!["cloud-1".into()],
            created_at: 1,
            updated_at: 2,
        }
    }

    #[test]
    fn a_harness_is_ready_with_an_active_working_key() {
        let connection = |provider, status, has_active| halterio_proto::VaultConnection {
            provider,
            status,
            authorized_devices: vec![],
            account: None,
            updated_at: 0,
            accounts: 1,
            has_active,
        };
        let vault = |connections| halterio_proto::VaultStatus {
            available: true,
            connections,
            ..Default::default()
        };
        assert_eq!(ready_from(&vault(vec![])), Vec::<HarnessId>::new());
        assert_eq!(
            ready_from(&vault(vec![
                connection(
                    VaultProvider::AnthropicKey,
                    VaultConnectionStatus::Connected,
                    true
                ),
                connection(
                    VaultProvider::OpenaiKey,
                    VaultConnectionStatus::NeedsReconnect,
                    true
                ),
                // GitHub never makes a harness ready.
                connection(VaultProvider::Github, VaultConnectionStatus::Connected, true),
            ])),
            vec![HarnessId::ClaudeCode]
        );
        assert_eq!(
            ready_from(&vault(vec![connection(
                VaultProvider::OpenaiKey,
                VaultConnectionStatus::Connected,
                false
            )])),
            Vec::<HarnessId>::new(),
            "a key that isn't active runs nothing"
        );
    }

    #[test]
    fn account_ids_name_the_cards_key() {
        assert_eq!(
            account_ref(HarnessId::ClaudeCode, "anthropic-key:a1").unwrap(),
            (VaultProvider::AnthropicKey, "a1")
        );
        // Subscription logins are no account of Cloud's.
        assert!(account_ref(HarnessId::ClaudeCode, "claude:a1").is_err());
        assert!(account_ref(HarnessId::Codex, "codex:a1").is_err());
        assert!(account_ref(HarnessId::ClaudeCode, "openai-key:a1").is_err());
        assert!(account_ref(HarnessId::Codex, "openai-key:").is_err());
        assert!(account_ref(HarnessId::Cursor, "openai-key:a1").is_err());
    }

    #[test]
    fn keys_read_as_api_key_accounts() {
        let key = to_agent_account(
            HarnessId::ClaudeCode,
            VaultProvider::AnthropicKey,
            &vault("k1", true),
        );
        assert_eq!(key.id, "anthropic-key:k1");
        assert_eq!(key.email, None);
        assert_eq!(key.display_name.as_deref(), Some("Anthropic API key …abcd"));
        assert_eq!(key.plan_label.as_deref(), Some("All Cloud machines"));
        assert_eq!(key.auth_kind, Some(AgentAuthKind::ApiKey));
        assert!(key.active && key.switchable);
        let mut gone = vault("k2", false);
        gone.status = VaultConnectionStatus::NeedsReconnect;
        let gone = to_agent_account(HarnessId::Codex, VaultProvider::OpenaiKey, &gone);
        assert!(!gone.switchable);
        assert!(gone.usage_error.unwrap().contains("add it again"));
    }

    #[test]
    fn a_plan_token_reads_as_the_claude_plan_not_as_a_key() {
        let mut token = vault("p1", true);
        token.kind = CLAUDE_PLAN_KIND.into();
        let row = to_agent_account(HarnessId::ClaudeCode, VaultProvider::AnthropicKey, &token);
        // The same id shape as a key, so switching and removing work alike.
        assert_eq!(row.id, "anthropic-key:p1");
        assert_eq!(row.display_name.as_deref(), Some("Claude plan …abcd"));
        assert_eq!(row.plan_label.as_deref(), Some("All Cloud machines"));
        assert_eq!(row.auth_kind, Some(AgentAuthKind::Oauth));
        token.status = VaultConnectionStatus::NeedsReconnect;
        let gone = to_agent_account(HarnessId::ClaudeCode, VaultProvider::AnthropicKey, &token);
        assert!(
            gone.usage_error
                .unwrap()
                .contains("connect your plan again")
        );
        // Only Claude Code has one.
        token.status = VaultConnectionStatus::Connected;
        let codex = to_agent_account(HarnessId::Codex, VaultProvider::OpenaiKey, &token);
        assert_eq!(codex.display_name.as_deref(), Some("OpenAI API key …abcd"));
    }

    #[test]
    fn a_chatgpt_sign_in_for_cloud_says_where_to_sign_in() {
        assert!(handles(methods::START_AGENT_LOGIN));
        assert!(CLOUD_SIGN_IN.contains("Cloud computer"));
        assert!(CLOUD_SIGN_IN.contains("Settings → Providers"));
    }

    #[test]
    fn a_computers_card_adds_the_keys_and_routes_them_to_the_vault() {
        let on = serde_json::json!({ "cloudKeys": true, "targetDeviceId": "cc" });
        assert!(wants_keys(methods::LIST_AGENT_ACCOUNTS, &on));
        assert!(wants_keys(methods::FORGET_AGENT_ACCOUNT, &on));
        assert!(!wants_keys(methods::START_AGENT_LOGIN, &on));
        assert!(!wants_keys(
            methods::LIST_AGENT_ACCOUNTS,
            &serde_json::json!({ "targetDeviceId": "cc" })
        ));
        let call = |harness: &str, id: &str| {
            let mut params = serde_json::json!({ "harness": harness, "accountId": id });
            params["cloudKeys"] = true.into();
            params
        };
        assert!(names_key(&call("claude-code", "anthropic-key:k1")));
        assert!(names_key(&call("codex", "openai-key:k2")));
        // The machine's own accounts (hex ids) stay the machine's.
        assert!(!names_key(&call("claude-code", "0000000000000000")));
        assert!(!names_key(&call("codex", "anthropic-key:k1")));
    }

    #[test]
    fn the_machines_own_sign_in_wins_over_a_key() {
        let account = |id: &str, harness: HarnessId, active: bool| -> AgentAccount {
            serde_json::from_value(serde_json::json!({
                "id": id, "harness": harness, "email": null, "planLabel": null, "active": active
            }))
            .unwrap()
        };
        let key = |harness, provider| to_agent_account(harness, provider, &vault("k", true));
        let mut machine = AgentAccountsSnapshot {
            accounts: vec![account("0000000000000000", HarnessId::ClaudeCode, true)],
            warnings: Vec::new(),
            project_accounts: Vec::new(),
        };
        merge_keys(
            &mut machine,
            vec![
                key(HarnessId::ClaudeCode, VaultProvider::AnthropicKey),
                key(HarnessId::Codex, VaultProvider::OpenaiKey),
            ],
        );
        let active: Vec<_> = machine
            .accounts
            .iter()
            .map(|a| (a.id.as_str(), a.active))
            .collect();
        assert_eq!(
            active,
            [
                ("0000000000000000", true),
                ("anthropic-key:k", false),
                ("openai-key:k", true),
            ]
        );
    }
}
