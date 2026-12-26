//! The person's own cloud provider accounts (docs/design/cloud-providers.md):
//! where their Cloud computers and sandboxes run, and who bills them. The
//! edge keeps the connections and is the only one that ever uses a
//! credential; these types mirror `/cloud/{org}/providers` (§6 there).
//!
//! Provider ids are plain strings (`boat`, `sprites`, …): the edge decides
//! which ones a deployment offers, so a new one needs no new app.

use serde::{Deserialize, Serialize};

use crate::cloud_sandbox::SandboxSize;

/// What a provider can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudProviderUse {
    Computers,
    Sandboxes,
    /// One this build doesn't know.
    #[serde(other)]
    Unknown,
}

/// How a provider is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudProviderConnect {
    /// Sign in on the provider's page (`CloudProviderConnectStart`).
    Browser,
    /// Paste an API key (`CloudProviderPutKey`).
    Key,
    /// One this build doesn't know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A provider the edge offers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub uses: Vec<CloudProviderUse>,
    #[serde(default)]
    pub connect: Vec<CloudProviderConnect>,
    /// One line on what it is.
    #[serde(default)]
    pub about: String,
    /// "From $20 a month at Boat."
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_note: Option<String>,
    /// Where a key is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_url: Option<String>,
    /// What the key has to allow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_placeholder: Option<String>,
    /// The provider's own billing page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_url: Option<String>,
    /// Where the person signs in to agents there, for the Cloud computers
    /// that start with those ([`crate::CloudUse::provider_sign_ins`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_url: Option<String>,
    /// What to mind there: one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_hint: Option<String>,
}

impl CloudProviderInfo {
    pub fn runs(&self, what: CloudProviderUse) -> bool {
        self.uses.contains(&what)
    }

    pub fn connects_by(&self, how: CloudProviderConnect) -> bool {
        self.connect.contains(&how)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudProviderStatus {
    #[default]
    Connected,
    /// The provider no longer accepts the credential: sign in or paste a key
    /// again. Machines in the account can't start until then.
    #[serde(other)]
    NeedsReconnect,
}

/// The person's account at a provider, as Halterio holds it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderConnection {
    /// `cx-…`. A different account of the same provider gets another one.
    pub id: String,
    /// [`CloudProviderInfo::id`].
    pub provider: String,
    /// The account's name at the provider: an email, a workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// How it was connected.
    #[serde(default)]
    pub kind: CloudProviderConnect,
    #[serde(default)]
    pub status: CloudProviderStatus,
    /// Unix ms.
    #[serde(default)]
    pub connected_at: i64,
    /// Why it can't start machines now, for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Cloud computers and sandboxes Halterio has in it. Disconnecting is
    /// refused while there are any, unless they are forgotten.
    #[serde(default)]
    pub computers: u32,
    #[serde(default)]
    pub sandboxes: u32,
    /// The sizes it offers, smallest first.
    #[serde(default)]
    pub machines: Vec<SandboxSize>,
}

/// The connection new machines are made on, per use.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computers: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxes: Option<String>,
}

/// `CloudProviders` reply, and what every change to a connection answers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviders {
    #[serde(default)]
    pub providers: Vec<CloudProviderInfo>,
    #[serde(default)]
    pub connections: Vec<CloudProviderConnection>,
    #[serde(default)]
    pub defaults: CloudProviderDefaults,
    /// There is something to connect, or something connected. False: the
    /// apps show nothing about providers. The edge offers none (or is from
    /// before them), or it can't be asked (signed out, local profile). The
    /// engine's word ([`Self::from_edge`]), not the edge's.
    #[serde(default)]
    pub available: bool,
}

impl CloudProviders {
    /// The edge's answer, with [`Self::available`] filled in.
    pub fn from_edge(self) -> Self {
        Self {
            available: !self.providers.is_empty() || !self.connections.is_empty(),
            ..self
        }
    }

    /// Whether a provider that runs this can be connected.
    pub fn offers(&self, what: CloudProviderUse) -> bool {
        self.providers.iter().any(|p| p.runs(what))
    }

    pub fn provider(&self, id: &str) -> Option<&CloudProviderInfo> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// The connection to `provider`, if it is connected.
    pub fn connection(&self, provider: &str) -> Option<&CloudProviderConnection> {
        self.connections.iter().find(|c| c.provider == provider)
    }

