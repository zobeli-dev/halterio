//! The person's cloud provider accounts from a signed-in phone
//! (docs/design/cloud-providers.md, `/cloud/{org}/providers`): where their
//! Cloud computers and sandboxes are made. Connect one (sign in on the
//! provider's page, or an API key), pick where new machines go, disconnect.
//!
//! The words are the web's (`apps/web/src/ui/computers/provider-rules.ts`),
//! made here once for both apps. What a provider costs and the link to its
//! billing page stay out of what crosses: the phones show neither (the app
//! stores' rules on purchases outside the app).

use halterio_proto::{
    CloudProviderConnect, CloudProviderConnection, CloudProviderFlow, CloudProviderFlowState,
    CloudProviderInfo, CloudProviderProgress, CloudProviderStatus, CloudProviderUse as Use,
    CloudProviders, PROVIDER_MACHINES_LEFT,
};

use crate::account::{Account, EdgeFailure, Inner, endpoint, http, send};
use crate::account_cloud::refusal_text;
use crate::{LinkError, on_runtime};

/// What new machines a provider is picked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CloudMachineUse {
    Computers,
    Sandboxes,
}

/// A cloud provider the account can connect.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudProvider {
    pub id: String,
    pub name: String,
    /// One line on what it is.
    pub about: String,
    /// "Cloud computers and sandboxes", "Sandboxes only".
    pub uses: String,
    /// It has a page to sign in on.
    pub by_sign_in: bool,
    /// It takes an API key.
    pub by_key: bool,
    /// The page a key is made on.
    pub key_url: Option<String>,
    /// What the key has to allow.
    pub key_hint: Option<String>,
    pub key_placeholder: Option<String>,
    /// Said before connecting: what will be made, and who bills it.
    pub before: String,
}

/// The person's account at a provider, connected to Halterio.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudConnection {
    pub id: String,
    /// [`CloudProvider::id`].
    pub provider: String,
    /// The provider's name.
    pub name: String,
    /// "Connected", "Reconnect", "Can’t start machines".
    pub state: String,
    /// The provider no longer lets Halterio in: connect it again.
    pub needs_reconnect: bool,
    /// "ada@example.com · 1 Cloud computer and 2 sandboxes".
    pub detail: String,
    /// What is wrong with it, for the person.
    pub note: Option<String>,
    /// Halterio still has machines in it.
    pub has_machines: bool,
    /// What disconnecting it does, asked before it.
    pub disconnect_text: String,
}

/// Where new machines of one kind go, when there is a choice.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudMachinePlace {
    pub what: CloudMachineUse,
    /// "New Cloud computers".
    pub title: String,
    /// The connection they go to now.
    pub connection_id: String,
    pub choices: Vec<CloudConnection>,
}

/// The account's cloud providers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountProviders {
    /// False on an edge that offers none, with none connected, and on one
    /// from before cloud providers: show nothing of them.
    pub available: bool,
    pub providers: Vec<CloudProvider>,
    pub connections: Vec<CloudConnection>,
    /// Empty while each kind has one place to go at most.
    pub places: Vec<CloudMachinePlace>,
    /// A new Cloud computer has somewhere to be made. An edge from before
    /// cloud providers makes them without.
    pub makes_computers: bool,
    /// Cloud computers can be had here, now or once a provider is connected.
    /// Where they can't, nobody is asked to connect one or sign in for them.
    pub offers_computers: bool,
    /// What the person can do about it while `makes_computers` is false.
    pub computer_need: Option<CloudComputerNeed>,
    /// Said where Add a Cloud computer would be, when what is connected can't
    /// run one (the connections themselves say the rest).
    pub add_note: Option<String>,
}

/// What stands between a Cloud session and a computer to run it on, and the
/// step that helps.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudComputerNeed {
    /// Under New session's Run on.
    pub text: String,
    /// "Connect a cloud provider", "Reconnect Boat".
    pub button: String,
    /// The provider whose page the button opens; none: the list of them.
    pub provider: Option<String>,
}

/// A sign-in under way at a provider: open `url` in the browser, then ask
/// [`Account::cloud_provider_sign_in_step`] every `interval_secs`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudProviderSignIn {
    pub flow_id: String,
    pub url: String,
    pub interval_secs: u64,
    /// Unix ms.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CloudProviderSignInStep {
    /// Ask again.
    Waiting,
    Connected,
    /// Turned down, refused or run out.
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CloudDisconnect {
    Done {
        providers: AccountProviders,
    },
    /// Nothing changed: machines are left in it. `text` says how many, and
    /// what leaving them there means.
    MachinesLeft {
        text: String,
    },
}

// ── Words ───────────────────────────────────────────────────────────────────

