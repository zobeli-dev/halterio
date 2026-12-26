//! What a chat's agent is waiting on (docs/design/waiting.md).
//!
//! The agent's MCP `waiting_on` calls `SetChatWaiting` on the chat's host,
//! which appends a system entry with one `waiting` part to the chat's doc.
//! Every device reads the wait from there (`halterio_doc::current_wait`).
//! The person's Dismiss calls it too, with `ended`, forwarded to the host
//! like the goal's buttons: only the host writes the chat's messages.

use halterio_doc::{WaitingReport, current_wait, waiting_ended_entry};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::DocHost;
use crate::workspace_host::WorkspaceHost;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Params {
    pub chat_id: String,
    /// What the agent waits on; required unless `ended`.
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub needs_you: bool,
    #[serde(default)]
    pub link: Option<String>,
    /// End the chat's wait instead of starting one.
    #[serde(default)]
    pub ended: bool,
}

/// Store the wait, or end the one that is on. `{entryId, waiting}` where
/// `waiting` says whether a wait is on now; `entryId` is null when there was
/// nothing to end.
pub fn set(workspace: &WorkspaceHost, doc_host: &DocHost, params: Params) -> Result<Value, String> {
    let chat = workspace
        .chat(&params.chat_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("chat {} not found", params.chat_id))?;
    if chat.device_id != doc_host.device_id() {
        return Err("a chat's wait is written on the chat's own device".into());
    }
    let report = if params.ended {
        None
    } else {
        Some(WaitingReport::validate(
            params.on.as_deref().unwrap_or_default(),
            params.needs_you,
            params.link.as_deref(),
        )?)
    };
    let handle = doc_host.open(&chat.id).map_err(|e| e.to_string())?;
    let doc = handle.doc();
    let now = chrono::Utc::now().timestamp_millis();
    let id = format!("waiting:{}", uuid::Uuid::new_v4());
    let entry = match &report {
        Some(report) => report.entry(&id, now, doc_host.device_id()),
        None => {
            let entries = doc.read_entries().map_err(|e| e.to_string())?;
            if current_wait(&entries).is_none() {
                return Ok(json!({ "entryId": null, "waiting": false }));
            }
            waiting_ended_entry(&id, now, doc_host.device_id())
        }
    };
    doc.push_message(&entry).map_err(|e| e.to_string())?;
    doc_host.persist_fork(&handle).map_err(|e| e.to_string())?;
    match &report {
        Some(report) => {
            tracing::info!(chat = %chat.id, needs_you = report.needs_you, "agent is waiting")
        }
        None => tracing::info!(chat = %chat.id, "wait ended"),
    }
    Ok(json!({ "entryId": id, "waiting": report.is_some() }))
}

/// End the chat's wait if it still waits `on`: a watcher that goes away
/// (dismissed, expired, its session archived) takes its line with it, but
/// never a wait the agent set after it (DAN-111).
pub fn end_if_on(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    chat_id: &str,
    on: &str,
) -> Result<(), String> {
    let Some(chat) = workspace.chat(chat_id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    if chat.device_id != doc_host.device_id() {
        return Ok(());
    }
    let handle = doc_host.open(&chat.id).map_err(|e| e.to_string())?;
    let entries = handle.doc().read_entries().map_err(|e| e.to_string())?;
    if current_wait(&entries).is_none_or(|wait| wait.on != on) {
        return Ok(());
    }
    set(
        workspace,
        doc_host,
        Params {
            chat_id: chat_id.to_string(),
            on: None,
            needs_you: false,
            link: None,
            ended: true,
        },
    )
    .map(|_| ())
}
