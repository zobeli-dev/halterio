//! A bug proposes another bug (docs/design/hive.md §7).
//!
//! The bug's MCP `propose_bug` calls `ProposeHiveBug` on its own engine,
//! which is the bug's host. The host checks the limits and appends a system
//! entry with one `hiveProposal` part to the chat's doc; every device draws
//! it as a card whose button opens the New bug dialog, filled in. Nothing is
//! made here: no session, no row, no turn.

use halterio_doc::hive_proposal::{
    OPEN_PROPOSALS_MAX, Proposal, proposed_recently, recent_open_proposals,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::DocHost;
use crate::workspace_host::WorkspaceHost;

pub const NOT_A_BUG: &str = "Only a bug in the Hive can propose another bug.";
pub const TOO_MANY: &str = "You proposed three bugs the person hasn’t answered yet. Wait for them.";

pub fn name_taken(name: &str) -> String {
    format!("There is already a bug named {name} in the Hive.")
}

pub fn already_proposed(name: &str) -> String {
    format!("You already proposed {name}. Wait for the person to answer.")
}

pub fn unknown_project(id: &str) -> String {
    format!("“{id}” isn’t a project id: use the ids `list_projects` gives.")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Params {
    pub chat_id: String,
    pub name: String,
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default)]
    pub species: Option<String>,
    #[serde(default)]
    pub space_ids: Vec<String>,
    #[serde(default)]
    pub github_repos: Vec<String>,
}

/// Store the proposal in the proposing chat's transcript → `{entryId}`.
pub fn propose(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    params: Params,
) -> Result<Value, String> {
    let chat = workspace
        .chat(&params.chat_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| NOT_A_BUG.to_owned())?;
    // A bug here, or one of its other conversations (H13); only the chat's
    // host writes its messages.
    if chat.device_id != doc_host.device_id()
        || crate::hive_threads::lead_of(workspace, &chat.id).is_none()
    {
        return Err(NOT_A_BUG.into());
    }
    let proposal = Proposal::validate(
        &params.name,
        params.purpose.as_deref(),
        params.species.as_deref(),
        &params.space_ids,
        &params.github_repos,
    )?;
    // Every id `list_projects` gives is a project in this workspace (it
    // syncs the other computers' too): anything else is a name or a guess,
    // which the card would show as "a project on another computer".
    for id in &proposal.space_ids {
        if workspace.space(id).map_err(|e| e.to_string())?.is_none() {
            return Err(unknown_project(id));
        }
    }
    let taken = workspace.hive_bugs().into_iter().any(|bug| {
        workspace
            .chat(&bug.session_id)
            .ok()
            .flatten()
            .and_then(|chat| chat.title)
            .is_some_and(|title| title.trim().to_lowercase() == proposal.name.to_lowercase())
    });
    if taken {
        return Err(name_taken(&proposal.name));
    }
    let handle = doc_host.open(&chat.id).map_err(|e| e.to_string())?;
    let doc = handle.doc();
    let entries = doc.read_entries().map_err(|e| e.to_string())?;
    if recent_open_proposals(&entries) >= OPEN_PROPOSALS_MAX {
        return Err(TOO_MANY.into());
    }
    // The count above resets on every user-role entry, wakes included.
    if proposed_recently(&entries, &proposal.name) {
        return Err(already_proposed(&proposal.name));
    }
    let id = format!("hive-proposal:{}", uuid::Uuid::new_v4());
    let now = chrono::Utc::now().timestamp_millis();
    doc.push_message(&proposal.entry(&id, now, doc_host.device_id()))
        .map_err(|e| e.to_string())?;
    doc_host.persist_fork(&handle).map_err(|e| e.to_string())?;
    tracing::info!(chat = %chat.id, "a bug proposed another bug");
    Ok(json!({ "entryId": id }))
}
