//! Cloud on the phone through a paired computer (MC1,
//! docs/design/mobile-app.md §4.5a, remote-control.md §5.3a), for the iOS and
//! Android apps: the words and rules both apps share, so they say and pick the
//! same things.
//!
//! - which Cloud computer a new Cloud session goes to by default: the
//!   desktop's rule (HC11, `halterio_proto::cloud_chats::pick_computer`);
//! - what a Cloud computer's state means on its row and which of Start and
//!   Stop it offers;
//! - why Cloud can't be offered through a computer, from its answer, and the
//!   line the phone shows for it.

use chrono::{DateTime, Utc};
use halterio_proto::CloudProviderProblem;
use halterio_proto::cloud_chats::{self, ComputerCandidate, pick_computer};

use crate::account_cloud::{CONNECT_PROVIDER, RECONNECT_PROVIDER};

/// One Cloud computer as the phone's New session sees it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct CloudComputerCandidate {
    /// Its engine's device id.
    pub device_id: String,
    pub name: String,
    /// Its link through the computer is up (no wake needed).
    pub online: bool,
    /// Sessions running on it now.
    pub running: u32,
    /// Its newest session activity, in ms since the epoch.
    pub last_used_ms: Option<i64>,
    /// It already has a clone of the project's repository.
    pub has_repo: bool,
}

/// The Cloud computer a new Cloud session goes to: `named` (a device id or a
/// name) when it is one of them, else the least busy, as on the desktop.
/// `None` without candidates, or when `named` matches none.
#[uniffi::export]
pub fn pick_cloud_computer(
    candidates: Vec<CloudComputerCandidate>,
    named: Option<String>,
) -> Option<String> {
    let candidates: Vec<ComputerCandidate> = candidates
        .into_iter()
        .map(|c| ComputerCandidate {
            device_id: c.device_id,
            name: c.name,
            online: c.online,
            running: c.running as usize,
            last_used: c
                .last_used_ms
                .and_then(DateTime::<Utc>::from_timestamp_millis),
            has_repo: c.has_repo,
        })
        .collect();
    pick_computer(&candidates, named.as_deref())
        .ok()
        .map(|c| c.device_id.clone())
}

/// What a Cloud computer's state means on the phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudComputerStatus {
    /// The desktop's words (Settings → Cloud): "Running", "Stopped",
    /// "Starting…", "Stopping…", "Updating Halterio…", "Setting up…",
    /// "Deleting…", "Needs attention".
    pub label: String,
    /// It runs: sessions there answer at once.
    pub running: bool,
    /// A step is in flight: refresh soon, offer neither button.
    pub busy: bool,
    /// Offer Start.
    pub can_start: bool,
    /// Offer Stop.
    pub can_stop: bool,
}

/// The phone's row for a Cloud computer in `state` (`CloudComputer.state`
/// from `CloudComputers`), after `failed_action` when it is `error`.
#[uniffi::export]
pub fn cloud_computer_status(state: String, failed_action: Option<String>) -> CloudComputerStatus {
    let row = |label: &str, running, busy, can_start, can_stop| CloudComputerStatus {
        label: label.to_string(),
        running,
        busy,
        can_start,
        can_stop,
    };
    match state.as_str() {
        "ready" => row("Running", true, false, false, true),
        "stopped" => row("Stopped", false, false, true, false),
        "starting" => row("Starting\u{2026}", false, true, false, false),
        "stopping" => row("Stopping\u{2026}", false, true, false, false),
        "updating" => row("Updating Halterio\u{2026}", true, true, false, false),
        "provisioning" => row("Setting up\u{2026}", false, true, false, false),
        "deleting" => row("Deleting\u{2026}", false, true, false, false),
        // The desktop's word for every failure; what failed decides the
        // buttons. Start runs the installer again after a failed start.
        "error" => match failed_action.as_deref() {
            Some("stop") => row("Needs attention", false, false, true, true),
            Some("update") => row("Needs attention", false, false, false, false),
            _ => row("Needs attention", false, false, true, false),
        },
        _ => row("Unknown", false, false, false, false),
    }
}

