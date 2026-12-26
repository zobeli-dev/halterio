//! The person's cloud providers (docs/design/cloud-providers.md §1) as every
//! screen reads them: their names and words, whether something stands in the
//! way of a send to Cloud ([`CloudGate`]), and the list itself in
//! [`AppState`]. Connecting one is Settings → Cloud → Cloud provider
//! (`settings/cloud/provider.rs`).

use std::time::{Duration, Instant};

use gpui::{App, Context, SharedString};
use halterio_proto::cloud_chats::FirstComputer;
use halterio_proto::cloud_sandbox::SandboxSize;
use halterio_proto::{
    CloudProviderConnect, CloudProviderConnection, CloudProviderInfo, CloudProviderState,
    CloudProviderStatus, CloudProviderUse, CloudProviders,
};
use halterio_rpc::methods;

use crate::state::AppState;

/// The provider list is read with Cloud's status when the last is older.
const PROVIDERS_MAX_AGE: Duration = Duration::from_secs(60);

// ---- words ----

/// A provider's name; its id with a capital when the edge no longer offers it.
pub fn provider_name(list: Option<&CloudProviders>, id: &str) -> String {
    if let Some(info) = list.and_then(|list| list.provider(id)) {
        return info.name.clone();
    }
    let mut chars = id.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Your cloud provider".into(),
    }
}

/// "Boat’s", "Fly.io Sprites’".
pub fn of_name(name: &str) -> String {
    if name.ends_with('s') {
        format!("{name}’")
    } else {
        format!("{name}’s")
    }
}

/// "Boat", "Boat or Freestyle", "Boat, Freestyle or Railway".
pub fn or_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// Said before connecting: what will be made, and who bills it.
pub fn makes_text(name: &str) -> String {
    format!(
        "Halterio makes machines in your account and stops them when they’re idle. {name} bills you for them."
    )
}

/// Under things that run: whose account they are in, and who bills for them.
pub fn billed_text(name: Option<&str>) -> String {
    match name {
        Some(name) => {
            format!("They run in your {name} account, and {name} bills you for them.")
        }
        None => "They run in your cloud provider account, which bills you for them.".into(),
    }
}

/// "Cloud computers and sandboxes", "Sandboxes only".
pub fn uses_text(info: &CloudProviderInfo) -> &'static str {
    match (
        info.runs(CloudProviderUse::Computers),
        info.runs(CloudProviderUse::Sandboxes),
    ) {
        (true, false) => "Cloud computers only",
        (false, true) => "Sandboxes only",
        _ => "Cloud computers and sandboxes",
    }
}

/// "1 Cloud computer and 2 sandboxes"; `None` for nothing.
pub fn machines_text(computers: u32, sandboxes: u32) -> Option<String> {
    let computers = (computers > 0).then(|| match computers {
        1 => "1 Cloud computer".to_string(),
        n => format!("{n} Cloud computers"),
    });
    let sandboxes = (sandboxes > 0).then(|| match sandboxes {
        1 => "1 sandbox".to_string(),
        n => format!("{n} sandboxes"),
    });
    match (computers, sandboxes) {
        (Some(computers), Some(sandboxes)) => Some(format!("{computers} and {sandboxes}")),
        (one, other) => one.or(other),
    }
}

/// How a connection was made, in words: what the provider stopped accepting,
/// and what disconnecting deletes.
pub fn credential_text(kind: CloudProviderConnect) -> &'static str {
    match kind {
        CloudProviderConnect::Key => "API key",
        _ => "sign-in",
    }
}

/// What a connection's row says is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionProblem {
    pub text: String,
    /// Connecting again helps; else the provider's own billing page does.
    pub reconnect: bool,
}

pub fn connection_problem(
    connection: &CloudProviderConnection,
    name: &str,
) -> Option<ConnectionProblem> {
    let problem = connection.problem.clone();
    match connection.status {
        CloudProviderStatus::NeedsReconnect => Some(ConnectionProblem {
            text: problem.unwrap_or_else(|| {
                format!(
                    "{name} no longer accepts this {}. Reconnect to start what’s in it.",
                    credential_text(connection.kind)
                )
            }),
            reconnect: true,
        }),
        CloudProviderStatus::Connected => problem.map(|text| ConnectionProblem {
            text,
            reconnect: false,
        }),
    }
}

/// The connections that can do this, in the order they were connected.
pub fn connections_for(
    list: &CloudProviders,
    what: CloudProviderUse,
) -> Vec<&CloudProviderConnection> {
    list.connections
        .iter()
        .filter(|c| list.provider(&c.provider).is_some_and(|p| p.runs(what)))
        .collect()
}