    /// The connection new machines of this kind are made on.
    pub fn default_for(&self, what: CloudProviderUse) -> Option<&CloudProviderConnection> {
        let id = match what {
            CloudProviderUse::Computers => self.defaults.computers.as_deref(),
            CloudProviderUse::Sandboxes => self.defaults.sandboxes.as_deref(),
            CloudProviderUse::Unknown => None,
        }?;
        self.connections.iter().find(|c| c.id == id)
    }
}

/// `CloudProviderConnectStart` reply: open `url` in the browser, then call
/// `CloudProviderConnectPoll {flowId}` every `interval_secs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderFlow {
    pub flow_id: String,
    pub url: String,
    pub interval_secs: u64,
    /// Unix ms.
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudProviderFlowState {
    /// Keep polling.
    Pending,
    Connected,
    /// Denied, expired or refused; start again.
    Failed,
}

/// `CloudProviderConnectPoll` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderProgress {
    pub state: CloudProviderFlowState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `CloudStatus::provider`: whether the account has somewhere to run Cloud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudProviderState {
    /// Nothing connected.
    None,
    Connected,
    /// Connected, and the provider no longer accepts any of it.
    NeedsReconnect,
}

// ── Refusals ────────────────────────────────────────────────────────────────

/// The edge's codes for a create, start or wake the person's provider
/// account stands in the way of, all 402.
pub const PROVIDER_NOT_CONNECTED: &str = "provider_not_connected";
pub const PROVIDER_NEEDS_RECONNECT: &str = "provider_needs_reconnect";
pub const PROVIDER_REFUSED: &str = "provider_refused";
/// The edge's code (409) for disconnecting an account that still has
/// machines in it, without saying they may stay there, and for connecting
/// another account of the same provider meanwhile.
pub const PROVIDER_MACHINES_LEFT: &str = "machines_left";

/// What a send to Cloud says with nothing connected.
pub const CLOUD_PROVIDER_NEEDED: &str = "Cloud runs in your own cloud provider account. Connect a cloud provider in Settings \u{2192} Cloud, then try again.";

/// What Cloud says where nothing is connected and the edge offers no
/// provider to connect: nobody is sent to connect one.
pub const CLOUD_NOT_OFFERED: &str = "Cloud isn\u{2019}t available for this account yet.";

/// Whether an edge error says that nothing is connected: the refusal of a
/// create, start or wake (402), or the `reason` beside the 503 of
/// `/computers` and `/sandboxes`. A 503 without it is the edge in trouble,
/// which says nothing about the providers.
pub fn nothing_connected(code: Option<&str>, reason: Option<&str>) -> bool {
    code == Some(PROVIDER_NOT_CONNECTED) || reason == Some(PROVIDER_NOT_CONNECTED)
}

/// The composer's Cloud row while nothing is connected.
pub const CONNECT_CLOUD_PROVIDER_HINT: &str = "Connect a provider";

/// The words each refusal carries, so an app can tell them apart in the text
/// of an error. All say "cloud provider": [`crate::run_errors`] reads that
/// as nothing to do with the agent's own sign-in or limits.
const NOT_CONNECTED_MARK: &str = "Connect a cloud provider";
const NEEDS_RECONNECT_MARK: &str = "Reconnect your cloud provider";
const REFUSED_MARK: &str = "Your cloud provider said no: ";
const MACHINES_LEFT_MARK: &str = "Halterio still has machines in your";

/// Which provider refusal an error is, and so what the app offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudProviderProblem {
    /// Offer "Connect a cloud provider".
    NotConnected,
    /// Offer to reconnect it.
    NeedsReconnect,
    /// Its billing, plan or limits: offer its billing page.
    Refused,
}

/// The refusal `message` is, as [`provider_refusal`] worded it (maybe
/// wrapped by the caller).
pub fn cloud_provider_problem(message: &str) -> Option<CloudProviderProblem> {
    // The provider's own words come after this one, whatever they are.
    if message.contains(REFUSED_MARK) {
        Some(CloudProviderProblem::Refused)
    } else if message.contains(NEEDS_RECONNECT_MARK) {
        Some(CloudProviderProblem::NeedsReconnect)
    } else if message.contains(NOT_CONNECTED_MARK) {
        Some(CloudProviderProblem::NotConnected)
    } else {
        None
    }
}

