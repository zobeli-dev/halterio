//! A bug proposes another bug (docs/design/hive.md §7, "A bug proposes a
//! bug").
//!
//! A bug's agent calls the MCP `propose_bug` tool; the bug's host stores the
//! proposal as a system entry holding one [`MessagePart::HiveProposal`], the
//! way a wait or a side chat's result is stored, so every device draws the
//! same card from the transcript. The card only opens the New bug dialog,
//! filled in: nothing is made until the person presses Create there.
//!
//! What the card says comes from an agent. It is text to show, never a
//! command: [`Proposal::validate`] refuses what doesn't fit when the agent
//! sends it, and [`Proposal::clipped`] cuts what a doc holds to the same
//! limits when it is read, whoever wrote it.

use serde::{Deserialize, Serialize};

use crate::MessagePart;
use crate::parts::MessageStatus;
use crate::schema::{MessageRole, SessionMessageEntry};

/// Characters a proposed bug's name keeps.
pub const PROPOSAL_NAME_CHARS: usize = 60;
/// Characters its purpose keeps: a bug's purpose line.
pub const PROPOSAL_PURPOSE_CHARS: usize = halterio_proto::hive::PURPOSE_CHARS;
/// Projects, and GitHub repositories, a proposal names at most.
pub const PROPOSAL_MAX_PICKS: usize = 8;
/// Proposals a bug may have waiting on the person at once.
pub const OPEN_PROPOSALS_MAX: usize = 3;
/// How far back [`recent_open_proposals`] looks.
pub const PROPOSAL_LOOKBACK: usize = 50;
/// Bytes a project id keeps (they are uuids).
const SPACE_ID_MAX: usize = 128;

/// A proposed bug: what the New bug dialog opens with.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub name: String,
    /// What it is for, one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Its face, a `halterio_proto::hive::Species` name; `None` lets the
    /// dialog pick one no bug wears yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub species: Option<String>,
    /// Projects it would work in, as `list_projects` names them.
    #[serde(default)]
    pub space_ids: Vec<String>,
    /// GitHub repositories it would work in, `owner/name`.
    #[serde(default)]
    pub github_repos: Vec<String>,
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => {
            let mut cut = text[..end].trim_end().to_owned();
            cut.push('…');
            cut
        }
        None => text.to_owned(),
    }
}

fn species(name: Option<&str>) -> Option<String> {
    let name = name?.trim().to_ascii_lowercase();
    halterio_proto::hive::Species::ALL
        .into_iter()
        .find(|species| species.as_str() == name)
        .map(|species| species.as_str().to_owned())
}

fn space_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= SPACE_ID_MAX
        && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn dedup(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !out.iter().any(|seen| seen.eq_ignore_ascii_case(&id)) {
            out.push(id);
        }
    }
    out
}

impl Proposal {
    /// Trim the fields and refuse what doesn't fit, with a sentence the agent
    /// can act on. An unknown species is left out (the dialog picks a face).
    pub fn validate(
        name: &str,
        purpose: Option<&str>,
        species_name: Option<&str>,
        space_ids: &[String],
        github_repos: &[String],
    ) -> Result<Self, String> {
        let name = single_line(name);
        let chars = name.chars().count();
        if chars == 0 || chars > PROPOSAL_NAME_CHARS {
            return Err(format!(
                "A bug’s name is 1 to {PROPOSAL_NAME_CHARS} characters."
            ));
        }
        let purpose = match purpose.map(single_line).filter(|p| !p.is_empty()) {
            Some(line) if line.chars().count() > PROPOSAL_PURPOSE_CHARS => {
                return Err(format!(
                    "The purpose is one line of at most {PROPOSAL_PURPOSE_CHARS} characters."
                ));
            }
            Some(line) => halterio_proto::hive::clean_purpose(&line),
            None => None,
        };
        let mut ids = Vec::new();
        for id in space_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
        {
            if !space_id_ok(id) {
                return Err(format!(
                    "“{}” isn’t a project id: use the ids `list_projects` gives.",
                    clip(id, 40)
                ));
            }
            ids.push(id.to_owned());
        }
        let ids = dedup(ids);
        if ids.len() > PROPOSAL_MAX_PICKS {
            return Err(format!(
                "A proposal names at most {PROPOSAL_MAX_PICKS} projects."
            ));
        }
        let mut repos = Vec::new();
        for repo in github_repos
            .iter()
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
        {
            if halterio_proto::hive::clean_github_repos(&[repo.to_owned()]).is_empty() {
                return Err(format!(
                    "“{}” isn’t a GitHub repository: write it as owner/name.",
                    clip(repo, 40)
                ));
            }
            repos.push(repo.to_owned());
        }
        let repos = dedup(repos);
        if repos.len() > PROPOSAL_MAX_PICKS {
            return Err(format!(
                "A proposal names at most {PROPOSAL_MAX_PICKS} GitHub repositories."
            ));
        }
        Ok(Self {
            name,
            purpose,
            species: species(species_name),
            space_ids: ids,
            github_repos: repos,
        })
    }

