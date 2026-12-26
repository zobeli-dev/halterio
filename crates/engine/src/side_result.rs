//! A side chat's structured result for its parent (Phase 7, O5;
//! `docs/design/agent-orchestration.md` §4).
//!
//! The child's MCP `report_result` calls `ReportSideChatResult` on the
//! child's host, which appends a system entry with one `result` part to the
//! child's doc. The parent reads it from there: `get_chat` and the waits
//! (`crates/mcp`), and the O3 report (`parent_wake.rs`), where it replaces
//! the last reply.
//!
//! Refused for a chat without a parent, so a top-level chat can't fake a
//! child's report, and anywhere but on the chat's host, which owns its doc's
//! messages.

use halterio_doc::{ResultArtifacts, ResultReport};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::DocHost;
use crate::workspace_host::WorkspaceHost;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Params {
    pub chat_id: String,
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub artifacts: Option<ResultArtifacts>,
}

/// Store the result; `{entryId, parentChatId}`, or why it was refused.
pub fn report(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    params: Params,
) -> Result<Value, String> {
    let chat = workspace
        .chat(&params.chat_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("chat {} not found", params.chat_id))?;
    let parent = chat
        .parent_chat_id
        .clone()
        .ok_or("report_result is for side chats: this chat has no parent to report to")?;
    if chat.device_id != doc_host.device_id() {
        return Err("report_result must run on the chat's own device".into());
    }
    let report = ResultReport::validate(
        &params.status,
        &params.summary,
        params.artifacts.unwrap_or_default(),
    )?;
    let handle = doc_host.open(&chat.id).map_err(|e| e.to_string())?;
    let id = format!("result:{}", uuid::Uuid::new_v4());
    let entry = report.entry(
        &id,
        chrono::Utc::now().timestamp_millis(),
        doc_host.device_id(),
    );
    handle
        .doc()
        .push_message(&entry)
        .map_err(|e| e.to_string())?;
    doc_host.persist_fork(&handle).map_err(|e| e.to_string())?;
    tracing::info!(chat = %chat.id, parent = %parent, status = report.status.as_str(), "side chat reported a result");
    Ok(json!({ "entryId": id, "parentChatId": parent }))
}