/// "Boat’s", "Fly.io Sprites’".
fn of_name(name: &str) -> String {
    if name.ends_with('s') {
        format!("{name}\u{2019}")
    } else {
        format!("{name}\u{2019}s")
    }
}

/// The page a sign-in finishes on, while the app waits for it.
#[uniffi::export]
pub fn cloud_sign_in_waiting_text(provider: String) -> String {
    format!(
        "Finish signing in on {} page, then come back here.",
        of_name(&provider)
    )
}

/// Under what runs in the cloud: whose account it is in.
#[uniffi::export]
pub fn cloud_billed_text() -> String {
    "They run in your cloud provider account, which bills you for them.".into()
}

fn uses_text(provider: &CloudProviderInfo) -> String {
    match (provider.runs(Use::Computers), provider.runs(Use::Sandboxes)) {
        (true, true) => "Cloud computers and sandboxes",
        (true, false) => "Cloud computers only",
        (false, _) => "Sandboxes only",
    }
    .into()
}

/// "1 Cloud computer and 2 sandboxes"; none for nothing.
fn machines_text(computers: u64, sandboxes: u64) -> Option<String> {
    let count = |n: u64, one: &str, many: &str| {
        (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
    };
    let parts: Vec<String> = [
        count(computers, "Cloud computer", "Cloud computers"),
        count(sandboxes, "sandbox", "sandboxes"),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" and "))
}

/// "Boat", "Boat or Freestyle", "Boat, Freestyle or Railway".
fn or_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).into(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// How the person gets rid of what is left. The phones delete sandboxes, not
/// Cloud computers. With no count, there may be some of either.
fn delete_text(computers: u64, sandboxes: u64) -> &'static str {
    if computers == 0 && sandboxes > 0 {
        "Delete them first"
    } else {
        "Delete them in Halterio on a computer first"
    }
}

/// Another account of a provider, while machines are left in the one that is
/// connected: the edge refuses it (`409 machines_left`).
fn other_account_text(computers: u64, sandboxes: u64) -> String {
    format!(
        "That\u{2019}s another account, and Halterio still has {} in the one connected now. {}, or disconnect that one and leave them there.",
        machines_text(computers, sandboxes).unwrap_or_else(|| "machines".into()),
        delete_text(computers, sandboxes)
    )
}

/// The disconnect step while Halterio still has machines in the account.
fn left_text(name: &str, computers: u64, sandboxes: u64) -> String {
    format!(
        "Halterio has {} in your {name} account. {}, or disconnect and leave them there: Halterio forgets them, and {name} keeps billing you for them until you delete them at {name}.",
        machines_text(computers, sandboxes).unwrap_or_else(|| "machines".into()),
        delete_text(computers, sandboxes)
    )
}

/// Where Cloud would be, when no provider is offered and none is connected.
#[uniffi::export]
pub fn cloud_not_offered_text() -> String {
    halterio_proto::CLOUD_NOT_OFFERED.into()
}

/// A provider's name; its id with a capital when the edge no longer offers it.
fn provider_name(all: &CloudProviders, id: &str) -> String {
    all.provider(id).map_or_else(
        || {
            let mut chars = id.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        },
        |p| p.name.clone(),
    )
}

fn provider(info: &CloudProviderInfo) -> CloudProvider {
    CloudProvider {
        id: info.id.clone(),
        name: info.name.clone(),
        about: info.about.clone(),
        uses: uses_text(info),
        by_sign_in: info.connects_by(CloudProviderConnect::Browser),
        by_key: info.connects_by(CloudProviderConnect::Key),
        key_url: info.key_url.clone().filter(|u| u.starts_with("https://")),
        key_hint: info.key_hint.clone(),
        key_placeholder: info.key_placeholder.clone(),
        before: format!(
            "Halterio makes machines in your account and stops them when they\u{2019}re idle. {} bills you for them.",
            info.name
        ),
    }
}

fn connection(all: &CloudProviders, c: &CloudProviderConnection) -> CloudConnection {
    let name = provider_name(all, &c.provider);
    let needs_reconnect = c.status == CloudProviderStatus::NeedsReconnect;
    let secret = if c.kind == CloudProviderConnect::Key {
        "API key"
    } else {
        "sign-in"
    };
    let note = match &c.problem {
        Some(problem) => Some(problem.clone()),
        None => needs_reconnect.then(|| {
            format!(
                "{name} no longer accepts this {secret}. Reconnect to start what\u{2019}s in it."
            )
        }),
    };
    let (computers, sandboxes) = (u64::from(c.computers), u64::from(c.sandboxes));
    let holds = machines_text(computers, sandboxes);
    let has_machines = holds.is_some();
    CloudConnection {
        id: c.id.clone(),
        provider: c.provider.clone(),
        state: if needs_reconnect {
            "Reconnect"
        } else if note.is_some() {
            "Can\u{2019}t start machines"
        } else {
            "Connected"
        }
        .into(),
        needs_reconnect,
        detail: [
            c.account.clone().filter(|a| !a.trim().is_empty()),
            Some(holds.unwrap_or_else(|| "Nothing in it yet".into())),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} "),
        note,
        has_machines,
        disconnect_text: if has_machines {
            left_text(&name, computers, sandboxes)
        } else {
            format!(
                "Halterio stops using your {name} account and deletes its {secret}. You can connect it again."
            )
        },
        name,
    }
}