/// The connection new ones go to: the default, else the first that can.
pub fn connection_for(
    list: &CloudProviders,
    what: CloudProviderUse,
) -> Option<&CloudProviderConnection> {
    list.default_for(what)
        .or_else(|| connections_for(list, what).into_iter().next())
}

/// "4 cores, 8 GB, $0.036 an hour".
pub fn size_and_price(size: &SandboxSize) -> String {
    match &size.price {
        Some(price) => format!("{}, {price}", size.label()),
        None => size.label(),
    }
}

// ---- the gate ----

/// What a send to Cloud needs from the person first. The message stays in
/// the composer until it's settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudGate {
    /// Nothing is connected and the edge offers nothing to connect: Cloud
    /// isn't there for this account, and nobody is sent to Settings.
    Unavailable,
    /// No connected provider can run a Cloud computer.
    Connect,
    /// The one its machine is at no longer accepts Halterio.
    Reconnect { name: Option<String> },
    /// It makes the person's first Cloud computer: said once, with whose
    /// account it goes in and what it is. `name` is `None` while the
    /// provider isn't known.
    FirstComputer {
        name: Option<String>,
        size: Option<String>,
        /// The person set idle Cloud computers never to stop.
        never_stops: bool,
        /// Many machines run already, in the edge's words. It holds nothing
        /// up.
        warning: Option<String>,
    },
}

/// The person agreed to make their first Cloud computer: at the provider new
/// ones went to when they did. It stands only while that is still so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstComputerAgreement {
    connection: Option<String>,
    provider: Option<String>,
}

/// "a Cloud computer … in your Boat account (4 cores, 8 GB)", and who bills
/// for it.
pub fn first_computer_words(name: Option<&str>, size: Option<&str>) -> (String, String) {
    let size = size.map(|size| format!(" ({size})")).unwrap_or_default();
    match name {
        Some(name) => (format!("in your {name} account{size}"), name.to_string()),
        None => (
            format!("in your cloud provider account{size}"),
            "your provider".to_string(),
        ),
    }
}

impl CloudGate {
    /// The notice's label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Unavailable => crate::cloud::CLOUD_LABEL,
            Self::Connect | Self::Reconnect { .. } => "Cloud provider",
            Self::FirstComputer { .. } => "Cloud computer",
        }
    }

    pub fn message(&self) -> SharedString {
        match self {
            Self::Unavailable => halterio_proto::CLOUD_NOT_OFFERED.into(),
            Self::Connect => {
                "Cloud runs in your own account at a cloud provider. Connect one to send this."
                    .into()
            }
            Self::Reconnect { name } => format!(
                "This Cloud computer can’t start until you reconnect {}.",
                name.as_deref().unwrap_or("your cloud provider")
            )
            .into(),
            Self::FirstComputer {
                name,
                size,
                never_stops,
                warning,
            } => {
                let stops = if *never_stops {
                    "It runs until you stop it"
                } else {
                    "It stops when it’s idle"
                };
                let (place, biller) = first_computer_words(name.as_deref(), size.as_deref());
                let warning = warning
                    .as_deref()
                    .map(|warning| format!(" {warning}"))
                    .unwrap_or_default();
                format!(
                    "Sending this makes a Cloud computer {place}. {stops}, and {biller} bills you for it.{warning}"
                )
                .into()
            }
        }
    }

    /// The button that leads on, where anything does.
    pub fn action(&self) -> Option<SharedString> {
        Some(match self {
            Self::Unavailable => return None,
            Self::Connect => "Connect a cloud provider".into(),
            Self::Reconnect { name: Some(name) } => format!("Reconnect {name}").into(),
            Self::Reconnect { name: None } => "Reconnect".into(),
            Self::FirstComputer { .. } => "Make it and send".into(),
        })
    }

    /// Run on's short hint for a Cloud row it holds; `None` where the row's
    /// own says enough.
    pub fn hint(&self) -> Option<String> {
        match self {
            Self::Unavailable => Some("Not available yet".into()),
            Self::Connect => Some(halterio_proto::CONNECT_CLOUD_PROVIDER_HINT.into()),
            Self::Reconnect { .. } => self.action().map(|action| action.to_string()),
            Self::FirstComputer { .. } => None,
        }
    }
}