/// Why Cloud can't be offered through a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CloudUnavailable {
    /// The phone doesn't hold the `cloud` scope on that computer.
    MissingScope,
    /// The computer's Halterio is from before the `cloud` scope.
    HostTooOld,
    /// The computer isn't signed in to Halterio (`CloudComputers` answered
    /// `available: false`).
    NotSignedIn,
    /// The account has no Cloud computer.
    NoCloudComputer,
    /// No paired computer is online to ask.
    NoComputerOnline,
    /// Anything else the computer said.
    Other,
}

/// Classify a computer's refusal of a Cloud call (the error's message).
#[uniffi::export]
pub fn cloud_refusal(message: String) -> CloudUnavailable {
    if message.contains("needs the cloud scope") {
        CloudUnavailable::MissingScope
    } else if message.contains("not available to paired devices")
        || message.contains("can't start Cloud sessions")
        || message.contains("Cloud chats start from the computer")
    {
        // Policy from before the scope: every Cloud method local only, and
        // `createChat {cloud: true}` refused outright.
        CloudUnavailable::HostTooOld
    } else if message.contains(cloud_chats::CLOUD_UNAVAILABLE) {
        CloudUnavailable::NotSignedIn
    } else if message.contains("don't have a Cloud computer") {
        CloudUnavailable::NoCloudComputer
    } else {
        CloudUnavailable::Other
    }
}

/// The line the phone shows where Cloud would be. `computer` is the paired
/// computer's name, `phone` this phone's name as the computer knows it.
#[uniffi::export]
pub fn cloud_unavailable_text(reason: CloudUnavailable, computer: String, phone: String) -> String {
    match reason {
        CloudUnavailable::MissingScope => format!(
            "Allow Cloud for this phone on {computer}: Settings \u{2192} Remote access \u{2192} {phone} \u{2192} Access \u{2192} Cloud."
        ),
        CloudUnavailable::HostTooOld => {
            format!("Update Halterio on {computer} to start Cloud sessions from this phone.")
        }
        CloudUnavailable::NotSignedIn => format!("Sign in to Halterio on {computer} to use Cloud."),
        CloudUnavailable::NoCloudComputer => {
            format!("Add a Cloud computer on {computer}: Settings \u{2192} Cloud.")
        }
        CloudUnavailable::NoComputerOnline => "Cloud starts through one of your computers. Open Halterio on one that\u{2019}s signed in.".to_string(),
        CloudUnavailable::Other => {
            format!("Couldn\u{2019}t reach Cloud through {computer}. Try again in a moment.")
        }
    }
}

/// What a failed Cloud session start says on its row. `message` is the
/// computer's answer to `Mutate createChat {cloud: true}` (or to the first
/// run there); `computer` and `phone` are as in [`cloud_unavailable_text`].
///
/// A refusal the phone knows (no cloud provider, no `cloud` scope, an older
/// Halterio, no Cloud computer) gets its line, which says where to fix it. A
/// cloud provider's own no is said in its words. The host's own
/// sentences that say what to do (`halterio_proto::cloud_chats`) are kept as
/// they are. Anything else is a generic line, and the raw text stays out of
/// the UI.
#[uniffi::export]
pub fn cloud_start_failure(message: String, computer: String, phone: String) -> String {
    let message = message.trim();
    // Nothing to connect, so nobody is sent to connect it.
    if message.contains(halterio_proto::CLOUD_NOT_OFFERED) {
        return halterio_proto::CLOUD_NOT_OFFERED.into();
    }
    match halterio_proto::cloud_provider_problem(message) {
        Some(CloudProviderProblem::NotConnected) => return CONNECT_PROVIDER.into(),
        Some(CloudProviderProblem::NeedsReconnect) => return RECONNECT_PROVIDER.into(),
        Some(CloudProviderProblem::Refused) => return message.into(),
        None => {}
    }
    match cloud_refusal(message.to_string()) {
        CloudUnavailable::Other => {}
        reason => return cloud_unavailable_text(reason, computer, phone),
    }
    if message.starts_with("forbidden:") {
        return format!(
            "Couldn\u{2019}t start the Cloud session: {computer} doesn\u{2019}t allow it for this phone."
        );
    }
    if message == cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED {
        return format!(
            "Couldn\u{2019}t start the Cloud session: {computer} isn\u{2019}t connected to your Cloud computer yet. Connect it in Settings \u{2192} Cloud on {computer}."
        );
    }
    if is_host_sentence(message) {
        // "this provider isn't signed in on …" starts a sentence on the row.
        let mut chars = message.chars();
        return chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
    }
    "Couldn\u{2019}t start the Cloud session. Try again in a moment.".to_string()
}