/// Those that run Cloud computers and could be connected, by name.
fn computer_providers(all: &CloudProviders) -> Vec<&str> {
    all.providers
        .iter()
        .filter(|p| {
            p.runs(Use::Computers)
                && all.connection(&p.id).is_none()
                && (p.connects_by(CloudProviderConnect::Browser)
                    || p.connects_by(CloudProviderConnect::Key))
        })
        .map(|p| p.name.as_str())
        .collect()
}

/// Why no Cloud computer can be made, with the connection new ones would go
/// to. None where one can, and where the person can't change it.
fn computer_need(
    all: &CloudProviders,
    used: Option<&CloudProviderConnection>,
) -> Option<CloudComputerNeed> {
    if let Some(c) = used {
        let name = provider_name(all, &c.provider);
        return (c.status == CloudProviderStatus::NeedsReconnect).then(|| CloudComputerNeed {
            text: format!("{name} no longer lets Halterio in. Reconnect it to send this."),
            button: format!("Reconnect {name}"),
            provider: Some(c.provider.clone()),
        });
    }
    let able = computer_providers(all);
    (!able.is_empty()).then(|| CloudComputerNeed {
        text: if all.connections.is_empty() {
            "Cloud runs in your own account at a cloud provider. Connect one to send this.".into()
        } else {
            format!("{ONLY_SANDBOXES} Connect {} to send this.", or_list(&able))
        },
        button: "Connect a cloud provider".into(),
        provider: None,
    })
}

const ONLY_SANDBOXES: &str = "What you have connected runs only sandboxes.";

/// What an edge from before cloud providers stands for: nothing to show of
/// them, and Cloud computers all the same.
fn before_providers() -> AccountProviders {
    AccountProviders {
        makes_computers: true,
        offers_computers: true,
        ..account_providers(&CloudProviders::default())
    }
}