/// Settings → Cloud in the window in front, where a provider is connected.
pub fn open_cloud_settings(cx: &mut App) {
    let Some(handle) = cx.active_window() else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        if let Some(Some(shell)) = window.root::<crate::shell::Shell>() {
            shell.update(cx, |shell, cx| {
                shell.open_settings(crate::shell::SettingsSection::Cloud, cx)
            });
        }
    });
}

impl AppState {
    /// Whether the edge has Cloud for this account at all: Settings → Cloud
    /// then shows, also with nothing connected yet but something to connect.
    /// An edge from before cloud providers, or one that offers none, has it
    /// only where it offers Cloud itself (machines from before).
    pub fn cloud_settings_offered(&self) -> bool {
        self.signed_in()
            && self.cloud_status.as_ref().is_some_and(|status| {
                status.available || (status.provider.is_some() && self.cloud_providers().is_some())
            })
    }

    /// The person's provider accounts, once read from an edge that has any
    /// to connect or connected. `None` shows nothing about providers.
    pub fn cloud_providers(&self) -> Option<&CloudProviders> {
        self.cloud_providers.as_ref().filter(|list| list.available)
    }

    /// Nothing is connected and there is nothing to connect
    /// (docs/design/cloud-providers.md §1): nobody is invited to. Only the
    /// list itself says so; until it is read the answer is no.
    pub fn cloud_unoffered(&self) -> bool {
        self.cloud_status
            .as_ref()
            .is_some_and(|status| status.provider.is_some())
            && self
                .cloud_providers
                .as_ref()
                .is_some_and(|list| !list.available)
    }

    /// The person has a provider to connect, or one to connect again.
    pub fn cloud_provider_can_be_connected(&self) -> bool {
        self.cloud_providers().is_some()
            || self
                .cloud_status
                .as_ref()
                .and_then(|status| status.provider)
                == Some(CloudProviderState::NeedsReconnect)
    }

    pub fn cloud_provider_name(&self, id: &str) -> String {
        provider_name(self.cloud_providers(), id)
    }

    /// The Cloud computer behind `id` (its engine's device id, or its own).
    pub fn listed_cloud_computer(&self, id: &str) -> Option<&halterio_proto::CloudComputer> {
        self.cloud_computer_list
            .iter()
            .find(|c| c.id == id || c.device_id.as_deref() == Some(id))
    }

    /// What a new Cloud chat on `computer` (`None`: whichever there is) needs
    /// from the person first. An edge that says nothing about providers asks
    /// for nothing.
    pub fn cloud_gate(&self, computer: Option<&str>) -> Option<CloudGate> {
        if !self.signed_in() {
            return None;
        }
        let known = self
            .cloud_status
            .as_ref()
            .and_then(|status| status.provider)?;
        if let Some(id) = computer {
            // One that is up needs nothing of its provider.
            if self.cloud_computer_awake(id) {
                return None;
            }
            if let Some(computer) = self.listed_cloud_computer(id) {
                return self.reconnect_gate(computer, known);
            }
        }
        if self.has_cloud_computers() {
            return None;
        }
        // Only once the list says there is none: an empty one may just not
        // have arrived.
        let first = self.cloud_computers_loaded && !self.first_computer_agreed();
        let Some(list) = self.cloud_providers() else {
            return match known {
                CloudProviderState::None if self.cloud_unoffered() => Some(CloudGate::Unavailable),
                // Whether there is one to connect isn't known yet: nobody is
                // invited to on a guess. The engine answers a send.
                CloudProviderState::None => None,
                CloudProviderState::NeedsReconnect => Some(CloudGate::Reconnect { name: None }),
                CloudProviderState::Connected => first.then(|| CloudGate::FirstComputer {
                    name: None,
                    size: None,
                    never_stops: self.cloud_computers_never_stop(),
                    warning: self.cloud_warning().map(str::to_owned),
                }),
            };
        };
        let Some(connection) = connection_for(list, CloudProviderUse::Computers) else {
            return Some(if list.offers(CloudProviderUse::Computers) {
                CloudGate::Connect
            } else {
                CloudGate::Unavailable
            });
        };
        let name = provider_name(Some(list), &connection.provider);
        if connection.status == CloudProviderStatus::NeedsReconnect {
            return Some(CloudGate::Reconnect { name: Some(name) });
        }
        first.then(|| {
            // What the edge makes when no size is named.
            let size = connection
                .machines
                .iter()
                .find(|size| size.id == "default")
                .or(connection.machines.first());
            CloudGate::FirstComputer {
                name: Some(name),
                size: size.map(size_and_price),
                never_stops: self.cloud_computers_never_stop(),
                warning: self.cloud_warning().map(str::to_owned),
            }
        })
    }

