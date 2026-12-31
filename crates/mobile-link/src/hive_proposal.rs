//! A bug's proposal of another bug on the phones (docs/design/hive.md §7):
//! the bug's host appends a system entry with one `hiveProposal` part, sent
//! only to a `WatchDocMessages` watcher that asks for it
//! ([`hive_known_parts`]). The phones draw it as a card that only reads:
//! they don't make bugs, so it says where to make it
//! ([`hive_proposal_hint`]). Its text came from an agent and was clipped by
//! the host: it is shown as text, never as a link or a command.
//!
//! The words are the desktop's (`transcript/hive_proposal.rs`).

/// The part kinds a phone draws beyond the ones every engine sends:
/// `WatchDocMessages {chatId, knownParts}`. An older host ignores it.
#[uniffi::export]
pub fn hive_known_parts() -> Vec<String> {
    vec!["hiveProposal".to_owned()]
}

/// The card's first line: "Scout proposes a new bug", or "A new bug for the
/// Hive" when the proposing bug's name isn't known. `proposer` is the
/// session's bug: the session's own title, or its bug's when the session is
/// one of a bug's other conversations.
#[uniffi::export]
pub fn hive_proposal_title(proposer: Option<String>) -> String {
    match proposer.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("{name} proposes a new bug"),
        None => "A new bug for the Hive".to_owned(),
    }
}

/// Where the proposed bug would work: "Works in api, web and acme/site", or
/// "No projects picked yet". `known` are the names of the projects this
/// phone knows, `unknown` how many it doesn't ("a project on another
/// computer", "2 projects on other computers"), then the GitHub
/// repositories as `owner/name`.
#[uniffi::export]
pub fn hive_proposal_works_in(known: Vec<String>, unknown: u32, github_repos: Vec<String>) -> String {
    let mut names: Vec<String> = Vec::new();
    for name in known {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match unknown {
        0 => {}
        1 => names.push("a project on another computer".to_owned()),
        n => names.push(format!("{n} projects on other computers")),
    }
    names.extend(github_repos);
    match names.as_slice() {
        [] => "No projects picked yet".to_owned(),
        [one] => format!("Works in {one}"),
        [rest @ .., last] => format!("Works in {} and {last}", rest.join(", ")),
    }
}

/// What the card says instead of a Create button.
#[uniffi::export]
pub fn hive_proposal_hint() -> String {
    "Make it on a computer or on the web".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_who_proposes_and_where_it_would_work() {
        assert_eq!(hive_proposal_title(Some(" Scout ".into())), "Scout proposes a new bug");
        assert_eq!(hive_proposal_title(Some("  ".into())), "A new bug for the Hive");
        assert_eq!(hive_proposal_title(None), "A new bug for the Hive");
        let works = |known: &[&str], unknown, repos: &[&str]| {
            hive_proposal_works_in(
                known.iter().map(|s| (*s).to_owned()).collect(),
                unknown,
                repos.iter().map(|s| (*s).to_owned()).collect(),
            )
        };
        assert_eq!(works(&[], 0, &[]), "No projects picked yet");
        assert_eq!(works(&["api"], 0, &[]), "Works in api");
        assert_eq!(works(&["api", "web", "api"], 0, &["acme/site"]), "Works in api, web and acme/site");
        assert_eq!(works(&["api"], 1, &[]), "Works in api and a project on another computer");
        assert_eq!(works(&[], 2, &[]), "Works in 2 projects on other computers");
        assert_eq!(hive_known_parts(), ["hiveProposal"]);
        assert_eq!(hive_proposal_hint(), "Make it on a computer or on the web");
    }

    /// The kind the phones ask for is the one the host sends them, and only
    /// a watcher that asks gets it.
    #[test]
    fn the_known_part_is_the_hosts_kind() {
        use halterio_doc::{hive_proposal::KIND, known_parts::{KNOWN_PARTS_PARAM, unknown_to}};
        assert_eq!(hive_known_parts(), [KIND]);
        let params = serde_json::json!({ "chatId": "c", KNOWN_PARTS_PARAM: hive_known_parts() });
        assert!(!unknown_to(&params).contains(&KIND));
        assert!(unknown_to(&serde_json::json!({ "chatId": "c" })).contains(&KIND));
    }
}