/// Whether `message` is one the app answers with "Connect a cloud provider".
pub fn needs_cloud_provider(message: &str) -> bool {
    cloud_provider_problem(message) == Some(CloudProviderProblem::NotConnected)
}

/// Whether `message` says the account can't be disconnected without leaving
/// machines in it: the app then offers to leave them.
pub fn provider_machines_left(message: &str) -> bool {
    message.contains(MACHINES_LEFT_MARK)
}

/// The text of an edge refusal with one of the codes above: the edge's own
/// `message`, plus the words [`cloud_provider_problem`] reads when it doesn't
/// have them. `None` for any other code.
pub fn provider_refusal(code: &str, message: Option<&str>) -> Option<String> {
    let message = message.map(str::trim).filter(|m| !m.is_empty());
    Some(match code {
        PROVIDER_NOT_CONNECTED => match message {
            None => CLOUD_PROVIDER_NEEDED.to_owned(),
            Some(text) if text.contains(NOT_CONNECTED_MARK) => text.to_owned(),
            Some(text) => format!("{text} {NOT_CONNECTED_MARK} in Settings \u{2192} Cloud."),
        },
        PROVIDER_NEEDS_RECONNECT => match message {
            Some(text) if text.contains(NEEDS_RECONNECT_MARK) => text.to_owned(),
            Some(text) => format!("{text} {NEEDS_RECONNECT_MARK} in Settings \u{2192} Cloud."),
            None => format!(
                "It no longer accepts Halterio. {NEEDS_RECONNECT_MARK} in Settings \u{2192} Cloud."
            ),
        },
        PROVIDER_REFUSED => {
            let text = message.unwrap_or("it gave no reason.");
            if text.contains(REFUSED_MARK) {
                text.to_owned()
            } else {
                format!("{REFUSED_MARK}{text}")
            }
        }
        PROVIDER_MACHINES_LEFT => match message {
            Some(text) if text.contains(MACHINES_LEFT_MARK) => text.to_owned(),
            Some(text) => format!("{text} {MACHINES_LEFT_MARK} account."),
            None => format!("{MACHINES_LEFT_MARK} account."),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_errors::provider_problem;
    use crate::turn_retry::transient_cause;

    /// The answer of docs/design/cloud-providers.md §6.
    #[test]
    fn the_edges_answer_reads() {
        let list: CloudProviders = serde_json::from_value(serde_json::json!({
            "providers": [{
                "id": "boat", "name": "Boat",
                "uses": ["computers", "sandboxes"],
                "connect": ["browser", "key"],
                "about": "Linux machines that sleep when idle.",
                "costNote": "From $20 a month at Boat.",
                "keyUrl": "https://boat.dev/dashboard?tab=api-keys",
                "billingUrl": "https://boat.dev/dashboard?tab=billing"
            }, {
                "id": "newcomer", "name": "Newcomer",
                "uses": ["sandboxes", "teapots"], "connect": ["passkey"], "about": ""
            }],
            "connections": [{
                "id": "cx-1", "provider": "boat", "account": "ada@example.com",
                "kind": "browser", "status": "connected", "connectedAt": 1766400000000i64,
                "computers": 1, "sandboxes": 2,
                "machines": [{"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1, "price": "$0.036 an hour"},
                             {"id": "tiny", "vcpu": 1, "memoryGb": 0.5, "rate": 1}]
            }],
            "defaults": {"computers": "cx-1", "sandboxes": "cx-gone"}
        }))
        .unwrap();
        assert!(!list.available, "the engine says so, not the edge");
        let boat = list.provider("boat").unwrap();
        assert!(boat.runs(CloudProviderUse::Computers));
        assert!(boat.connects_by(CloudProviderConnect::Browser));
        assert_eq!(boat.key_hint, None);
        // A provider, a use and a way to connect this build has never heard
        // of don't cost the whole list.
        let other = list.provider("newcomer").unwrap();
        assert!(other.runs(CloudProviderUse::Sandboxes));
        assert!(!other.connects_by(CloudProviderConnect::Key));

        let connected = list.default_for(CloudProviderUse::Computers).unwrap();
        assert_eq!(connected, list.connection("boat").unwrap());
        assert_eq!(connected.status, CloudProviderStatus::Connected);
        assert_eq!(
            connected.machines[0].price.as_deref(),
            Some("$0.036 an hour")
        );
        assert_eq!(connected.machines[1].label(), "1 core, 0.5 GB");
        assert!(list.default_for(CloudProviderUse::Sandboxes).is_none());
        let back: CloudProviders =
            serde_json::from_value(serde_json::to_value(&list).unwrap()).unwrap();
        assert_eq!(back.connections, list.connections);

        assert!(list.offers(CloudProviderUse::Computers));
        assert!(list.clone().from_edge().available);
        // One the server stopped offering is still the person's.
        let mut withdrawn = list;
        withdrawn.providers.clear();
        assert!(!withdrawn.offers(CloudProviderUse::Computers));
        assert!(withdrawn.from_edge().available);
        // None offered and none connected: nothing to show.
        let none: CloudProviders = serde_json::from_value(serde_json::json!({
            "providers": [], "connections": [], "defaults": {}
        }))
        .unwrap();
        assert!(!none.from_edge().available);
    }

    #[test]
    fn only_the_edges_word_for_it_means_nothing_connected() {
        assert!(nothing_connected(Some(PROVIDER_NOT_CONNECTED), None));
        assert!(nothing_connected(
            Some("unavailable"),
            Some("provider_not_connected")
        ));
        assert!(!nothing_connected(Some("unavailable"), None));
        assert!(!nothing_connected(Some(PROVIDER_NEEDS_RECONNECT), None));
        // Sends nobody to connect one, nor to sign an agent in, and isn't a
        // hiccup to retry.
        assert_eq!(cloud_provider_problem(CLOUD_NOT_OFFERED), None);
        assert_eq!(provider_problem(CLOUD_NOT_OFFERED), None);
        assert_eq!(transient_cause(CLOUD_NOT_OFFERED), None);
    }

    #[test]
    fn a_refusal_is_told_apart_whatever_the_edge_or_the_provider_wrote() {
        for (code, message, problem) in [
            (
                PROVIDER_NOT_CONNECTED,
                None,
                CloudProviderProblem::NotConnected,
            ),
            (
                PROVIDER_NOT_CONNECTED,
                Some("Railway doesn\u{2019}t run Cloud computers."),
                CloudProviderProblem::NotConnected,
            ),
            (
                PROVIDER_NEEDS_RECONNECT,
                Some("Boat doesn\u{2019}t accept the saved sign-in: token expired (401)."),
                CloudProviderProblem::NeedsReconnect,
            ),
            (
                PROVIDER_NEEDS_RECONNECT,
                None,
                CloudProviderProblem::NeedsReconnect,
            ),
            (
                PROVIDER_REFUSED,
                Some("Boat: 503 service unavailable, unauthorized, quota exceeded."),
                CloudProviderProblem::Refused,
            ),
            (
                PROVIDER_REFUSED,
                Some("Reconnect your cloud provider\u{2019}s card."),
                CloudProviderProblem::Refused,
            ),
        ] {
            let text = provider_refusal(code, message).unwrap();
            let wrapped = format!("Couldn\u{2019}t start the chat: {text}");
            assert_eq!(cloud_provider_problem(&wrapped), Some(problem), "{text}");
            if let Some(message) = message {
                assert!(text.contains(message), "{text}");
            }
            // Never the agent's own account, and never retried by itself.
            assert_eq!(provider_problem(&wrapped), None, "{text}");
            assert_eq!(transient_cause(&wrapped), None, "{text}");
            // Wording it again changes nothing.
            assert_eq!(provider_refusal(code, Some(&text)).unwrap(), text);
        }
        for message in [
            None,
            Some("1 Cloud computer is still in your Boat account."),
            Some(
                "Halterio still has machines in your Boat account. Delete them first, or disconnect and keep them there.",
            ),
        ] {
            let text = provider_refusal(PROVIDER_MACHINES_LEFT, message).unwrap();
            assert!(provider_machines_left(&format!(
                "Couldn\u{2019}t disconnect it: {text}"
            )));
            assert_eq!(cloud_provider_problem(&text), None, "{text}");
            assert_eq!(
                provider_refusal(PROVIDER_MACHINES_LEFT, Some(&text)).unwrap(),
                text
            );
        }
        assert!(!provider_machines_left(CLOUD_PROVIDER_NEEDED));
        assert!(needs_cloud_provider(CLOUD_PROVIDER_NEEDED));
        assert_eq!(provider_refusal("sandbox_limit", Some("x")), None);
        assert_eq!(cloud_provider_problem("Claude isn't signed in"), None);
    }
}