    /// `computer` can't start: the connection it was made on is gone or no
    /// longer accepted. One made on Halterio's own account, before cloud
    /// providers, has none and needs none: it starts whatever is connected.
    fn reconnect_gate(
        &self,
        computer: &halterio_proto::CloudComputer,
        known: CloudProviderState,
    ) -> Option<CloudGate> {
        let connection = computer.connection_id.as_deref()?;
        let lost = match self.cloud_providers() {
            Some(list) => list
                .connections
                .iter()
                .find(|c| c.id == connection)
                .is_none_or(|c| c.status == CloudProviderStatus::NeedsReconnect),
            None => known != CloudProviderState::Connected,
        };
        lost.then(|| {
            if self.cloud_unoffered() {
                return CloudGate::Unavailable;
            }
            CloudGate::Reconnect {
                name: computer
                    .provider
                    .as_deref()
                    .map(|provider| self.cloud_provider_name(provider)),
            }
        })
    }

    /// Why a chat already on Cloud can't be sent to: its computer isn't up,
    /// and its provider won't start it. A chat with a machine of its own is
    /// from before cloud providers, on Halterio's own account: what is
    /// connected says nothing about it, so the edge answers.
    pub fn cloud_gate_for_chat(&self, chat_id: &str) -> Option<CloudGate> {
        let chat = self.chats.iter().find(|c| c.id == chat_id)?;
        self.listed_cloud_computer(&chat.device_id)?;
        self.cloud_gate(Some(&chat.device_id))
    }

    /// The connection a new Cloud computer goes to now: (id, provider).
    fn new_computers_at(&self) -> (Option<String>, Option<String>) {
        self.cloud_providers()
            .and_then(|list| connection_for(list, CloudProviderUse::Computers))
            .map(|c| (c.id.clone(), c.provider.clone()))
            .unzip()
    }

    fn first_computer_agreed(&self) -> bool {
        self.cloud_first_agreement
            .as_ref()
            .is_some_and(|agreed| agreed.connection == self.new_computers_at().0)
    }

    /// The person read what their first Cloud computer is and where it goes
    /// ([`CloudGate::FirstComputer`]), and said yes: for the send that
    /// follows, not for good.
    pub fn agree_first_computer(&mut self) {
        let (connection, provider) = self.new_computers_at();
        self.cloud_first_agreement = Some(FirstComputerAgreement {
            connection,
            provider,
        });
    }

    /// What a Cloud send says about making the first Cloud computer
    /// ([`FIRST_COMPUTER_PARAM`](halterio_proto::cloud_chats::FIRST_COMPUTER_PARAM)):
    /// `None` unless the person agreed. An edge from before cloud providers
    /// makes it on Halterio's account, which bills nobody: nothing to ask.
    pub fn first_computer_agreement(&self) -> Option<FirstComputer> {
        if self
            .cloud_status
            .as_ref()
            .is_some_and(|status| status.provider.is_none())
        {
            return Some(FirstComputer::default());
        }
        let agreed = self.cloud_first_agreement.as_ref()?;
        self.first_computer_agreed().then(|| FirstComputer {
            provider: agreed.provider.clone(),
        })
    }

    /// The engine found no Cloud computer where this window thought there
    /// was one, or hadn't read the list
    /// ([`needs_first_computer`](halterio_proto::cloud_chats::needs_first_computer)):
    /// the person is asked now. Returns whether there is a question to ask.
    pub fn first_cloud_computer_needed(&mut self, cx: &mut Context<Self>) -> bool {
        self.cloud_first_agreement = None;
        self.set_cloud_computers(&halterio_proto::CloudComputers {
            available: true,
            ..Default::default()
        });
        self.cloud_providers_read_at = None;
        self.refresh_cloud_providers_if_stale(cx);
        cx.notify();
        self.cloud_gate(None).is_some()
    }

    /// Whether Cloud can take new work without asking anything first but the
    /// first computer: what a default may lean on.
    pub fn cloud_ready(&self) -> bool {
        if !self.cloud_enabled() {
            return false;
        }
        match self.cloud_gate(self.default_cloud_computer(None).as_deref()) {
            Some(CloudGate::FirstComputer { .. }) => true,
            Some(_) => false,
            // Nothing connected, no computer and no list yet: not a default.
            None => {
                self.has_cloud_computers()
                    || self.cloud_status.as_ref().and_then(|s| s.provider)
                        != Some(CloudProviderState::None)
            }
        }
    }