/// What both apps draw, from the edge's answer. A provider this build can't
/// connect (no way it knows) is left out.
fn account_providers(all: &CloudProviders) -> AccountProviders {
    // The default, else the first that can: the edge's own rule.
    let able = |what: Use| -> Vec<&CloudProviderConnection> {
        all.connections
            .iter()
            .filter(|c| all.provider(&c.provider).is_some_and(|p| p.runs(what)))
            .collect()
    };
    let used = |what: Use| {
        let able = able(what);
        all.default_for(what)
            .filter(|c| able.iter().any(|a| a.id == c.id))
            .or(able.first().copied())
    };
    let place = |what: Use, kind: CloudMachineUse, title: &str| {
        let choices = able(what);
        (choices.len() > 1).then(|| CloudMachinePlace {
            what: kind,
            title: title.into(),
            connection_id: used(what).map(|c| c.id.clone()).unwrap_or_default(),
            choices: choices.into_iter().map(|c| connection(all, c)).collect(),
        })
    };
    AccountProviders {
        available: all.available,
        providers: all
            .providers
            .iter()
            .map(provider)
            .filter(|p| p.by_sign_in || p.by_key)
            .collect(),
        connections: all.connections.iter().map(|c| connection(all, c)).collect(),
        places: [
            place(
                Use::Computers,
                CloudMachineUse::Computers,
                "New Cloud computers",
            ),
            place(Use::Sandboxes, CloudMachineUse::Sandboxes, "New sandboxes"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        makes_computers: used(Use::Computers)
            .is_some_and(|c| c.status == CloudProviderStatus::Connected),
        offers_computers: used(Use::Computers).is_some() || !computer_providers(all).is_empty(),
        computer_need: computer_need(all, used(Use::Computers)),
        add_note: (!all.connections.is_empty() && used(Use::Computers).is_none()).then(|| {
            match computer_providers(all).as_slice() {
                [] => "New Cloud computers aren\u{2019}t available for this account yet.".into(),
                able => format!(
                    "{ONLY_SANDBOXES} Connect {} to add a Cloud computer.",
                    or_list(able)
                ),
            }
        }),
    }
}

/// The edge's own answer (`GET /cloud/{org}/providers`) read: for the apps'
/// demo and tests. One without a `providers` list stands for an edge from
/// before them.
#[uniffi::export]
pub fn read_account_providers(json: String) -> AccountProviders {
    read(serde_json::from_str(&json).unwrap_or_default())
}

// ── The edge ────────────────────────────────────────────────────────────────

/// The provider checks a new key or says goodbye to an old one meanwhile.
const CHANGE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

fn providers_path(inner: &Inner, rest: &[&str]) -> Result<String, LinkError> {
    let plain = |part: &&str| {
        !part.is_empty()
            && part.len() <= 128
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if !rest.iter().all(plain) {
        return Err(LinkError::Failed {
            message: "That isn\u{2019}t a cloud provider.".into(),
        });
    }
    let rest: String = rest.iter().map(|part| format!("/{part}")).collect();
    Ok(endpoint(
        &inner.edge_url,
        &format!("cloud/{}/providers{rest}", inner.org_id),
    ))
}

fn read(value: serde_json::Value) -> AccountProviders {
    if value.get("providers").is_none() {
        return before_providers();
    }
    let all: CloudProviders = serde_json::from_value(value).unwrap_or_else(|err| {
        tracing::warn!(error = %err, "account: the cloud providers couldn't be read");
        CloudProviders::default()
    });
    account_providers(&all.from_edge())
}

/// Why connecting, picking or disconnecting a provider failed: the edge's own
/// sentence, also when it is the provider that couldn't be asked (5xx).
fn change_failure(failure: EdgeFailure) -> LinkError {
    match failure {
        EdgeFailure::Status { code, body, .. } if code == PROVIDER_MACHINES_LEFT => {
            let count = |key: &str| body[key].as_u64().unwrap_or(0);
            LinkError::Refused {
                message: other_account_text(count("computers"), count("sandboxes")),
                code,
            }
        }
        EdgeFailure::Status {
            status: 500..,
            code,
            message: Some(message),
            ..
        } => LinkError::Refused {
            message: refusal_text(&code, Some(&message)),
            code,
        },
        other => other.into(),
    }
}

/// A provider's page is https; the test rig's own edge plays one over http.
fn opens(edge_url: &str, url: &str) -> bool {
    url.starts_with("https://")
        || (edge_url.starts_with("http://") && url.starts_with(edge_url.trim_end_matches('/')))
}

/// How a sign-in stands, from one question about it. One that didn't arrive
/// is asked again; one the edge refused ends the sign-in.
fn step(
    reply: Result<serde_json::Value, EdgeFailure>,
    expires_at: i64,
    now: i64,
) -> CloudProviderSignInStep {
    let failed = |message: String| CloudProviderSignInStep::Failed { message };
    let unfinished = || "The sign-in didn\u{2019}t finish. Try again.".to_string();
    match reply {
        Ok(value) => match serde_json::from_value::<CloudProviderProgress>(value) {
            Ok(CloudProviderProgress {
                state: CloudProviderFlowState::Connected,
                ..
            }) => return CloudProviderSignInStep::Connected,
            Ok(CloudProviderProgress {
                state: CloudProviderFlowState::Failed,
                error,
            }) => {
                return failed(match error {
                    Some(error) if halterio_proto::provider_machines_left(&error) => {
                        other_account_text(0, 0)
                    }
                    Some(error) => error,
                    None => unfinished(),
                });
            }
            Ok(_) => {}
            Err(_) => return failed(unfinished()),
        },
        // Used, run out or never there.
        Err(EdgeFailure::Status { status: 404, .. }) => {
            return failed("This sign-in is over. Start again.".into());
        }
        Err(failure) if failure.is_refusal() => {
            return failed(LinkError::from(failure).to_string());
        }
        Err(_) => {}
    }
    if now >= expires_at {
        failed("The sign-in took too long. Try again.".into())
    } else {
        CloudProviderSignInStep::Waiting
    }
}

#[uniffi::export]
impl Account {
    /// The account's cloud providers: those it can connect, those connected.
    pub async fn cloud_providers(&self) -> Result<AccountProviders, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = providers_path(&inner, &[])?;
            match send(http().get(url).bearer_auth(token)).await {
                Ok(value) => Ok(read(value)),
                Err(EdgeFailure::Status {
                    status: 404 | 501, ..
                }) => Ok(before_providers()),
                Err(other) => Err(other.into()),
            }
        })
        .await
    }

    /// Connect `provider` with an API key. It goes to the edge once and is
    /// kept nowhere on the phone.
    pub async fn connect_cloud_provider(
        &self,
        provider: String,
        key: String,
    ) -> Result<AccountProviders, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let request = http()
                .put(providers_path(&inner, &[&provider])?)
                .bearer_auth(token)
                .timeout(CHANGE_WAIT)
                .json(&serde_json::json!({ "key": key.trim() }));
            Ok(read(send(request).await.map_err(change_failure)?))
        })
        .await
    }

    /// Start a sign-in at `provider`.
    pub async fn start_cloud_provider_sign_in(
        &self,
        provider: String,
    ) -> Result<CloudProviderSignIn, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let request = http()
                .post(providers_path(&inner, &[&provider, "connect"])?)
                .bearer_auth(token)
                .json(&serde_json::json!({}));
            let flow: CloudProviderFlow =
                serde_json::from_value(send(request).await.map_err(change_failure)?)
                    .ok()
                    .filter(|flow: &CloudProviderFlow| opens(&inner.edge_url, &flow.url))
                    .ok_or_else(|| LinkError::Failed {
                        message: "The sign-in page couldn\u{2019}t be opened. Try again.".into(),
                    })?;
            Ok(CloudProviderSignIn {
                flow_id: flow.flow_id,
                url: flow.url,
                interval_secs: flow.interval_secs.clamp(1, 30),
                expires_at: flow.expires_at,
            })
        })
        .await
    }

    /// Ask once how a sign-in stands. The app asks again every
    /// `interval_secs` while it is [`CloudProviderSignInStep::Waiting`] and
    /// in front; the person is at the provider's page meanwhile.
    pub async fn cloud_provider_sign_in_step(
        &self,
        flow: CloudProviderSignIn,
    ) -> CloudProviderSignInStep {
        let inner = self.inner.clone();
        let asked = on_runtime(async move {
            let reply = match inner.bearer().await {
                Ok(token) => {
                    let url = providers_path(&inner, &["flows", &flow.flow_id])?;
                    send(http().get(url).bearer_auth(token)).await
                }
                Err(LinkError::Unreachable { .. }) => {
                    Err(EdgeFailure::Network { timed_out: false })
                }
                Err(other) => return Err(other),
            };
            let now = chrono::Utc::now().timestamp_millis();
            Ok(step(reply, flow.expires_at, now))
        })
        .await;
        asked.unwrap_or_else(|err| CloudProviderSignInStep::Failed {
            message: err.to_string(),
        })
    }

    /// Make new machines of this kind on `connection_id` from now on.
    pub async fn set_cloud_machine_place(
        &self,
        what: CloudMachineUse,
        connection_id: String,
    ) -> Result<AccountProviders, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let what = match what {
                CloudMachineUse::Computers => "computers",
                CloudMachineUse::Sandboxes => "sandboxes",
            };
            let request = http()
                .post(providers_path(&inner, &["default"])?)
                .bearer_auth(token)
                .json(&serde_json::json!({ "use": what, "connectionId": connection_id }));
            Ok(read(send(request).await.map_err(change_failure)?))
        })
        .await
    }

    /// Disconnect `provider`. With machines left in it nothing happens
    /// unless `forget`: then Halterio forgets them and they stay in the
    /// person's account.
    pub async fn disconnect_cloud_provider(
        &self,
        provider: String,
        name: String,
        forget: bool,
    ) -> Result<CloudDisconnect, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let mut request = http()
                .delete(providers_path(&inner, &[&provider])?)
                .bearer_auth(token)
                .timeout(CHANGE_WAIT);
            if forget {
                request = request.query(&[("forget", "1")]);
            }
            match send(request).await {
                Ok(value) => Ok(CloudDisconnect::Done {
                    providers: read(value),
                }),
                Err(EdgeFailure::Status { code, body, .. }) if code == PROVIDER_MACHINES_LEFT => {
                    let count = |key: &str| body[key].as_u64().unwrap_or(0);
                    Ok(CloudDisconnect::MachinesLeft {
                        text: left_text(&name, count("computers"), count("sandboxes")),
                    })
                }
                Err(other) => Err(change_failure(other)),
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_cloud::tests::edge;
    use serde_json::json;

    fn all(connections: serde_json::Value) -> serde_json::Value {
        json!({
            "providers": [
                { "id": "daytona", "name": "Daytona", "uses": ["sandboxes"], "connect": ["key"], "about": "Sandboxes that start quickly." },
                { "id": "boat", "name": "Boat", "uses": ["computers", "sandboxes"], "connect": ["browser", "key"], "about": "Linux machines that sleep when idle.",
                  "costNote": "From $20 a month at Boat.", "keyUrl": "https://boat.dev/keys", "billingUrl": "https://boat.dev/billing" },
                { "id": "later", "name": "Later", "uses": ["computers"], "connect": ["passkey"] }
            ],
            "connections": connections,
            "defaults": { "sandboxes": "cx-2" }
        })
    }

    #[test]
    fn what_a_provider_and_a_connection_say() {
        let read = read(all(json!([
            { "id": "cx-1", "provider": "boat", "account": "ada@example.com", "kind": "browser", "status": "connected", "computers": 1, "sandboxes": 2 },
            { "id": "cx-3", "provider": "acme", "kind": "key", "status": "needsReconnect" }
        ])));
        // One with no way of connecting this build knows isn't offered.
        assert_eq!(
            read.providers
                .iter()
                .map(|p| (p.id.as_str(), p.uses.as_str(), p.by_sign_in, p.by_key))
                .collect::<Vec<_>>(),
            [
                ("daytona", "Sandboxes only", false, true),
                ("boat", "Cloud computers and sandboxes", true, true)
            ]
        );
        assert_eq!(
            read.providers[1].before,
            "Halterio makes machines in your account and stops them when they’re idle. Boat bills you for them."
        );
        // No price and no billing page crosses to the phones.
        let shown = format!("{:?}", read.providers);
        assert!(
            !shown.contains('$') && !shown.contains("billing"),
            "{shown}"
        );

        let boat = &read.connections[0];
        assert_eq!(
            (boat.state.as_str(), boat.detail.as_str(), &boat.note),
            (
                "Connected",
                "ada@example.com · 1 Cloud computer and 2 sandboxes",
                &None
            )
        );
        assert!(boat.has_machines);
        assert!(boat.disconnect_text.starts_with(
            "Halterio has 1 Cloud computer and 2 sandboxes in your Boat account. Delete them in Halterio on a computer first, or disconnect and leave them there"
        ));
        // Sandboxes the phone deletes itself.
        assert!(left_text("Boat", 0, 2).contains(". Delete them first, or"));
        // One the edge no longer offers still has a name.
        let acme = &read.connections[1];
        assert_eq!(
            (acme.name.as_str(), acme.state.as_str()),
            ("Acme", "Reconnect")
        );
        assert_eq!(
            acme.note.as_deref(),
            Some("Acme no longer accepts this API key. Reconnect to start what’s in it.")
        );
        assert_eq!(
            acme.disconnect_text,
            "Halterio stops using your Acme account and deletes its API key. You can connect it again."
        );
        // One place each: nothing to pick.
        assert!(read.places.is_empty() && read.makes_computers);
    }

    #[test]
    fn a_provider_s_own_trouble_is_its_words() {
        let read = read(all(json!([
            { "id": "cx-1", "provider": "boat", "status": "connected", "problem": "Your trial has ended." }
        ])));
        let boat = &read.connections[0];
        assert_eq!(
            (boat.state.as_str(), boat.note.as_deref()),
            ("Can’t start machines", Some("Your trial has ended."))
        );
        assert!(!boat.needs_reconnect);
    }

    #[test]
    fn where_new_machines_go_is_asked_only_with_a_choice() {
        let connected = |status: &str| {
            json!([
                { "id": "cx-1", "provider": "boat", "status": status },
                { "id": "cx-2", "provider": "daytona", "status": "connected" }
            ])
        };
        let both = read(all(connected("connected")));
        assert_eq!(both.places.len(), 1);
        let sandboxes = &both.places[0];
        assert_eq!(
            (sandboxes.title.as_str(), sandboxes.connection_id.as_str()),
            ("New sandboxes", "cx-2")
        );
        assert_eq!(sandboxes.choices.len(), 2);
        assert!(both.makes_computers);
        // Nowhere to make a Cloud computer until Boat is connected again.
        assert!(!read(all(connected("needsReconnect"))).makes_computers);
        assert!(!read(all(json!([]))).makes_computers);
    }

    /// New session's line and button, and the Computers tab's, for each way of
    /// having no provider that makes Cloud computers.
    #[test]
    fn why_no_cloud_computer_can_be_made_and_what_helps() {
        let need = |read: &AccountProviders| {
            read.computer_need
                .clone()
                .map(|need| (need.text, need.button, need.provider))
        };
        let none = read(all(json!([])));
        assert_eq!(
            need(&none).unwrap(),
            (
                "Cloud runs in your own account at a cloud provider. Connect one to send this."
                    .into(),
                "Connect a cloud provider".into(),
                None
            )
        );
        // The card above says it already.
        assert!(none.offers_computers && none.add_note.is_none());

        // Only sandboxes: names those that would do, leaving out the one
        // this build can't connect.
        let mut offered = all(json!([{ "id": "cx-2", "provider": "daytona" }]));
        let only = read(offered.clone());
        assert!(only.offers_computers && !only.makes_computers);
        let (text, button, provider) = need(&only).unwrap();
        assert_eq!(
            text,
            "What you have connected runs only sandboxes. Connect Boat to send this."
        );
        assert_eq!(
            (button.as_str(), provider),
            ("Connect a cloud provider", None)
        );
        assert_eq!(
            only.add_note.as_deref(),
            Some(
                "What you have connected runs only sandboxes. Connect Boat to add a Cloud computer."
            )
        );
        assert_eq!(or_list(&["A", "B", "C"]), "A, B or C");
        // Where the edge offers nothing that would, nobody is sent to
        // connect it.
        offered["providers"].as_array_mut().unwrap().truncate(1);
        let stuck = read(offered);
        assert!(!stuck.offers_computers && stuck.computer_need.is_none());
        assert_eq!(
            stuck.add_note.as_deref(),
            Some("New Cloud computers aren’t available for this account yet.")
        );

        let again = read(all(json!([
            { "id": "cx-1", "provider": "boat", "status": "needsReconnect" }
        ])));
        assert_eq!(
            need(&again).unwrap(),
            (
                "Boat no longer lets Halterio in. Reconnect it to send this.".into(),
                "Reconnect Boat".into(),
                Some("boat".into())
            )
        );
        assert!(again.offers_computers && again.add_note.is_none());
        let fine = read(all(
            json!([{ "id": "cx-1", "provider": "boat", "status": "connected" }]),
        ));
        assert!(fine.computer_need.is_none() && fine.add_note.is_none());
    }

    /// Production until a provider is offered, and an edge from before them:
    /// neither shows a thing, and only the old one makes Cloud computers.
    #[test]
    fn none_offered_is_not_an_edge_from_before_providers() {
        let none = read(json!({ "providers": [], "connections": [], "defaults": {} }));
        assert!(!none.available && !none.makes_computers && !none.offers_computers);
        assert!(none.computer_need.is_none() && none.add_note.is_none());
        let old = read_account_providers("{}".into());
        assert!(!old.available && old.makes_computers && old.offers_computers);
        assert!(old.computer_need.is_none());
    }

    /// The edge's words (edge/src/cloud/connections.ts).
    const LEFT: &str = "Halterio still has machines in your Boat account (ada@example.com). Delete them first, or disconnect and keep them there: running ones keep running, and Boat bills you for them.";
    const MAKING: &str = "A machine is being made in your Boat account. Try again in a minute.";

    /// Another account while machines are left in the first, one being made,
    /// and a provider that can't be asked.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_account_that_can_t_be_connected_now_says_why() {
        let (url, _) = edge(|line| match line {
            "PUT /cloud/org_1/providers/boat" => (409, json!({ "error": "machines_left", "message": LEFT, "computers": 1, "sandboxes": 0 }).to_string()),
            "PUT /cloud/org_1/providers/sprites" | "DELETE /cloud/org_1/providers/sprites?forget=1" => (409, json!({ "error": "busy", "message": MAKING }).to_string()),
            "PUT /cloud/org_1/providers/freestyle" => (502, json!({ "error": "upstream", "message": "Couldn’t check that with Freestyle. Try again." }).to_string()),
            "GET /cloud/org_1/providers/flows/f-1" => (200, json!({ "state": "failed", "error": LEFT }).to_string()),
            _ => (200, json!({ "state": "failed", "error": MAKING }).to_string()),
        })
        .await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let put = async |provider: &str| {
            account
                .connect_cloud_provider(provider.into(), "k".into())
                .await
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            put("boat").await,
            "That’s another account, and Halterio still has 1 Cloud computer in the one connected now. Delete them in Halterio on a computer first, or disconnect that one and leave them there."
        );
        assert_eq!(put("sprites").await, MAKING);
        assert_eq!(
            put("freestyle").await,
            "Couldn’t check that with Freestyle. Try again."
        );
        let busy = account
            .disconnect_cloud_provider("sprites".into(), "Fly.io Sprites".into(), true)
            .await
            .unwrap_err();
        assert_eq!(busy.to_string(), MAKING);
        // The same on the way back from the provider's page.
        let step = async |flow: &str| {
            let flow = CloudProviderSignIn {
                flow_id: flow.into(),
                url: String::new(),
                interval_secs: 2,
                expires_at: i64::MAX,
            };
            match account.cloud_provider_sign_in_step(flow).await {
                CloudProviderSignInStep::Failed { message } => message,
                other => panic!("expected it to fail, got {other:?}"),
            }
        };
        assert!(step("f-1").await.starts_with(
            "That’s another account, and Halterio still has machines in the one connected now. Delete them in Halterio on a computer first"
        ));
        assert_eq!(step("f-2").await, MAKING);
    }

    #[test]
    fn a_sign_in_ends_with_a_reason() {
        let refused = |status, code: &str| {
            Err(EdgeFailure::Status {
                status,
                code: code.into(),
                message: Some("This sign-in isn’t yours.".into()),
                body: json!({}),
            })
        };
        let failed = |text: &str| CloudProviderSignInStep::Failed {
            message: text.into(),
        };
        use CloudProviderSignInStep::{Connected, Waiting};
        assert_eq!(step(Ok(json!({ "state": "pending" })), 10, 0), Waiting);
        assert_eq!(step(Ok(json!({ "state": "connected" })), 10, 99), Connected);
        assert_eq!(
            step(
                Ok(json!({ "state": "failed", "error": "Boat didn’t let Halterio in." })),
                10,
                0
            ),
            failed("Boat didn’t let Halterio in.")
        );
        // A question that never arrived, or an edge in trouble, is asked again.
        assert_eq!(
            step(Err(EdgeFailure::Network { timed_out: true }), 10, 0),
            Waiting
        );
        assert_eq!(step(refused(502, "upstream"), 10, 0), Waiting);
        assert_eq!(
            step(refused(403, "not_yours"), 10, 0),
            failed("This sign-in isn’t yours.")
        );
        assert_eq!(
            step(refused(404, "not_found"), 10, 0),
            failed("This sign-in is over. Start again.")
        );
        assert_eq!(
            step(Ok(json!({ "state": "pending" })), 10, 10),
            failed("The sign-in took too long. Try again.")
        );
    }

    #[test]
    fn a_sign_in_page_is_https_outside_the_test_rig() {
        assert!(opens("https://api.halterio.com", "https://boat.dev/oauth"));
        assert!(!opens("https://api.halterio.com", "http://boat.dev/oauth"));
        assert!(!opens("https://api.halterio.com", "halterio://pair?x"));
        assert!(opens(
            "http://127.0.0.1:27940/",
            "http://127.0.0.1:27940/fake-provider/boat"
        ));
        assert!(!opens("http://127.0.0.1:27940", "http://boat.dev"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connecting_picking_and_disconnecting_at_the_edge() {
        let (url, seen) = edge(|line| {
            let one = all(json!([{ "id": "cx-1", "provider": "boat", "account": "ada@example.com", "computers": 1 }]));
            match line {
                "GET /cloud/org_1/providers" => (200, all(json!([])).to_string()),
                "PUT /cloud/org_1/providers/daytona" => (400, json!({ "error": "key_rejected", "message": "Daytona didn’t accept that key." }).to_string()),
                "PUT /cloud/org_1/providers/boat" | "POST /cloud/org_1/providers/default" => (200, one.to_string()),
                "POST /cloud/org_1/providers/boat/connect" => (200, json!({ "flowId": "f-1", "url": "https://boat.dev/oauth", "intervalSecs": 2, "expiresAt": 9_999_999_999_999u64 }).to_string()),
                "GET /cloud/org_1/providers/flows/f-1" => (200, json!({ "state": "connected" }).to_string()),
                "DELETE /cloud/org_1/providers/boat" => (409, json!({ "error": "machines_left", "message": "…", "computers": 1, "sandboxes": 3 }).to_string()),
                "DELETE /cloud/org_1/providers/boat?forget=1" => (200, all(json!([])).to_string()),
                _ => (404, json!({ "error": "not_found" }).to_string()),
            }
        })
        .await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let none = account.cloud_providers().await.unwrap();
        assert!(none.available && none.connections.is_empty());

        // The provider's own word on a key it turned down.
        match account
            .connect_cloud_provider("daytona".into(), "bad".into())
            .await
        {
            Err(LinkError::Refused { code, message }) => {
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("key_rejected", "Daytona didn’t accept that key.")
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        let one = account
            .connect_cloud_provider("boat".into(), " boat_1 ".into())
            .await
            .unwrap();
        assert_eq!(one.connections[0].name, "Boat");

        let flow = account
            .start_cloud_provider_sign_in("boat".into())
            .await
            .unwrap();
        assert_eq!(
            account.cloud_provider_sign_in_step(flow).await,
            CloudProviderSignInStep::Connected
        );
        account
            .set_cloud_machine_place(CloudMachineUse::Computers, "cx-1".into())
            .await
            .unwrap();

        // Machines left: said with how many, and nothing changed.
        match account
            .disconnect_cloud_provider("boat".into(), "Boat".into(), false)
            .await
            .unwrap()
        {
            CloudDisconnect::MachinesLeft { text } => {
                assert!(
                    text.starts_with("Halterio has 1 Cloud computer and 3 sandboxes in your Boat")
                );
            }
            other => panic!("expected machines left, got {other:?}"),
        }
        match account
            .disconnect_cloud_provider("boat".into(), "Boat".into(), true)
            .await
            .unwrap()
        {
            CloudDisconnect::Done { providers } => assert!(providers.connections.is_empty()),
            other => panic!("expected it gone, got {other:?}"),
        }
        assert!(
            account
                .connect_cloud_provider("../vault".into(), "k".into())
                .await
                .is_err()
        );
        assert_eq!(seen.lock().unwrap().len(), 8);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edge_from_before_providers_shows_none() {
        let (url, _) = edge(|_| (404, r#"{"error":"not_found"}"#.into())).await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let old = account.cloud_providers().await.unwrap();
        assert!(!old.available && old.makes_computers);
    }
}