/// The host's own refusals that say what to do, word for word: an agent not
/// signed in there (`harness_refusal`), a computer still starting
/// (`unreachable`), GitHub access (`clone_refusal`), a project without a
/// repository, a gone project or a named computer that isn't one.
fn is_host_sentence(message: &str) -> bool {
    let signed_out =
        message.contains(" isn't signed in on ") && message.contains("Settings \u{2192} Cloud");
    let starting = message.contains(" didn't answer. It may still be starting");
    let github = message.contains(" on GitHub yet. Stop it and start it again");
    let no_repo = message.contains(" has no GitHub repository for ");
    let not_one = message.contains(" isn't one of your Cloud computers");
    signed_out
        || starting
        || github
        || no_repo
        || not_one
        || message == "That project no longer exists."
}

/// The activity line of a session whose Cloud computer is starting.
#[uniffi::export]
pub fn cloud_waking_text(computer: String) -> String {
    format!("Starting {computer}\u{2026}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, online: bool, running: u32, has_repo: bool) -> CloudComputerCandidate {
        CloudComputerCandidate {
            device_id: id.into(),
            name: format!("Cloud computer {id}"),
            online,
            running,
            last_used_ms: None,
            has_repo,
        }
    }

    #[test]
    fn the_default_follows_the_desktop() {
        let list = vec![
            candidate("a", false, 0, true),
            candidate("b", true, 2, false),
            candidate("c", true, 1, false),
        ];
        // Online first, then fewest running.
        assert_eq!(
            pick_cloud_computer(list.clone(), None).as_deref(),
            Some("c")
        );
        // With the repository first among the online ones.
        let mut with_repo = list.clone();
        with_repo[1].has_repo = true;
        assert_eq!(pick_cloud_computer(with_repo, None).as_deref(), Some("b"));
        // Named by id or name.
        assert_eq!(
            pick_cloud_computer(list.clone(), Some("a".into())).as_deref(),
            Some("a")
        );
        assert_eq!(
            pick_cloud_computer(list.clone(), Some("cloud computer b".into())).as_deref(),
            Some("b")
        );
        assert_eq!(pick_cloud_computer(list, Some("nope".into())), None);
        assert_eq!(pick_cloud_computer(Vec::new(), None), None);
    }

    #[test]
    fn states_offer_start_or_stop() {
        let status = |s: &str| cloud_computer_status(s.into(), None);
        assert!(status("ready").can_stop && status("ready").running);
        assert!(status("stopped").can_start && !status("stopped").running);
        for busy in [
            "starting",
            "stopping",
            "updating",
            "provisioning",
            "deleting",
        ] {
            let row = status(busy);
            assert!(row.busy && !row.can_start && !row.can_stop, "{busy}");
            assert!(row.label.ends_with('\u{2026}'), "{busy}");
        }
        // The desktop's words (Settings → Cloud).
        assert_eq!(status("error").label, "Needs attention");
        assert!(status("error").can_start);
        assert!(cloud_computer_status("error".into(), Some("stop".into())).can_stop);
        assert_eq!(status("updating").label, "Updating Halterio\u{2026}");
    }

    #[test]
    fn refusals_are_classified() {
        assert_eq!(
            cloud_refusal("forbidden: CloudComputers needs the cloud scope".into()),
            CloudUnavailable::MissingScope
        );
        assert_eq!(
            cloud_refusal("forbidden: CloudComputers is not available to paired devices".into()),
            CloudUnavailable::HostTooOld
        );
        assert_eq!(
            cloud_refusal("forbidden: paired devices can't start Cloud sessions".into()),
            CloudUnavailable::HostTooOld
        );
        assert_eq!(
            cloud_refusal(halterio_proto::cloud_chats::NO_CLOUD_COMPUTER.into()),
            CloudUnavailable::NoCloudComputer
        );
        assert_eq!(
            cloud_refusal(halterio_proto::cloud_chats::CLOUD_UNAVAILABLE.into()),
            CloudUnavailable::NotSignedIn
        );
        assert_eq!(
            cloud_refusal("transport: closed".into()),
            CloudUnavailable::Other
        );
    }

    #[test]
    fn a_failed_start_says_where_to_fix_it() {
        let failure = |m: &str| cloud_start_failure(m.into(), "Studio".into(), "iPhone".into());
        // Refusals the phone knows get their line, forbidden or not.
        assert_eq!(
            failure("forbidden: Mutate createChat on Cloud needs the cloud scope"),
            cloud_unavailable_text(
                CloudUnavailable::MissingScope,
                "Studio".into(),
                "iPhone".into()
            )
        );
        assert!(
            failure("forbidden: paired devices can't start Cloud sessions")
                .starts_with("Update Halterio on Studio")
        );
        assert!(
            failure(halterio_proto::cloud_chats::NO_CLOUD_COMPUTER)
                .starts_with("Add a Cloud computer on Studio")
        );
        // A computer that signed out since the phone last asked.
        assert_eq!(
            failure(halterio_proto::cloud_chats::CLOUD_UNAVAILABLE),
            "Sign in to Halterio on Studio to use Cloud."
        );
        // Other refusals are generic.
        assert_eq!(
            failure("forbidden: Mutate needs the drive scope"),
            "Couldn\u{2019}t start the Cloud session: Studio doesn\u{2019}t allow it for this phone."
        );
        assert!(
            failure(halterio_proto::cloud_chats::CLOUD_COMPUTER_NOT_CONNECTED)
                .contains("Studio isn\u{2019}t connected")
        );
        // A cloud provider in the way: put right on the phone itself, or the
        // provider's own words.
        let provider = |code: &str, message: Option<&str>| {
            failure(&halterio_proto::provider_refusal(code, message).unwrap())
        };
        assert_eq!(
            provider(halterio_proto::PROVIDER_NOT_CONNECTED, None),
            CONNECT_PROVIDER
        );
        assert_eq!(
            provider(
                halterio_proto::PROVIDER_NEEDS_RECONNECT,
                Some("Boat no longer accepts the sign-in.")
            ),
            RECONNECT_PROVIDER
        );
        assert_eq!(
            provider(
                halterio_proto::PROVIDER_REFUSED,
                Some("Boat needs a payment method.")
            ),
            "Your cloud provider said no: Boat needs a payment method."
        );
        assert_eq!(
            failure(halterio_proto::CLOUD_NOT_OFFERED),
            halterio_proto::CLOUD_NOT_OFFERED
        );
        // The host's sentences that say what to do stay as they are.
        let signed_out = halterio_proto::cloud_chats::harness_refusal(
            halterio_proto::HarnessId::ClaudeCode,
            &[],
            "Cloud computer 2",
        )
        .unwrap();
        let starting = halterio_proto::cloud_chats::unreachable("Cloud computer 2");
        let github = halterio_proto::cloud_chats::clone_refusal(
            "Cloud computer 2",
            "zobeli/app",
            "fatal: could not read Username",
        );
        for own in [signed_out, starting, github] {
            assert_eq!(failure(&own), own);
        }
        // An agent without a provider name starts the sentence in lower case.
        let unnamed = halterio_proto::cloud_chats::harness_refusal(
            halterio_proto::HarnessId::Mock,
            &[],
            "Cloud computer 2",
        )
        .unwrap();
        assert!(
            failure(&unnamed).starts_with("This provider isn't signed in on Cloud computer 2.")
        );
        // Raw errors stay out of the UI, even ones that name a Cloud
        // computer or Settings.
        for raw in [
            "Cloud computer 2 no longer accepts this computer",
            "Cloud computer 2 is offline (Direct Link)",
            "Cloud computer 2 couldn't clone zobeli/app: fatal: repository not found",
            "transport: closed",
            "edge: 502 in Settings",
        ] {
            assert_eq!(
                failure(raw),
                "Couldn\u{2019}t start the Cloud session. Try again in a moment.",
                "{raw}"
            );
        }
    }

    #[test]
    fn the_lines_name_the_computer_and_the_phone() {
        let text = cloud_unavailable_text(
            CloudUnavailable::MissingScope,
            "Studio".into(),
            "iPhone".into(),
        );
        assert!(text.contains("Studio") && text.contains("iPhone") && text.contains("Cloud"));
        assert_eq!(
            cloud_waking_text("Cloud computer".into()),
            "Starting Cloud computer\u{2026}"
        );
        let none = cloud_unavailable_text(
            CloudUnavailable::NoComputerOnline,
            String::new(),
            String::new(),
        );
        assert!(none.contains('\u{2019}'), "{none}");
    }
}