    /// Cloud isn't set up for want of a provider, and one that runs Cloud
    /// computers can be connected: a project on GitHub still offers it.
    pub fn cloud_waits_for_provider(&self) -> bool {
        !self.cloud_enabled() && self.cloud_gate(None) == Some(CloudGate::Connect)
    }

    /// The billing page to open for "your cloud provider said no": the
    /// connection that has a problem, else the one new computers go to.
    pub fn cloud_billing_url(&self) -> Option<(String, String)> {
        let list = self.cloud_providers()?;
        let connection = list
            .connections
            .iter()
            .find(|c| c.problem.is_some())
            .or_else(|| connection_for(list, CloudProviderUse::Computers))?;
        let info = list.provider(&connection.provider)?;
        Some((info.name.clone(), info.billing_url.clone()?))
    }

    pub fn set_cloud_providers(&mut self, list: CloudProviders, cx: &mut Context<Self>) {
        self.cloud_providers_read_at = Some(Instant::now());
        if self.cloud_providers.as_ref() != Some(&list) {
            self.cloud_providers = Some(list);
            // Agreed to for another account: asked again.
            if !self.first_computer_agreed() {
                self.cloud_first_agreement = None;
            }
            cx.notify();
        }
    }

    /// Re-read the provider accounts when the last read is old (or never
    /// was). Only asked of an edge that has them.
    pub fn refresh_cloud_providers_if_stale(&mut self, cx: &mut Context<Self>) {
        if self
            .cloud_status
            .as_ref()
            .is_none_or(|status| status.provider.is_none())
            || self
                .cloud_providers_read_at
                .is_some_and(|at| at.elapsed() < PROVIDERS_MAX_AGE)
        {
            return;
        }
        let Some(engine) = self.engine().cloned() else {
            return;
        };
        self.cloud_providers_read_at = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            let list = engine
                .client()
                .call_as::<CloudProviders>(methods::CLOUD_PROVIDERS, serde_json::json!({}))
                .await;
            this.update(cx, |state, cx| match list {
                Ok(list) => state.set_cloud_providers(list, cx),
                // Asked again with the next status, not only once it is old.
                Err(error) => {
                    tracing::debug!(%error, "cloud provider list read failed");
                    state.cloud_providers_read_at = None;
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    fn info(id: &str, name: &str, uses: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": name, "uses": uses, "connect": ["key"],
            "about": "", "billingUrl": format!("https://{id}.example/billing"),
        })
    }

    fn providers(connections: serde_json::Value) -> CloudProviders {
        serde_json::from_value(serde_json::json!({
            "providers": [
                info("boat", "Boat", &["computers", "sandboxes"]),
                info("railway", "Railway", &["sandboxes"]),
            ],
            "connections": connections,
            "available": true,
        }))
        .unwrap()
    }

    fn boat(status: &str) -> serde_json::Value {
        serde_json::json!({
            "id": "cx-1", "provider": "boat", "kind": "browser", "status": status,
            "machines": [
                {"id": "small", "vcpu": 2, "memoryGb": 4, "rate": 1},
                {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1, "price": "$0.036 an hour"},
            ],
        })
    }

    /// Signed in, the edge says `provider`, and the lists are read.
    fn signed_in(provider: Option<CloudProviderState>, connections: serde_json::Value) -> AppState {
        let mut state = AppState::new();
        state.auth = Some(
            serde_json::from_value(serde_json::json!({
                "state": "signedIn",
                "user": {"id": "u1", "email": "ada@example.com"},
                "organizationId": "org",
            }))
            .unwrap(),
        );
        state.cloud_status = Some(halterio_proto::CloudStatus {
            available: provider != Some(CloudProviderState::None),
            provider,
            ..Default::default()
        });
        state.cloud_providers = Some(providers(connections));
        state.cloud_computers_loaded = true;
        state
    }

    #[test]
    fn a_send_with_nothing_connected_asks_to_connect() {
        let state = signed_in(Some(CloudProviderState::None), serde_json::json!([]));
        assert_eq!(state.cloud_gate(None), Some(CloudGate::Connect));
        assert!(state.cloud_waits_for_provider());
        assert!(state.cloud_settings_offered() && !state.cloud_offered());
        // Before the list arrives nobody knows there is one to connect.
        let mut state = state;
        state.cloud_providers = None;
        assert_eq!(state.cloud_gate(None), None);
        assert!(!state.cloud_waits_for_provider() && !state.cloud_ready());
        assert!(!state.cloud_settings_offered() && !state.cloud_unoffered());
        // Railway runs no Cloud computers: connecting it answers nothing.
        let state = signed_in(
            Some(CloudProviderState::Connected),
            serde_json::json!([{"id": "cx-2", "provider": "railway"}]),
        );
        assert_eq!(state.cloud_gate(None), Some(CloudGate::Connect));
        // Nor is there one to connect that would.
        let mut state = state;
        let list = state.cloud_providers.as_mut().unwrap();
        list.providers.retain(|p| p.id == "railway");
        assert_eq!(state.cloud_gate(None), Some(CloudGate::Unavailable));
        assert!(!state.cloud_waits_for_provider());
    }

    /// The edge offers no provider and none is connected: nothing invites
    /// anyone to connect one.
    #[test]
    fn no_provider_to_connect_invites_nobody() {
        let mut state = signed_in(Some(CloudProviderState::None), serde_json::json!([]));
        state.cloud_providers = Some(CloudProviders::default().from_edge());
        assert!(state.cloud_unoffered());
        assert!(!state.cloud_settings_offered() && !state.cloud_provider_can_be_connected());
        assert!(!state.cloud_waits_for_provider() && !state.cloud_ready());
        let gate = state.cloud_gate(None).unwrap();
        assert_eq!(gate, CloudGate::Unavailable);
        assert_eq!(gate.action(), None);
        assert_eq!(
            gate.message().as_ref(),
            "Cloud isn’t available for this account yet."
        );
        // Signed out there is nothing to say.
        state.auth = None;
        assert_eq!(state.cloud_gate(None), None);
    }

    #[test]
    fn an_older_edge_blocks_nothing() {
        let mut state = signed_in(None, serde_json::json!([]));
        assert_eq!(state.cloud_gate(None), None);
        // It bills nobody for the first computer: nothing to agree to.
        assert_eq!(
            state.first_computer_agreement(),
            Some(FirstComputer::default())
        );
        assert!(!state.cloud_waits_for_provider());
        state.cloud_status.as_mut().unwrap().available = false;
        assert!(!state.cloud_settings_offered());
    }

    #[test]
    fn the_first_computer_is_confirmed_once_with_its_account_and_size() {
        let mut state = signed_in(
            Some(CloudProviderState::Connected),
            serde_json::json!([boat("connected")]),
        );
        let gate = state.cloud_gate(None).unwrap();
        assert_eq!(
            gate.message().as_ref(),
            "Sending this makes a Cloud computer in your Boat account (4 cores, 8 GB, $0.036 an hour). It stops when it’s idle, and Boat bills you for it."
        );
        assert_eq!(gate.hint(), None);
        // Many run already: said beside it, and the button is the same. One
        // that never stops by itself isn't said to.
        let many = "9 machines are running in your Boat account. Boat bills you for each one.";
        state.cloud_use = Some(halterio_proto::CloudUse {
            computer_idle_minutes: None,
            warning: Some(many.into()),
            ..Default::default()
        });
        let warned = state.cloud_gate(None).unwrap();
        assert_eq!(
            warned.message().as_ref(),
            format!(
                "Sending this makes a Cloud computer in your Boat account (4 cores, 8 GB, $0.036 an hour). It runs until you stop it, and Boat bills you for it. {many}"
            )
        );
        assert_eq!(warned.action(), gate.action());
        state.cloud_use = None;
        // Not known to be the first yet: nothing to confirm.
        state.cloud_computers_loaded = false;
        assert_eq!(state.cloud_gate(None), None);
        state.cloud_computers_loaded = true;
        assert_eq!(state.first_computer_agreement(), None);
        state.agree_first_computer();
        assert_eq!(state.cloud_gate(None), None);
        assert_eq!(
            state.first_computer_agreement(),
            Some(FirstComputer {
                provider: Some("boat".into())
            })
        );
    }

    fn sprites() -> serde_json::Value {
        serde_json::json!({
            "id": "cx-3", "provider": "sprites", "kind": "key", "status": "connected",
        })
    }

    /// Agreeing covers the first computer, at the provider the notice named:
    /// not another one, and not the next first after it is there.
    #[gpui::test]
    fn agreeing_doesnt_outlive_what_was_agreed_to(cx: &mut gpui::TestAppContext) {
        let list = |connections: serde_json::Value, default: &str| {
            let mut list = providers(connections);
            list.providers.push(
                serde_json::from_value(info(
                    "sprites",
                    "Fly.io Sprites",
                    &["computers", "sandboxes"],
                ))
                .unwrap(),
            );
            list.defaults.computers = Some(default.into());
            list
        };
        let first = |state: &AppState| {
            matches!(
                state.cloud_gate(None),
                Some(CloudGate::FirstComputer { .. })
            )
        };
        let state = cx.new(|_| {
            signed_in(
                Some(CloudProviderState::Connected),
                serde_json::json!([boat("connected")]),
            )
        });
        state.update(cx, |state, cx| {
            let both = || serde_json::json!([boat("connected"), sprites()]);
            state.set_cloud_providers(list(both(), "cx-1"), cx);
            state.agree_first_computer();
            assert!(!first(state));
            // New ones go elsewhere now, and back again.
            state.set_cloud_providers(list(both(), "cx-3"), cx);
            assert!(first(state));
            assert_eq!(state.first_computer_agreement(), None);
            state.set_cloud_providers(list(both(), "cx-1"), cx);
            assert!(first(state), "asked again, not remembered");

            // It is there, then deleted: the next is a first again.
            state.agree_first_computer();
            state.set_cloud_computers(&halterio_proto::CloudComputers {
                computers: vec![halterio_proto::CloudComputer {
                    id: "cc-1".into(),
                    state: "ready".into(),
                    ..Default::default()
                }],
                available: true,
                ..Default::default()
            });
            state.set_cloud_computers(&halterio_proto::CloudComputers::default());
            assert!(first(state));

            // Another account agreed to nothing, and knows nothing of this
            // one's Cloud.
            state.agree_first_computer();
            state.apply_auth(halterio_proto::AuthState::SignedOut);
            assert_eq!(state.cloud_first_agreement, None);
            assert!(state.cloud_status.is_none() && state.cloud_providers.is_none());
        });
    }

    /// The window's list was wrong: the engine made nothing and the person
    /// is asked, by the provider's name or without it.
    #[gpui::test]
    fn a_send_that_found_no_computer_asks(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| {
            let mut state = signed_in(
                Some(CloudProviderState::Connected),
                serde_json::json!([boat("connected")]),
            );
            state.set_cloud_computers(&halterio_proto::CloudComputers {
                computers: vec![halterio_proto::CloudComputer {
                    id: "cc-deleted".into(),
                    state: "stopped".into(),
                    ..Default::default()
                }],
                available: true,
                ..Default::default()
            });
            state
        });
        state.update(cx, |state, cx| {
            assert_eq!(state.cloud_gate(None), None);
            assert!(state.first_cloud_computer_needed(cx));
            assert!(matches!(
                state.cloud_gate(Some("cc-deleted")),
                Some(CloudGate::FirstComputer { name: Some(_), .. })
            ));
            state.cloud_providers = None;
            let gate = state.cloud_gate(None).unwrap();
            assert_eq!(
                gate.message().as_ref(),
                "Sending this makes a Cloud computer in your cloud provider account. It stops when it’s idle, and your provider bills you for it."
            );
            state.agree_first_computer();
            assert_eq!(
                state.first_computer_agreement(),
                Some(FirstComputer::default())
            );
        });
    }

    #[test]
    fn a_stopped_computer_waits_for_its_own_provider() {
        let mut state = signed_in(
            Some(CloudProviderState::NeedsReconnect),
            serde_json::json!([boat("needsReconnect")]),
        );
        // As the edge writes them (`computerView`): every one names its
        // provider, and one made on Halterio's own account has no connection
        // of the person's.
        let computer = |id: &str, at: serde_json::Value| {
            let mut computer = serde_json::json!({
                "id": id, "name": id, "state": "stopped", "machine": "default",
                "createdAt": 1766400000000i64, "stoppedAt": 1766400000000i64,
            });
            computer
                .as_object_mut()
                .unwrap()
                .extend(at.as_object().unwrap().clone());
            computer
        };
        state.set_cloud_computers(
            &serde_json::from_value(serde_json::json!({
                "computers": [
                    computer("cc-boat", serde_json::json!({"provider": "boat", "connectionId": "cx-1"})),
                    computer("cc-gone", serde_json::json!({"provider": "sprites", "connectionId": "cx-0"})),
                    computer("cc-old", serde_json::json!({"provider": "boat"})),
                ],
                "available": true,
            }))
            .unwrap(),
        );
        assert_eq!(
            state
                .cloud_gate(Some("cc-boat"))
                .and_then(|g| g.hint())
                .as_deref(),
            Some("Reconnect Boat")
        );
        assert_eq!(
            state
                .cloud_gate(Some("cc-gone"))
                .and_then(|g| g.hint())
                .as_deref(),
            Some("Reconnect Sprites")
        );
        assert_eq!(state.cloud_gate(Some("cc-old")), None);
        // Nothing connected at all: Halterio's own still starts.
        state.cloud_status.as_mut().unwrap().provider = Some(CloudProviderState::None);
        state.cloud_providers = Some(providers(serde_json::json!([])));
        assert_eq!(state.cloud_gate(Some("cc-old")), None);
        assert!(state.cloud_gate(Some("cc-boat")).is_some());
    }

    /// Someone whose only computer is on Halterio's own account and who
    /// connected nothing keeps using Cloud as before.
    #[test]
    fn an_inherited_computer_needs_no_provider() {
        let mut state = signed_in(Some(CloudProviderState::None), serde_json::json!([]));
        let status = state.cloud_status.as_mut().unwrap();
        status.available = true;
        status.state = halterio_proto::CloudState::Ready;
        status.device_id = Some("cloud-1".into());
        state.set_cloud_computers(
            &serde_json::from_value(serde_json::json!({
                "computers": [{"id": "cc-old", "name": "Cloud computer", "state": "stopped",
                    "machine": "default", "createdAt": 1, "deviceId": "dev-old", "provider": "boat"}],
                "available": true,
            }))
            .unwrap(),
        );
        assert!(state.cloud_ready());
        // Also where the edge offers no provider (production): Cloud stays,
        // and so does its page.
        state.cloud_providers = Some(CloudProviders::default().from_edge());
        assert!(state.cloud_ready() && state.cloud_settings_offered());
        assert_eq!(state.cloud_gate(Some("cc-old")), None);
        state.chats = serde_json::from_value(serde_json::json!([
            {"id": "on-old", "title": "A", "deviceId": "dev-old", "createdAt": "2026-11-11T00:00:00Z", "archived": false},
            {"id": "own-machine", "title": "B", "deviceId": "cloud-s1", "createdAt": "2026-11-11T00:00:00Z", "archived": false},
        ]))
        .unwrap();
        state.cloud_sessions = Some(
            serde_json::from_value(serde_json::json!({
                "sessions": [{"chatId": "own-machine", "deviceId": "cloud-s1", "spaceId": "sp",
                    "state": "sleeping", "createdAt": 1}],
                "available": true,
            }))
            .unwrap(),
        );
        assert_eq!(state.cloud_gate_for_chat("on-old"), None);
        assert_eq!(state.cloud_gate_for_chat("own-machine"), None);
    }

    #[test]
    fn the_words_fit_the_provider() {
        assert_eq!(of_name("Boat"), "Boat’s");
        assert_eq!(of_name("Fly.io Sprites"), "Fly.io Sprites’");
        let names = ["Boat", "Freestyle", "Fly.io Sprites"].map(String::from);
        assert_eq!(or_list(&names[..1]), "Boat");
        assert_eq!(or_list(&names), "Boat, Freestyle or Fly.io Sprites");
        assert_eq!(
            machines_text(1, 2).as_deref(),
            Some("1 Cloud computer and 2 sandboxes")
        );
        assert_eq!(machines_text(0, 1).as_deref(), Some("1 sandbox"));
        assert_eq!(machines_text(0, 0), None);
        let mut connection: CloudProviderConnection =
            serde_json::from_value(boat("needsReconnect")).unwrap();
        let problem = connection_problem(&connection, "Boat").unwrap();
        assert!(problem.reconnect && problem.text.contains("this sign-in"));
        connection.status = CloudProviderStatus::Connected;
        assert_eq!(connection_problem(&connection, "Boat"), None);
        connection.problem = Some("Boat: your trial ended.".into());
        assert!(!connection_problem(&connection, "Boat").unwrap().reconnect);
    }

    #[test]
    fn the_new_ones_go_to_the_default_that_is_still_connected() {
        let mut list = providers(serde_json::json!([
            {"id": "cx-2", "provider": "railway"},
            boat("connected"),
        ]));
        let at = |list: &CloudProviders, what| connection_for(list, what).map(|c| c.id.clone());
        assert_eq!(
            at(&list, CloudProviderUse::Computers).as_deref(),
            Some("cx-1")
        );
        assert_eq!(
            at(&list, CloudProviderUse::Sandboxes).as_deref(),
            Some("cx-2")
        );
        list.defaults.sandboxes = Some("cx-1".into());
        assert_eq!(
            at(&list, CloudProviderUse::Sandboxes).as_deref(),
            Some("cx-1")
        );
        list.defaults.sandboxes = Some("cx-gone".into());
        assert_eq!(
            at(&list, CloudProviderUse::Sandboxes).as_deref(),
            Some("cx-2")
        );
    }
}