    /// The proposal as a doc holds it, cut to the limits [`Self::validate`]
    /// keeps: a newer or a foreign writer can't put more on the card. `None`
    /// when it has no name, so nothing is drawn.
    pub fn clipped(self) -> Option<Self> {
        let name = clip(&single_line(&self.name), PROPOSAL_NAME_CHARS);
        if name.is_empty() {
            return None;
        }
        let purpose = self
            .purpose
            .as_deref()
            .map(single_line)
            .filter(|p| !p.is_empty())
            .map(|p| clip(&p, PROPOSAL_PURPOSE_CHARS));
        let space_ids = dedup(
            self.space_ids
                .into_iter()
                .map(|id| id.trim().to_owned())
                .filter(|id| space_id_ok(id)),
        )
        .into_iter()
        .take(PROPOSAL_MAX_PICKS)
        .collect();
        let mut github_repos = halterio_proto::hive::clean_github_repos(&self.github_repos);
        github_repos.truncate(PROPOSAL_MAX_PICKS);
        Some(Self {
            name,
            purpose,
            species: species(self.species.as_deref()),
            space_ids,
            github_repos,
        })
    }

    /// The part this proposal is stored as.
    pub fn part(&self, id: &str) -> MessagePart {
        MessagePart::HiveProposal {
            id: id.to_owned(),
            name: self.name.clone(),
            purpose: self.purpose.clone(),
            species: self.species.clone(),
            space_ids: self.space_ids.clone(),
            github_repos: self.github_repos.clone(),
        }
    }

    /// The proposal a part holds, if it is one.
    pub fn of(part: &MessagePart) -> Option<Self> {
        match part {
            MessagePart::HiveProposal {
                name,
                purpose,
                species,
                space_ids,
                github_repos,
                ..
            } => Some(Self {
                name: name.clone(),
                purpose: purpose.clone(),
                species: species.clone(),
                space_ids: space_ids.clone(),
                github_repos: github_repos.clone(),
            }),
            _ => None,
        }
    }

    /// The system entry the bug's host appends.
    pub fn entry(&self, id: &str, created_at: i64, device_id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.to_owned(),
            role: MessageRole::System,
            parts: vec![self.part(id)],
            created_at,
            device_id: device_id.to_owned(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }
}

/// Proposals in the chat's last [`PROPOSAL_LOOKBACK`] entries that no
/// message from the person has followed yet: a bug may have at most
/// [`OPEN_PROPOSALS_MAX`] of them, so a loop can't fill the transcript with
/// cards.
pub fn recent_open_proposals(entries: &[SessionMessageEntry]) -> usize {
    entries
        .iter()
        .rev()
        .take(PROPOSAL_LOOKBACK)
        .take_while(|entry| entry.role != MessageRole::User)
        .filter(|entry| {
            entry
                .parts
                .iter()
                .any(|part| matches!(part, MessagePart::HiveProposal { .. }))
        })
        .count()
}

/// Whether a proposal named `name` (case-insensitive) is among the chat's
/// last [`PROPOSAL_LOOKBACK`] entries. The open count resets on any user-role
/// entry, and every wake the engine sends a lead is one (a crew report, a
/// timer's run, pull request news), so this is what stops a lead woken again
/// and again from proposing the same bug each time.
pub fn proposed_recently(entries: &[SessionMessageEntry], name: &str) -> bool {
    let name = name.trim().to_lowercase();
    entries
        .iter()
        .rev()
        .take(PROPOSAL_LOOKBACK)
        .flat_map(|entry| &entry.parts)
        .any(|part| {
            matches!(part, MessagePart::HiveProposal { name: proposed, .. }
                if proposed.trim().to_lowercase() == name)
        })
}

/// The `WatchDocMessages` param a watcher sends to receive parts that
/// v0.8.0 and older desktops can't decode: `{"knownParts": ["hiveProposal"]}`.
/// Those desktops decode frames with a strict `MessagePart` enum; when one
/// watches a chat on a newer computer (Direct Link, a Cloud computer), an
/// unknown kind fails every frame and the watch retries for ever. So the
/// host sends a proposal only to a watcher that asked for it.
pub const KNOWN_PARTS_PARAM: &str = "knownParts";
/// The part's kind, in the doc and on the wire.
pub const KIND: &str = "hiveProposal";

/// Whether a `WatchDocMessages` call's `params` ask for proposals.
pub fn watcher_knows(params: &serde_json::Value) -> bool {
    params
        .get(KNOWN_PARTS_PARAM)
        .and_then(serde_json::Value::as_array)
        .is_some_and(|kinds| kinds.iter().any(|kind| kind == KIND))
}

/// Fold every proposal in a serialized `TranscriptUpdate` (its `reset`
/// entries and its `upsert`s' entries) to an empty text part with the same
/// id: what an older build reading the doc makes of it, so it shows nothing.
pub fn fold_for_older_watcher(frame: &mut serde_json::Value) {
    fn fold_entry(entry: &mut serde_json::Value) {
        let Some(parts) = entry
            .get_mut("parts")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return;
        };
        for part in parts {
            if part.get("kind").and_then(serde_json::Value::as_str) == Some(KIND) {
                let id = part.get("id").cloned().unwrap_or_default();
                *part = serde_json::json!({ "kind": "text", "id": id, "text": "" });
            }
        }
    }
    if let Some(entries) = frame
        .get_mut("reset")
        .and_then(serde_json::Value::as_array_mut)
    {
        entries.iter_mut().for_each(fold_entry);
    }
    if let Some(upserts) = frame
        .get_mut("upsert")
        .and_then(serde_json::Value::as_array_mut)
    {
        for upsert in upserts {
            if let Some(entry) = upsert.get_mut("entry") {
                fold_entry(entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::SessionDoc;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn validate_trims_and_refuses_what_does_not_fit() {
        let p = Proposal::validate(
            "  Release\n notes ",
            Some(" “Writes the release notes\nfrom merged pull requests” "),
            Some("Moth"),
            &ids(&[" space-1 ", "space-1", "", "SPACE-2"]),
            &ids(&["acme/site", "ACME/site"]),
        )
        .unwrap();
        assert_eq!(p.name, "Release notes");
        assert_eq!(
            p.purpose.as_deref(),
            Some("Writes the release notes from merged pull requests")
        );
        assert_eq!(p.species.as_deref(), Some("moth"));
        assert_eq!(p.space_ids, ids(&["space-1", "SPACE-2"]));
        assert_eq!(p.github_repos, ids(&["acme/site"]));

        // Unknown species: left out, the dialog picks a face.
        let p = Proposal::validate("Docs", None, Some("unicorn"), &[], &[]).unwrap();
        assert_eq!(p.species, None);
        assert_eq!(p.purpose, None);

        let name = Proposal::validate("   ", None, None, &[], &[]).unwrap_err();
        assert_eq!(name, "A bug’s name is 1 to 60 characters.");
        assert!(Proposal::validate(&"x".repeat(61), None, None, &[], &[]).is_err());
        assert!(Proposal::validate(&"é".repeat(60), None, None, &[], &[]).is_ok());
        assert_eq!(
            Proposal::validate("Docs", Some(&"y".repeat(201)), None, &[], &[]).unwrap_err(),
            "The purpose is one line of at most 200 characters."
        );
        assert!(Proposal::validate("Docs", None, None, &ids(&["two words"]), &[]).is_err());
        assert!(Proposal::validate("Docs", None, None, &[], &ids(&["not a repo"])).is_err());
        let nine: Vec<String> = (0..9).map(|i| format!("space-{i}")).collect();
        assert!(Proposal::validate("Docs", None, None, &nine, &[]).is_err());
        let nine: Vec<String> = (0..9).map(|i| format!("acme/r{i}")).collect();
        assert!(Proposal::validate("Docs", None, None, &[], &nine).is_err());
    }

    #[test]
    fn clipped_cuts_a_foreign_writers_text_to_the_limits() {
        let long = Proposal {
            name: format!("{}\nmore", "n".repeat(80)),
            purpose: Some("p".repeat(300)),
            species: Some("dragon".into()),
            space_ids: (0..20)
                .map(|i| format!("s{i}"))
                .chain(["bad id".into()])
                .collect(),
            github_repos: (0..20)
                .map(|i| format!("o/r{i}"))
                .chain(["nope".into()])
                .collect(),
        }
        .clipped()
        .unwrap();
        assert_eq!(long.name.chars().count(), PROPOSAL_NAME_CHARS + 1);
        assert!(long.name.ends_with('…'));
        assert_eq!(
            long.purpose.as_ref().unwrap().chars().count(),
            PROPOSAL_PURPOSE_CHARS + 1
        );
        assert_eq!(long.species, None);
        assert_eq!(long.space_ids.len(), PROPOSAL_MAX_PICKS);
        assert_eq!(long.github_repos.len(), PROPOSAL_MAX_PICKS);
        assert!(!long.space_ids.iter().any(|id| id.contains(' ')));
        assert_eq!(Proposal::default().clipped(), None);
    }

    #[test]
    fn a_proposal_round_trips_through_the_doc_with_no_text() {
        let proposal = Proposal::validate(
            "Release notes",
            Some("Writes the release notes from merged pull requests every Friday"),
            Some("moth"),
            &ids(&["project"]),
            &ids(&["acme/site"]),
        )
        .unwrap();
        let bare = Proposal::validate("Docs", None, None, &[], &[]).unwrap();
        let doc = SessionDoc::init("bug").unwrap();
        doc.push_message(&proposal.entry("proposal:1", 5, "dev"))
            .unwrap();
        doc.push_message(&bare.entry("proposal:2", 6, "dev"))
            .unwrap();
        let entries = doc.read_entries().unwrap();
        assert_eq!(entries[0].role, MessageRole::System);
        assert_eq!(entries[0].parts, vec![proposal.part("proposal:1")]);
        assert_eq!(Proposal::of(&entries[0].parts[0]), Some(proposal));
        assert_eq!(Proposal::of(&entries[1].parts[0]), Some(bare));
        assert_eq!(entries[0].created_at, 5);
        // An old build folds a kind it doesn't know to its `text`: none is
        // written, so it shows nothing.
        for entry in &entries {
            assert_eq!(crate::schema::doc_part_text(&entry.parts[0]), None);
        }
    }

    #[test]
    fn open_proposals_count_until_the_person_writes() {
        let proposal = Proposal::validate("Docs", None, None, &[], &[]).unwrap();
        let user = SessionMessageEntry {
            id: "u".into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t".into(),
                text: "hi".into(),
            }],
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let reply = SessionMessageEntry {
            role: MessageRole::Assistant,
            ..user.clone()
        };
        let mut entries = vec![proposal.entry("p0", 1, "dev"), user.clone()];
        assert_eq!(recent_open_proposals(&entries), 0);
        entries.push(proposal.entry("p1", 2, "dev"));
        entries.push(reply.clone());
        entries.push(proposal.entry("p2", 3, "dev"));
        assert_eq!(recent_open_proposals(&entries), 2);
        entries.push(proposal.entry("p3", 4, "dev"));
        assert_eq!(recent_open_proposals(&entries), 3);
        entries.push(user);
        assert_eq!(recent_open_proposals(&entries), 0);
        // Only the last 50 entries count.
        let mut long = vec![proposal.entry("old", 1, "dev")];
        long.extend(std::iter::repeat_n(reply.clone(), PROPOSAL_LOOKBACK));
        assert_eq!(recent_open_proposals(&long), 0);

        // A wake is a user-role entry too: the count resets, but the same
        // name stays proposed for the whole lookback.
        assert!(proposed_recently(&entries, " DOCS "));
        assert!(!proposed_recently(&entries, "Release notes"));
        assert!(!proposed_recently(&long, "Docs"));
    }

    /// An older desktop watching a chat on this computer decodes frames with
    /// a strict enum: unless it asked for proposals, it gets an empty text
    /// part in their place, in a reset and in an upsert alike.
    #[test]
    fn a_watcher_that_did_not_ask_gets_no_proposal_kind() {
        use crate::transcript_delta::{TranscriptFrame, TranscriptUpdate, diff_transcript};
        let proposal = Proposal::validate("Docs", Some("Keeps the docs"), None, &[], &[]).unwrap();
        let entry = proposal.entry("p1", 1, "dev");
        assert!(!watcher_knows(&serde_json::json!({ "chatId": "c" })));
        assert!(!watcher_knows(&serde_json::json!({ "knownParts": ["waiting"] })));
        assert!(watcher_knows(
            &serde_json::json!({ "chatId": "c", "knownParts": ["hiveProposal"] })
        ));
        for frame in [
            TranscriptFrame::reset(std::slice::from_ref(&entry)),
            diff_transcript(&[], std::slice::from_ref(&entry)),
        ] {
            let mut value = serde_json::to_value(TranscriptUpdate {
                prompt_suggestion: None,
                frame,
                context_usage: None,
                replay_baseline: None,
            })
            .unwrap();
            assert!(value.to_string().contains("\"kind\":\"hiveProposal\""));
            fold_for_older_watcher(&mut value);
            let text = value.to_string();
            assert!(!text.contains("hiveProposal"), "{text}");
            assert!(!text.contains("Keeps the docs"), "{text}");
            // What a strict, older decoder reads: one empty text part.
            let update: TranscriptUpdate = serde_json::from_value(value).unwrap();
            let entries = match update.frame {
                TranscriptFrame::Reset { reset } => reset,
                TranscriptFrame::Delta { upsert, .. } => {
                    upsert.into_iter().map(|u| u.entry).collect()
                }
            };
            assert_eq!(
                entries[0].parts,
                vec![MessagePart::Text {
                    id: "p1".into(),
                    text: String::new()
                }]
            );
        }
    }
}
