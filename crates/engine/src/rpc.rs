//! EngineRpc — the engine-side `RpcService`: sessions + docs + the workspace-doc
//! entity surface.
//!
//! Methods (feature-inventory §2):
//! - `ListHarnesses` → `[HarnessDescriptor]`
//! - `ListModels {harness, account?, project?, detail?}` → `[Model]` | `ModelList`
//! - `QueueCommand {chatId, command}` → `{commandId}` (durable doc command)
//! - `WatchDocMessages {chatId}` → stream of joined `SessionMessageEntry[]`,
//!   re-emitted on every doc change
//! - `WatchChats` / `WatchDevices` → streams of the workspace doc's entity rows
//! - `WatchSessions` → stream of `Session[]`: this engine's live statuses merged with
//!   remote devices' workspace session rows
//! - `Mutate {op, …}` → `{ok}` — workspace entity mutations (createChat, renameChat,
//!   setChatArchived, deleteChat, renameDevice, removeDevice, markChatSeen, setChatSnooze,
//!   setChatNotifyLevel, setHiveBug, removeHiveBug, setHiveNeeds, setHivePullRequestNews,
//!   setHivePaused, setHivePurpose, setHiveThread, setHiveTidyNotes,
//!   snoozeHiveNeed, saveHiveTemplate, removeHiveTemplate,
//!   adoptIntoCrew, releaseFromCrew,
//!   setSettleOnMerge, setChatSettleOnMerge, setSettleIdleDays, setAutoFixCi,
//!   setChatAutoFixCi, setLimitResume,
//!   setChatLimitResume,
//!   linkChatPullRequest, unlinkChatPullRequest, setChatContinuedTo)
//! - `EngineInfo` → `{deviceId, workspaceScope}` — this runtime's fixed identity
//!   and data boundary (never forwarded)
//! - `LocalDevice` → `{deviceId}` — legacy engine identity (never forwarded)
//! - AuthRpc (feature-inventory §2): `AuthStatus` (stream), `SignIn`/`SignInHeadless` →
//!   `{url}`, `CompleteSignIn {code}`, `SignOut`, `ListOrgs`, `CreateOrg {name}`,
//!   `SelectOrg {organizationId}`
//! - Repos (§3.5): `ListRepos`, `AddRepo {path}`, `CloneRepo {url}`,
//!   `CreateRepo {name, parent?, github?}` (`repo_create`), `ListBranches {repoPath}` (default branch first),
//!   `ListFolders {path?}`, `CreateWorktree {repoPath, branch}`, `DeleteWorktree
//!   {repoPath, worktreePath}`; `WatchCheckoutDiffs` → stream of `CheckoutDiff[]`
//! - Workspace files: lazy directory listing, recursive path search, bounded text
//!   reads, hash-guarded writes, and a checkout-scoped filesystem change stream.
//! - Terminals (§3.4): `OpenTerminal {chatId, cols, rows, cwd?}` → `TerminalSession`,
//!   `SubscribeTerminal {terminalId, afterSeq?}` → stream of `TerminalEvent`
//!   (replay then live tail), `WriteTerminal {terminalId, data}`, `ResizeTerminal`,
//!   `CloseTerminal`. M5 is single-user local: per-user owner checks land with
//!   real multi-account auth in M6.
//! - Agent accounts (§3.7): `ListAgentAccounts {forceUsage?}` →
//!   `AgentAccountsSnapshot`, `ActivateAgentAccount`/`ForgetAgentAccount`
//!   `{harness, accountId}` → snapshot, `StartAgentLogin {harness}` →
//!   `{loginId, url, mode}`, `CompleteAgentLogin {loginId, code}` → snapshot,
//!   `PollAgentLogin {loginId}`, `CancelAgentLogin {loginId}`.
//! - Uploads (§3.7): `UploadChunk {uploadId, data, seq?}`,
//!   `UploadCommit {uploadId, fileName}` → `{path}`,
//!   `ReadAttachmentChunk {path, offset}` → `{name, mimeType, data, nextOffset,
//!   done}` (path-jailed to the uploads dir + workspace-known chat cwds).
//!
//! ## Device-addressed routing (`targetDeviceId`, feature-inventory §2.1)
//!
//! ControlRpc methods are relay-forwardable: params may carry `targetDeviceId`. When it
//! names another device, the call is forwarded verbatim over that device's relay DO via
//! the [`LinkCache`] — the remote engine sees its own id and handles locally, so the
//! forward can never loop. Streaming methods are proxied by re-subscribing remotely and
//! piping items. To make another method device-addressable, nothing per-method is needed
//! beyond listing it in [`forwardable`] (and [`is_stream_method`] if it streams);
//! handlers stay transport-agnostic. This includes the workspace file surface,
//! whose checkout always lives on the routed target device.

mod computer_use;
mod automations;
// Halterio bot tasks (docs/design/halterio-bot.md §11).
mod bot_tasks;
pub(crate) use bot_tasks::DELIVER_REFUSAL as BOT_TASK_RELAY_REFUSAL;
// Security audit 2026-12-05: what an agent's calls may do.
mod agent_gate;
mod design;
mod html;
// Images an agent shows in its chat (`show_image`).
mod shown_images;
// An agent asks the person in a dialog (docs/design/agent-dialogs.md).
mod agent_dialogs;
mod secret_requests;
mod project_env;
mod project_copy;
// Continue on another computer (DAN-130).
mod chat_continuation;
mod computer_agents;
// IM9: connectors (`crate::connectors`).
mod connectors;
mod chat_fork;
mod chat_handoff;
// Programs an agent runs in its chat's terminals (DAN-113).
mod chat_programs;
mod message_search;
mod pull_request_tool;
mod cloud_computer_chat;
mod cloud_computer_delete;
mod session_import;
mod session_trash;
mod storage;
mod hive_crew;
mod hive_outcome;
mod hive_thread;
mod hive_settle;
mod simulators;
mod voice_chat;
mod voice_remote;
mod hive_follow_up;
mod hive_edit;
mod remote_callers;
mod remote_runs;
use async_trait::async_trait;
use base64::Engine as _;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde::Deserialize;
use std::collections::HashSet;
use std::time::Duration;
use tokio::sync::watch;

use halterio_doc::{MessagePart, SessionCommandPayload};
use halterio_proto::{
    AgentEvent, ChatConfig, CreateWorktreeOutcome, EngineInfo, HarnessId, HarnessUpdatePolicy,
    ProjectActionDraft, Space, ToolCall, WorkspaceScope,
};
use halterio_rpc::{
    LinkCache, RpcError, RpcReply, RpcService, capability_errors, methods, parse_params,
};

use crate::agent_accounts::AgentAccounts;
use crate::auth::Auth;
use crate::change_requests::CheckoutChangeRequests;
use crate::diff_sync::CheckoutDiffSync;
use crate::doc_host::DocHost;
use crate::project_actions::ProjectActionsStore;
use crate::registry::HarnessRegistry;
use crate::repos::{Repos, session_home_dir};
use crate::sessions::SessionsEngine;
use crate::source_control::{ChangeRequestError, GitHubCli};
use crate::terminals::Terminals;
use crate::uploads::Uploads;
use crate::workspace_host::WorkspaceHost;

const FILE_SEARCH_RPC_TIMEOUT: Duration = Duration::from_secs(6);
const FILE_SEARCH_FEATURED_PATHS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatParams {
    chat_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListModelsParams {
    harness: HarnessId,
    #[serde(default)]
    force: bool,
    /// The picker was opened: see [`crate::model_discovery::Ask::Opened`].
    #[serde(default)]
    revalidate: bool,
    /// Whose list, and in which shape: [`halterio_proto::model_list`].
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    detail: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHarnessEnabledParams {
    harness: HarnessId,
    enabled: bool,
}

async fn update_harness_enabled(
    registry: &HarnessRegistry,
    harness: HarnessId,
    enabled: bool,
) -> Result<(), RpcError> {
    registry
        .set_enabled(harness, enabled)
        .map_err(RpcError::Failed)?;
    // Turned on, often right after setting it up: ask it anew.
    if enabled {
        crate::model_discovery::credentials_changed(harness);
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HarnessUpdateParams {
    #[serde(default)]
    harness: Option<HarnessId>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DismissHarnessUpdateParams {
    harness: HarnessId,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHarnessUpdatePolicyParams {
    harness: HarnessId,
    policy: HarnessUpdatePolicy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitResumeParams {
    chat_id: String,
    action: halterio_proto::limit_resume::LimitResumeAction,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", tag = "op")]
enum ParentWakeParams {
    #[serde(rename_all = "camelCase")]
    Seen {
        chat_id: String,
        finished_at: Option<i64>,
        /// The Run the wait saw rejected before its turn started.
        #[serde(default)]
        rejected: Option<String>,
        /// The chat whose wait it was (H13); absent from an older server.
        #[serde(default)]
        by: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Report { chat_id: String, report: bool },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandStatusParams {
    chat_id: String,
    command_id: String,
}

/// `GetCommandStatus`: a plain fn, so the dispatch frame stays small.
fn command_status(doc_host: &DocHost, params: serde_json::Value) -> Result<RpcReply, RpcError> {
    let p: CommandStatusParams = parse_params(params)?;
    let handle = doc_host
        .open(&p.chat_id)
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    let commands = handle
        .doc()
        .read_commands()
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    let command = commands.iter().find(|c| c.id == p.command_id);
    RpcReply::value(&serde_json::json!({
        "status": command.map(|c| c.status),
        "resolution": command.and_then(|c| c.resolution.clone()),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueCommandParams {
    chat_id: String,
    command: SessionCommandPayload,
    /// Queued attachments (bytes already committed locally as `pending://`
    /// refs) the engine delivers to a remote host AFTER the command is
    /// durably queued — never as a gate in front of it.
    #[serde(default)]
    transfers: Vec<crate::uploads::AttachmentTransfer>,
    /// The agent that asked, through the MCP server (Mesh, M3).
    #[serde(default)]
    agent_origin: Option<halterio_proto::mesh::AgentOrigin>,
    /// A client-minted command id (signed rows, P4): what `seal` signs.
    #[serde(default)]
    command_id: Option<String>,
    /// The client's seal over `chatId`, `commandId` and `command` exactly
    /// as sent (`halterio_proto::signed_rows`). Kept on the row only for a
    /// caller through the account relay; this engine vouches for the rest.
    #[serde(default)]
    seal: Option<halterio_proto::signed_rows::RowSeal>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayCommandParams {
    chat_id: String,
    /// The full command entry, client-minted id included — the exactly-once
    /// key the host claims in its processed ledger before executing.
    entry: halterio_doc::SessionCommandEntry,
    /// The entry's payload exactly as the sender's doc stores it, and its
    /// seal (signed rows, P4). Older senders send neither.
    #[serde(default)]
    body: Option<serde_json::Value>,
    #[serde(default)]
    seal: Option<halterio_proto::signed_rows::RowSeal>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TakeProjectActionSetupParams {
    chat_id: String,
    command_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueMessageParams {
    chat_id: String,
    text: String,
    #[serde(default)]
    attachments: Vec<String>,
    /// Keep this row visible during the current turn even when the harness
    /// supports mid-turn steering.
    #[serde(default)]
    hold_for_turn_end: bool,
    /// Send later (IM14): epoch millis the host holds the row until.
    #[serde(default)]
    send_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetQueuedMessageTimeParams {
    chat_id: String,
    id: String,
    /// `null` makes it an ordinary queued message again.
    send_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueuedMessageParams {
    chat_id: String,
    id: String,
    /// Present for UpdateQueuedMessage only; empty text deletes the row.
    #[serde(default)]
    text: String,
    /// Present for MoveQueuedMessage only.
    #[serde(default)]
    to_index: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BeginQueuedMessageEditParams {
    chat_id: String,
    id: String,
    editor_device_id: String,
    editor_instance_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenewQueuedMessageEditParams {
    chat_id: String,
    id: String,
    lease_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum FinishQueuedMessageEditAction {
    Commit,
    Cancel,
    Discard,
    ReleaseUnchanged,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FinishQueuedMessageEditParams {
    chat_id: String,
    id: String,
    lease_id: String,
    action: FinishQueuedMessageEditAction,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    expected_text_hash: Option<String>,
    #[serde(default)]
    attachments: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoPathParams {
    /// `repoPath` per §3.5 (the §2.1 shorthand `repo` is accepted as an alias).
    #[serde(alias = "repo")]
    repo_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutChangeRequestParams {
    cwd: String,
    #[serde(default)]
    branch: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchRefParams {
    /// The checkout to switch — a session's cwd (main folder or worktree).
    repo_path: String,
    ref_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateWorktreeParams {
    #[serde(alias = "repo")]
    repo_path: String,
    branch: String,
    #[serde(default)]
    space_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteWorktreeParams {
    #[serde(alias = "repo")]
    repo_path: String,
    #[serde(alias = "path")]
    worktree_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscardWorkingTreeParams {
    chat_id: String,
    checkout_id: String,
    expected_checksum: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListProjectActionsParams {
    space_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpsertProjectActionParams {
    space_id: String,
    #[serde(default)]
    action_id: Option<String>,
    action: ProjectActionDraft,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteProjectActionParams {
    space_id: String,
    action_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunProjectActionParams {
    space_id: String,
    chat_id: String,
    action_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListFoldersParams {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileSearchParams {
    query: String,
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    /// Existing linked worktree selected for a new chat. The engine accepts it
    /// only after verifying it against the space repository's worktree list.
    #[serde(default)]
    path: Option<String>,
}

fn tool_file_path(call: &ToolCall) -> Option<&str> {
    match call {
        ToolCall::ReadFile { path }
        | ToolCall::WriteFile { path, .. }
        | ToolCall::EditFile { path, .. } => Some(path),
        ToolCall::ApplyPatch { path } | ToolCall::Search { path, .. } => path.as_deref(),
        ToolCall::Exec { .. }
        | ToolCall::Glob { .. }
        | ToolCall::WebFetch { .. }
        | ToolCall::WebSearch { .. }
        | ToolCall::Todo { .. }
        | ToolCall::Mcp { .. }
        | ToolCall::Unknown { .. } => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenTerminalParams {
    chat_id: String,
    cols: u16,
    rows: u16,
    /// Explicit working directory (new-chat canvas: the selected project
    /// folder, or `~`). When omitted, the chat row's cwd is used, then the
    /// space named by a `space-canvas:{spaceId}` chat id.
    #[serde(default)]
    cwd: Option<String>,
}

/// Matches the UI canvas panel key (`AppState::panel_session_key`).
const CANVAS_TERMINAL_PREFIX: &str = "space-canvas:";

/// A cwd the user (or a project-less chat) meant as "host home", not a folder.
fn meaningful_cwd(cwd: Option<String>) -> Option<String> {
    cwd.filter(|cwd| {
        let trimmed = cwd.trim();
        !trimmed.is_empty() && trimmed != "~"
    })
}

/// Space id encoded in a new-chat canvas terminal key, if any.
fn canvas_space_id(chat_id: &str) -> Option<&str> {
    chat_id
        .strip_prefix(CANVAS_TERMINAL_PREFIX)
        .filter(|id| !id.is_empty())
}

/// Resolve the PTY cwd: a real explicit path wins, then the chat row, then
/// the project folder named by `space-canvas:{spaceId}`, then `~`.
/// The portable `~` marker is a fallback, not an override — otherwise a
/// canvas OpenTerminal that still says `~` (spaces watch not landed in the
/// UI) would ignore the selected project encoded in `chatId`.
fn resolve_open_terminal_cwd(
    explicit: Option<String>,
    chat_cwd: Option<String>,
    space_cwd: Option<String>,
    scratch_root: &std::path::Path,
) -> Result<String, String> {
    let raw = meaningful_cwd(explicit)
        .or_else(|| meaningful_cwd(chat_cwd))
        .or_else(|| meaningful_cwd(space_cwd))
        .unwrap_or_else(|| "~".to_string());
    crate::repos::resolve_chat_cwd(&raw, scratch_root)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalIdParams {
    terminal_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscribeTerminalParams {
    terminal_id: String,
    #[serde(default)]
    after_seq: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteTerminalParams {
    terminal_id: String,
    /// Base64 input bytes (plain UTF-8 accepted leniently).
    data: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeTerminalParams {
    terminal_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListAgentAccountsParams {
    #[serde(default)]
    force_usage: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAccountParams {
    harness: HarnessId,
    account_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectAccountParams {
    project: String,
    harness: HarnessId,
    #[serde(default)]
    account_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartAgentLoginParams {
    harness: HarnessId,
    /// Stamped by the requesting engine when it forwards the start: the
    /// device whose browser finishes the sign-in. The login's callback port
    /// is served over P2P to that device alone.
    #[serde(default)]
    requester_device_id: Option<String>,
    /// For agents that keep a login per model provider (OpenCode, Pi,
    /// Hermes): which provider to sign in to; `None` = the agent's default.
    #[serde(default)]
    provider: Option<String>,
    /// Sign this account row in again instead of adding one (Claude Code:
    /// the CLI signs in into that account's own config home).
    #[serde(default)]
    account_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginIdParams {
    login_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteAgentLoginParams {
    login_id: String,
    code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadChunkParams {
    upload_id: String,
    /// Base64 payload chunk.
    data: String,
    #[serde(default)]
    seq: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadCommitParams {
    upload_id: String,
    file_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadAttachmentChunkParams {
    path: String,
    #[serde(default)]
    offset: u64,
}

const _: () = assert!(halterio_proto::VISUAL_MAX_BYTES == halterio_visual::MAX_SCRIPT_BYTES);
const _: () = assert!(halterio_proto::VISUAL_MAX_ASSETS == halterio_visual::assets::MAX_ASSETS);
const _: () = assert!(halterio_proto::VISUAL_MAX_ASSET_BYTES == halterio_visual::assets::MAX_ASSET_BYTES);
const _: () =
    assert!(halterio_proto::VISUAL_MAX_TOTAL_ASSET_BYTES == halterio_visual::assets::MAX_TOTAL_ASSET_BYTES);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishVisualParams {
    chat_id: String,
    title: String,
    script: String,
    /// Files the script uses, base64 by name.
    #[serde(default)]
    assets: std::collections::BTreeMap<String, String>,
}

fn no_turn_for_visual() -> RpcError {
    RpcError::Failed(
        "This chat has no running turn on this device; show_visual only works from inside a turn.".into(),
    )
}

/// Decode and bound a visual's assets.
fn decode_visual_assets(
    assets: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<(String, Vec<u8>)>, RpcError> {
    use base64::Engine as _;
    use halterio_visual::assets::{MAX_ASSET_BYTES, MAX_ASSETS, MAX_TOTAL_ASSET_BYTES, valid_name};
    if assets.len() > MAX_ASSETS {
        return Err(RpcError::BadParams(format!(
            "a visual takes at most {MAX_ASSETS} assets"
        )));
    }
    let mut total = 0;
    let mut out = Vec::with_capacity(assets.len());
    let mut seen = std::collections::HashSet::new();
    for (name, data) in assets {
        if !valid_name(name) {
            return Err(RpcError::BadParams(format!(
                "asset name '{name}' must be a plain file name"
            )));
        }
        // Stored as files, and file systems often ignore case.
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(RpcError::BadParams(format!(
                "asset names must differ by more than case ('{name}')"
            )));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| RpcError::BadParams(format!("asset '{name}' is not base64: {e}")))?;
        total += bytes.len();
        if bytes.len() > MAX_ASSET_BYTES || total > MAX_TOTAL_ASSET_BYTES {
            return Err(RpcError::BadParams(format!(
                "asset '{name}' is too large ({} MB each, {} MB together)",
                MAX_ASSET_BYTES / (1024 * 1024),
                MAX_TOTAL_ASSET_BYTES / (1024 * 1024)
            )));
        }
        out.push((name.clone(), bytes));
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchToolBlobParams {
    /// Doc-resident sidecar ref (`{chatId}/{partId}` or `…​.diff`).
    blob_ref: String,
}

/// Where a Cloud chat runs: its session device and that machine's checkout.
struct CloudHost {
    device_id: String,
    cwd: Option<String>,
    /// The edge wrote the chat's row (a delegate started from a Cloud
    /// machine, which may only write rows it hosts).
    row_written: bool,
}

/// The Mutate surface (feature-inventory §2 DataRpc), tagged by `op`.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum MutateParams {
    #[serde(rename_all = "camelCase")]
    CreateChat {
        chat_id: String,
        /// The project the chat is created in — fixes host device + base cwd.
        /// `None` mints a project-less chat: `deviceId` picks the host and the
        /// cwd defaults to `~` (expanded on the host at run time).
        #[serde(default)]
        space_id: Option<String>,
        /// Host device for a project-less chat; ignored when `spaceId` is set.
        #[serde(default)]
        device_id: Option<String>,
        #[serde(default)]
        config: Option<ChatConfig>,
        /// The picked ref, named on the row from the first frame (the footer
        /// read "Select ref" until the diff reconciler stamped it).
        #[serde(default)]
        branch: Option<String>,
        /// Cwd override (isolated-worktree path); default = the space's folder.
        #[serde(default)]
        cwd: Option<String>,
        /// The chat whose agent is creating this one (Halterio MCP); recorded
        /// on the row as `parentChatId` for orchestration trees.
        #[serde(default)]
        parent_chat_id: Option<String>,
        /// Run on Cloud (the checkout picker's Cloud): the chat gets its own
        /// Cloud machine, cloning the project's GitHub repository.
        #[serde(default)]
        cloud: bool,
    },
    /// Create a space (device + folder pair). Idempotent by id; a live
    /// duplicate `(deviceId, path)` no-ops. `gitDetected` is seeded from the
    /// picker's FolderEntry — the owning device's SpacesSync re-verifies.
    #[serde(rename_all = "camelCase")]
    CreateSpace {
        space_id: String,
        device_id: String,
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        git_detected: bool,
        /// A Cloud project (`deviceId` the logical Cloud device): the GitHub
        /// repository (`owner/name`) its sessions clone. Ignored elsewhere —
        /// a device stamps its own folders.
        #[serde(default)]
        github_repo: Option<String>,
    },
    /// LWW display-name set; `name: None` clears back to basename(path).
    #[serde(rename_all = "camelCase")]
    RenameSpace {
        space_id: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// Hard delete: cascades to every chat (and session row) in the space.
    /// Live runs hosted here are interrupted best-effort.
    #[serde(rename_all = "camelCase")]
    DeleteSpace { space_id: String },
    #[serde(rename_all = "camelCase")]
    RenameChat { chat_id: String, title: String },
    /// Set the chat's checkout branch label — the sidebar's
    /// "project · branch" sub-line.
    #[serde(rename_all = "camelCase")]
    SetChatBranch { chat_id: String, branch: String },
    /// Retarget a chat onto another folder — mid-session switch to an
    /// EXISTING worktree (the picked ref's checkout). Next run starts a
    /// fresh harness conversation there (resume is cwd-scoped).
    #[serde(rename_all = "camelCase")]
    SetChatCwd { chat_id: String, cwd: String },
    /// Backdate a chat's activity timestamps (epoch ms) — the sidebar's
    /// relative-time column. Used by tooling/seeds; the doc fold sets these on
    /// real message traffic.
    #[serde(rename_all = "camelCase")]
    SetChatActivity {
        chat_id: String,
        #[serde(default)]
        last_message_at: Option<i64>,
        #[serde(default)]
        created_at: Option<i64>,
    },
    /// Re-home a chat to another device (tooling/seeds; device migration later).
    #[serde(rename_all = "camelCase")]
    SetChatHost { chat_id: String, device_id: String },
    #[serde(rename_all = "camelCase")]
    SetChatArchived { chat_id: String, archived: bool },
    /// Change one pin without replacing another device's edits.
    #[serde(rename_all = "camelCase")]
    ChangeSidebarPin {
        change: halterio_proto::SidebarPinChange,
    },
    /// Full-config replace on the chat row (halterio `SetChatConfig`): the
    /// composer's mid-session model / reasoning / options changes, LWW-synced
    /// so they survive restarts and reach every device.
    #[serde(rename_all = "camelCase")]
    SetChatConfig { chat_id: String, config: ChatConfig },
    /// Tombstone: removes the chats-map row; the session doc remains.
    #[serde(rename_all = "camelCase")]
    DeleteChat { chat_id: String },
    /// Move a session to Recently deleted (`rpc/session_trash.rs`).
    #[serde(rename_all = "camelCase")]
    TrashChat { chat_id: String },
    /// Bring a session back from Recently deleted.
    #[serde(rename_all = "camelCase")]
    RestoreChat { chat_id: String },
    /// Remove a session from Recently deleted for good; no `chatId` empties it.
    #[serde(rename_all = "camelCase")]
    PurgeChat {
        #[serde(default)]
        chat_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    RenameDevice { device_id: String, name: String },
    /// Tombstone another device's row (a stale install). It comes back if
    /// that device boots again. This device's own row is refused.
    #[serde(rename_all = "camelCase")]
    RemoveDevice { device_id: String },
    /// Mesh switches (docs/design/mesh.md, M3): the account-wide `agents`,
    /// and/or one device's `takesWork`. Any device may write either.
    #[serde(rename_all = "camelCase")]
    SetMesh {
        #[serde(default)]
        agents: Option<bool>,
        #[serde(default)]
        device_id: Option<String>,
        #[serde(default)]
        takes_work: Option<bool>,
    },
    /// Where a session's work went on (DAN-130), or that line dismissed:
    /// the whole link with `dismissedAt`.
    #[serde(rename_all = "camelCase")]
    SetChatContinuedTo {
        chat_id: String,
        to: halterio_proto::ChatLink,
    },
    /// Hide a session from the active list until `until` (epoch ms); `None`
    /// wakes it now (docs/design/inbox.md, T1).
    #[serde(rename_all = "camelCase")]
    SetChatSnooze {
        chat_id: String,
        #[serde(default)]
        until: Option<i64>,
    },
    /// The notification level of one or more sessions (IM15,
    /// docs/design/inbox.md): `all`, `needsYou` or `muted`.
    #[serde(rename_all = "camelCase")]
    SetChatNotifyLevel {
        chat_ids: Vec<String>,
        level: halterio_proto::notify_level::NotifyLevel,
    },
    /// Put a session in the Hive, or change the bug it already is
    /// (docs/design/hive.md): its face, and the other projects and GitHub
    /// repositories it works in.
    #[serde(rename_all = "camelCase")]
    SetHiveBug {
        chat_id: String,
        species: halterio_proto::hive::Species,
        #[serde(default)]
        space_ids: Vec<String>,
        #[serde(default)]
        github_repos: Vec<String>,
        /// What it is for (H6). Missing leaves it as it is, so an app that
        /// doesn't know the field never wipes it; blank clears it.
        #[serde(default)]
        purpose: Option<String>,
        /// The colour of its face (H18), in whole degrees; -1 is the
        /// species' own. Missing leaves it as it is.
        #[serde(default)]
        hue: Option<i64>,
        /// The template a new bug was made from (H7), and the time zone of
        /// the computer that made it. Written once: a row that has one keeps
        /// it. Its host seeds the home and proposes its timer from them.
        #[serde(default)]
        template: Option<String>,
        #[serde(default)]
        template_tz: Option<String>,
        /// Sent on to the bug's host when this account's row wasn't in the
        /// Hive (`hive_follow_up`): a leave the host may have missed came
        /// first, so its row starts as a new bug's.
        #[serde(default)]
        rejoin: bool,
    },
    /// Take a session out of the Hive. The session stays.
    #[serde(rename_all = "camelCase")]
    RemoveHiveBug { chat_id: String },
    /// Whether news about a bug's crew's pull requests wakes it (H4,
    /// `crate::hive_wake`).
    #[serde(rename_all = "camelCase")]
    SetHivePullRequestNews { chat_id: String, on: bool },
    /// Pause a bug or resume it (H11, `crate::hive_pause`).
    #[serde(rename_all = "camelCase")]
    SetHivePaused { chat_id: String, paused: bool },
    /// Whether a bug's host tidies its notes some nights (H14,
    /// `crate::hive_upkeep`). Off unless the person turns it on.
    #[serde(rename_all = "camelCase")]
    SetHiveTidyNotes { chat_id: String, on: bool },
    /// What a bug is for (H6), and only that: its lead's Halterio server
    /// saves it (`hive_file purpose`). Blank clears it.
    #[serde(rename_all = "camelCase")]
    SetHivePurpose {
        chat_id: String,
        #[serde(default)]
        purpose: String,
    },
    /// Take an existing top-level session into a bug's crew (H4,
    /// `rpc/hive_crew.rs`).
    #[serde(rename_all = "camelCase")]
    AdoptIntoCrew { chat_id: String, bug_chat_id: String },
    /// Release a crew session: it is a top-level session again. With
    /// `bugChatId`, only from that bug's crew.
    #[serde(rename_all = "camelCase")]
    ReleaseFromCrew {
        chat_id: String,
        #[serde(default)]
        bug_chat_id: Option<String>,
    },
    /// Make a top-level session one of a bug's other conversations (H13,
    /// `crate::hive_threads`). For life: there is no op to undo it.
    #[serde(rename_all = "camelCase")]
    SetHiveThread { chat_id: String, bug_chat_id: String },
    /// Put off one of a bug's "Needs you" lines (H19): until `untilMs`, with
    /// none until its words change, or bring it back with `restore`. This
    /// account's view of the line; the bug's digest keeps it.
    #[serde(rename_all = "camelCase")]
    SnoozeHiveNeed {
        chat_id: String,
        item: String,
        #[serde(default)]
        until_ms: Option<i64>,
        #[serde(default)]
        restore: bool,
    },
    /// Keep a template of the person's own (H18), or save it again.
    #[serde(rename_all = "camelCase")]
    SaveHiveTemplate {
        id: String,
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        purpose: String,
        #[serde(default)]
        rules: Vec<String>,
        #[serde(default)]
        crew: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    RemoveHiveTemplate { id: String },
    /// What a bug's digest says needs the person, published by its host
    /// when the digest changes (`crate::hive`, docs/design/hive.md §5).
    #[serde(rename_all = "camelCase")]
    SetHiveNeeds {
        chat_id: String,
        #[serde(default)]
        needs: Vec<String>,
    },
    /// Settle sessions when their pull request merges: the account's switch
    /// (docs/design/inbox.md, T3).
    #[serde(rename_all = "camelCase")]
    SetSettleOnMerge { on: bool },
    /// One session's own answer to that switch.
    #[serde(rename_all = "camelCase")]
    SetChatSettleOnMerge { chat_id: String, on: bool },
    /// Settle sessions untouched for this many days, 0 for off (T4).
    #[serde(rename_all = "camelCase")]
    SetSettleIdleDays { days: u32 },
    /// "Fix failing checks" for pull requests linked from now on (IM4).
    #[serde(rename_all = "camelCase")]
    SetAutoFixCi { on: bool },
    /// One pull request's own switch. Turning it on again resumes a paused
    /// one with a fresh count.
    #[serde(rename_all = "camelCase")]
    SetChatAutoFixCi { chat_id: String, url: String, on: bool },
    /// Resume turns after a plan limit: the account's switch (Q8).
    #[serde(rename_all = "camelCase")]
    SetLimitResume { on: bool },
    /// One session's own answer to that switch.
    #[serde(rename_all = "camelCase")]
    SetChatLimitResume { chat_id: String, on: bool },
    /// Retry turns that fail on provider errors: the account's switch (IM20).
    #[serde(rename_all = "camelCase")]
    SetTurnRetry { on: bool },
    /// Suggest the next prompt after a turn: the account's switch.
    #[serde(rename_all = "camelCase")]
    SetPromptSuggestions { on: bool },
    /// Attach a pull request to a session (docs/design/inbox.md). `by_agent`
    /// marks the `link_pull_request` tool; otherwise a person linked it.
    #[serde(rename_all = "camelCase")]
    LinkChatPullRequest {
        chat_id: String,
        url: String,
        #[serde(default)]
        by_agent: bool,
    },
    /// Detach a pull request from a session; it won't link itself again.
    #[serde(rename_all = "camelCase")]
    UnlinkChatPullRequest { chat_id: String, url: String },
    /// Synced seen marker (LWW + monotonic guard): clears the "completed"
    /// badge on every device. `at` is epoch ms; default = now.
    #[serde(rename_all = "camelCase")]
    MarkChatSeen {
        chat_id: String,
        #[serde(default)]
        at: Option<i64>,
    },
}

#[derive(Clone)]
pub struct EngineRpc {
    voice: crate::voice::VoiceManager,
    sessions: SessionsEngine,
    doc_host: DocHost,
    workspace: WorkspaceHost,
    registry: std::sync::Arc<HarnessRegistry>,
    repos: Repos,
    workspace_files: crate::WorkspaceFiles,
    terminals: Terminals,
    project_actions: ProjectActionsStore,
    automations: Option<crate::Automations>,
    secret_requests: Option<crate::secret_requests::SecretRequests>,
    bot_tasks: Option<crate::bot_tasks::BotTasks>,
    /// IM17: project variables and `.worktreeinclude` (`rpc/project_env.rs`).
    worktree_env: Option<crate::worktree_env::WorktreeEnv>,
    /// Halterio: customizations (docs/customizations.md).
    customizations: Option<crate::customizations::Customizations>,
    /// IM2: this computer's keep-awake setting.
    keep_awake: Option<crate::keep_awake::KeepAwake>,
    /// Cloud sandboxes: the host's manager and the sandbox side
    /// (docs/design/cloud-sandboxes.md).
    cloud_sandboxes: Option<crate::cloud_sandbox::CloudSandboxes>,
    sandbox_side: Option<crate::cloud_sandbox::side::SandboxSide>,
    /// Phone voice mode (`crate::transcribe`).
    transcriber: Option<crate::transcribe::Transcriber>,
    /// IM9: MCP servers every new session here gets (`rpc/connectors.rs`).
    connectors: Option<crate::connectors::Connectors>,
    parent_wake: Option<crate::parent_wake::ParentWake>,
    hive_outcomes: Option<crate::hive_outcome::HiveOutcomes>,
    agent_dialogs: Option<crate::agent_dialogs::AgentDialogs>,
    /// DAN-130: sessions that go on here, and those this engine sends on
    /// (`rpc/chat_continuation.rs`).
    continuations: Option<(
        crate::chat_continuation::target::ContinuationTarget,
        std::sync::Arc<crate::chat_continuation::attempts::Attempts>,
    )>,
    /// This device's `ui-settings.json`, for the delegation limits (O7).
    ui_settings: Option<std::path::PathBuf>,
    previews: Option<halterio_preview::PreviewService>,
    change_requests: CheckoutChangeRequests,
    github: GitHubCli,
    diff_sync: CheckoutDiffSync,
    uploads: Uploads,
    agent_accounts: AgentAccounts,
    auth: Option<Auth>,
    links: Option<std::sync::Arc<LinkCache>>,
    updater: Option<halterio_update::Updater>,
    harness_updates: Option<crate::harness_updates::HarnessUpdateCoordinator>,
    local_import: Option<crate::local_import::LocalImporter>,
    /// Cloud runner only: vault grants (ListGithubRepos, credentialed CloneRepo).
    credentials: Option<crate::credentials::CredentialBroker>,
    /// Viewports' window focus, for desktop banners.
    viewport_focus: crate::desktop_notify::ViewportFocus,
    /// Direct Link host management (IPC only; absent on the service paired
    /// devices are served).
    remote: Option<std::sync::Arc<crate::remote_host::RemoteAccess>>,
    /// Who is paired, for the service paired devices get: it has no
    /// `remote` and can't manage it. Weak, as remote access holds the service.
    pairings: std::sync::Weak<crate::remote_host::RemoteAccess>,
    /// Direct Link hosts this engine paired with: their rows join the views,
    /// and calls addressed to them go over the link. The IPC service sees
    /// them all; the one paired devices are served sees only the WSL distros
    /// it relays for them (docs/design/wsl.md §2.9).
    peers: Option<crate::remote_peers::PeerView>,
    /// WSL distros' engines (IPC only).
    wsl: Option<std::sync::Arc<crate::wsl::WslHosts>>,
    engine_info: EngineInfo,
}

impl EngineRpc {
    /// What Discard and the Q9 commit RPCs check and act through.
    fn commit_context(&self) -> crate::commit_checkout::CommitContext<'_> {
        crate::commit_checkout::CommitContext {
            workspace: &self.workspace,
            repos: &self.repos,
            sessions: &self.sessions,
            diff_sync: &self.diff_sync,
            registry: &self.registry,
            device_id: self.doc_host.device_id(),
        }
    }

    #[allow(clippy::too_many_arguments)] // engine assembly seam, not a public API
    pub fn new(
        sessions: SessionsEngine,
        doc_host: DocHost,
        workspace: WorkspaceHost,
        registry: std::sync::Arc<HarnessRegistry>,
        repos: Repos,
        workspace_files: crate::WorkspaceFiles,
        terminals: Terminals,
        project_actions: ProjectActionsStore,
        change_requests: CheckoutChangeRequests,
        diff_sync: CheckoutDiffSync,
        uploads: Uploads,
        agent_accounts: AgentAccounts,
        workspace_scope: WorkspaceScope,
    ) -> Self {
        sessions.track_terminal_activity(terminals.clone(), workspace.clone());
        // A worktree's programs end before it goes (DAN-113): on Windows a
        // running process keeps its folder locked.
        {
            let terminals = terminals.clone();
            repos.set_before_worktree_removal(std::sync::Arc::new(move |folder| {
                terminals.end_programs_under(folder)
            }));
        }
        let engine_info = EngineInfo {
            device_id: doc_host.device_id().to_string(),
            workspace_scope,
            version: Some(env!("CARGO_PKG_VERSION").into()),
            cursor_sdk_version: Some(halterio_harness::CursorHarness::sdk_version().into()),
            capabilities: {
                let mut capabilities = halterio_proto::capabilities::current();
                if crate::desktop_notify::enabled() {
                    capabilities
                        .push(halterio_proto::capabilities::DESKTOP_NOTIFICATIONS_V1.to_string());
                }
                capabilities
            },
        };
        let github = GitHubCli::new().with_store(repos.data_dir());
        Self {
            voice: sessions.voice_manager(),
            sessions,
            doc_host,
            workspace,
            registry,
            repos,
            workspace_files,
            terminals,
            project_actions,
            automations: None,
            secret_requests: None,
            bot_tasks: None,
            worktree_env: None,
            customizations: None,
            keep_awake: None,
            cloud_sandboxes: None,
            sandbox_side: None,
            transcriber: None,
            connectors: None,
            parent_wake: None,
            hive_outcomes: None,
            agent_dialogs: None,
            continuations: None,
            ui_settings: None,
            previews: None,
            change_requests,
            github,
            diff_sync,
            uploads,
            agent_accounts,
            auth: None,
            links: None,
            updater: None,
            harness_updates: None,
            local_import: None,
            credentials: None,
            viewport_focus: Default::default(),
            remote: None,
            pairings: std::sync::Weak::new(),
            peers: None,
            wsl: None,
            engine_info,
        }
    }

    pub fn with_secret_requests(
        mut self,
        requests: crate::secret_requests::SecretRequests,
    ) -> Self {
        self.secret_requests = Some(requests);
        self
    }

    pub fn with_bot_tasks(mut self, tasks: crate::bot_tasks::BotTasks) -> Self {
        self.bot_tasks = Some(tasks);
        self
    }

    pub fn with_worktree_env(mut self, env: crate::worktree_env::WorktreeEnv) -> Self {
        self.worktree_env = Some(env);
        self
    }

    pub fn with_customizations(
        mut self,
        customizations: crate::customizations::Customizations,
    ) -> Self {
        self.customizations = Some(customizations);
        let capability = halterio_proto::capabilities::CUSTOMIZATIONS_V1;
        if !self.engine_info.supports(capability) {
            self.engine_info.capabilities.push(capability.to_string());
        }
        self
    }

    pub fn with_transcriber(mut self, transcriber: crate::transcribe::Transcriber) -> Self {
        self.transcriber = Some(transcriber);
        self
    }

    pub fn with_keep_awake(mut self, keep_awake: crate::keep_awake::KeepAwake) -> Self {
        self.keep_awake = Some(keep_awake);
        self
    }

    pub fn with_cloud_sandboxes(
        mut self,
        sandboxes: crate::cloud_sandbox::CloudSandboxes,
        side: crate::cloud_sandbox::side::SandboxSide,
    ) -> Self {
        self.cloud_sandboxes = Some(sandboxes);
        self.sandbox_side = Some(side);
        self
    }

    pub fn with_connectors(mut self, connectors: crate::connectors::Connectors) -> Self {
        self.connectors = Some(connectors);
        self
    }

    pub fn with_automations(mut self, automations: crate::Automations) -> Self {
        self.automations = Some(automations);
        self
    }

    pub fn with_parent_wake(mut self, parent_wake: crate::parent_wake::ParentWake) -> Self {
        self.parent_wake = Some(parent_wake);
        self
    }

    pub fn with_hive_outcomes(mut self, outcomes: crate::hive_outcome::HiveOutcomes) -> Self {
        self.hive_outcomes = Some(outcomes);
        self
    }

    pub fn with_agent_dialogs(mut self, dialogs: crate::agent_dialogs::AgentDialogs) -> Self {
        self.agent_dialogs = Some(dialogs);
        self
    }

    /// Where the app keeps this device's settings (`ui-settings.json`).
    pub fn with_ui_settings(mut self, path: std::path::PathBuf) -> Self {
        self.ui_settings = Some(path);
        self
    }

    /// O7: why a chat under `parent`, made for the agent of `origin`, would
    /// be too deep (`crate::delegation`). Chats on paired hosts count too.
    fn delegation_refusal(&self, parent: Option<&str>, origin: Option<&str>) -> Result<(), RpcError> {
        let settings = crate::delegation::settings(self.ui_settings.as_deref());
        let overlay = self.peers.as_ref().map(|p| p.overlay());
        let chat = |id: &str| {
            self.workspace.chat(id).ok().flatten().or_else(|| {
                overlay
                    .as_ref()
                    .and_then(|o| o.chats.iter().find(|c| c.id == id).cloned())
            })
        };
        match crate::delegation::refusal(&settings, parent, origin, &chat) {
            Some(refusal) => Err(RpcError::Failed(refusal)),
            None => Ok(()),
        }
    }

    pub fn with_remote(mut self, remote: std::sync::Arc<crate::remote_host::RemoteAccess>) -> Self {
        self.remote = Some(remote);
        for capability in [
            halterio_proto::capabilities::REMOTE_LINK_V1,
            halterio_proto::capabilities::ACCOUNT_LOCK_V1,
        ] {
            if !self.engine_info.supports(capability) {
                self.engine_info.capabilities.push(capability.to_string());
            }
        }
        self
    }

    /// Let this service look up who a paired caller is, and nothing else.
    pub(crate) fn with_pairings(
        mut self,
        remote: &std::sync::Arc<crate::remote_host::RemoteAccess>,
    ) -> Self {
        self.pairings = std::sync::Arc::downgrade(remote);
        self
    }

    pub fn with_peers(mut self, peers: std::sync::Arc<crate::remote_peers::RemotePeers>) -> Self {
        self.peers = Some(crate::remote_peers::PeerView::all(peers));
        self
    }

    /// For the service paired devices get: the hosts this engine relays for
    /// them (its WSL distros) join the views and take their calls.
    pub fn with_relayed_peers(
        mut self,
        peers: std::sync::Arc<crate::remote_peers::RemotePeers>,
    ) -> Self {
        self.peers = Some(crate::remote_peers::PeerView::relayed(peers));
        self
    }

    /// For the service paired devices holding `cloud` get
    /// (docs/design/remote-control.md §5.3a): [`Self::with_relayed_peers`],
    /// and this engine's Cloud computers join the views and take their calls.
    pub fn with_relayed_cloud_peers(
        mut self,
        peers: std::sync::Arc<crate::remote_peers::RemotePeers>,
    ) -> Self {
        self.peers = Some(crate::remote_peers::PeerView::relayed_cloud(peers));
        self
    }

    pub fn with_wsl(mut self, wsl: std::sync::Arc<crate::wsl::WslHosts>) -> Self {
        self.wsl = Some(wsl);
        self
    }

    /// `rx` with the paired hosts' `pick` rows merged in ([`crate::remote_peers::merged_watch`]).
    fn with_overlay<T>(
        &self,
        rx: watch::Receiver<Vec<T>>,
        pick: fn(&crate::remote_peers::Overlay) -> &Vec<T>,
        id: fn(&T) -> &str,
    ) -> watch::Receiver<Vec<T>>
    where
        T: Clone + PartialEq + Send + Sync + 'static,
    {
        match &self.peers {
            Some(peers) => crate::remote_peers::merged_watch(rx, peers.watch_overlay(), pick, id),
            None => rx,
        }
    }

    /// Mesh (docs/design/mesh.md, M3): refuse an agent's call that would start
    /// work on another device when the person turned that off. Creating a
    /// chat there, or sending it a prompt or a queued message.
    fn mesh_gate(&self, method: &str, params: &serde_json::Value) -> Result<(), RpcError> {
        let Some(agent_device) = params
            .pointer("/agentOrigin/deviceId")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(());
        };
        let text = |name: &str| params.get(name).and_then(serde_json::Value::as_str);
        let chat_device = || -> Option<String> {
            if let Some(target) = text("targetDeviceId") {
                return Some(target.to_string());
            }
            let chat_id = text("chatId")?;
            match self.workspace.chat(chat_id).ok().flatten() {
                Some(chat) => Some(chat.device_id),
                None => self.peers.as_ref()?.chat_host(chat_id),
            }
        };
        let target = match method {
            methods::MUTATE if text("op") == Some("createChat") => {
                if params.get("cloud").and_then(serde_json::Value::as_bool) == Some(true) {
                    return Ok(());
                }
                text("deviceId").map(str::to_string)
            }
            methods::QUEUE_COMMAND => {
                let prompt = matches!(
                    params.pointer("/command/kind").and_then(serde_json::Value::as_str),
                    Some("run" | "steer")
                );
                if !prompt {
                    return Ok(());
                }
                chat_device()
            }
            methods::QUEUE_MESSAGE => chat_device(),
            _ => return Ok(()),
        };
        let Some(target) = target else {
            return Ok(());
        };
        // Cloud machines aren't the person's devices.
        if target == agent_device || halterio_proto::is_cloud_device(&target, "") {
            return Ok(());
        }
        let name = self
            .workspace
            .read_devices()
            .unwrap_or_default()
            .into_iter()
            .chain(
                self.peers
                    .as_ref()
                    .map(|p| p.overlay().devices.clone())
                    .unwrap_or_default(),
            )
            .find(|d| d.id == target)
            .map_or_else(|| target.chars().take(8).collect(), |d| d.name);
        match self.workspace.mesh_settings().refusal(&target, &name) {
            Some(refusal) => Err(RpcError::Failed(refusal)),
            None => Ok(()),
        }
    }

    /// A `Mutate` on a paired host's rows runs on that host, over the link.
    /// `None`: not one of those, handle it here.
    async fn mutate_on_peer(
        &self,
        params: &serde_json::Value,
    ) -> Option<Result<RpcReply, RpcError>> {
        let peers = self.peers.as_ref()?;
        let op = params.get("op")?.as_str()?;
        let field = |name: &str| params.get(name).and_then(|v| v.as_str());
        let host_of_chat = |name: &str| {
            let chat_id = field(name)?;
            // A chat the account registry has is an account device's.
            if self.workspace.chat(chat_id).ok().flatten().is_some() {
                return None;
            }
            peers.chat_host(chat_id)
        };
        let host_of_space = |name: &str| {
            let space_id = field(name)?;
            if self.workspace.space(space_id).ok().flatten().is_some() {
                return None;
            }
            peers.space_host(space_id)
        };
        let paired_device = |name: &str| field(name).filter(|id| peers.is_host(id));
        let host = match op {
            "createChat" => paired_device("deviceId")
                .map(str::to_string)
                .or_else(|| host_of_space("spaceId"))
                .or_else(|| host_of_chat("parentChatId")),
            "createSpace" => paired_device("deviceId").map(str::to_string),
            "renameSpace" | "deleteSpace" => host_of_space("spaceId"),
            // The name this computer shows; the host keeps its own.
            "renameDevice" => {
                let id = paired_device("deviceId")?;
                if halterio_rpc::caller().is_remote() {
                    return Some(Err(RpcError::Failed(
                        remote_callers::PAIRED_HOST_REFUSAL.into(),
                    )));
                }
                let name = field("name").unwrap_or_default();
                return Some(match peers.rename(id, name) {
                    Ok(true) => RpcReply::value(&serde_json::json!({ "ok": true })),
                    Ok(false) => Err(RpcError::BadParams("a device name can't be empty".into())),
                    Err(err) => Err(err),
                });
            }
            "removeDevice" => {
                let id = paired_device("deviceId")?;
                if halterio_rpc::caller().is_remote() {
                    return Some(Err(RpcError::Failed(
                        remote_callers::PAIRED_HOST_REFUSAL.into(),
                    )));
                }
                return Some(
                    peers
                        .remove(id)
                        .and_then(|_| RpcReply::value(&serde_json::json!({ "ok": true }))),
                );
            }
            "changeSidebarPin" => None,
            // The Hive is this account's list, like the pins: its rows stay
            // here even when the bug's session is a paired computer's.
            "setHiveBug" | "removeHiveBug" | "setHiveNeeds" | "setHivePullRequestNews"
            | "setHivePaused" | "setHivePurpose" | "setHiveThread"
            | "setHiveTidyNotes" | "snoozeHiveNeed" | "saveHiveTemplate"
            | "removeHiveTemplate" => None,
            // A crew is this account's too: its sessions are in this
            // registry, never sent on to a paired computer.
            "adoptIntoCrew" | "releaseFromCrew" => {
                return host_of_chat("chatId")
                    .map(|_| Err(RpcError::Failed(hive_crew::PAIRED_REFUSAL.into())));
            }
            "setChatActivity" | "setChatHost" => {
                return host_of_chat("chatId").map(|_| {
                    Err(RpcError::Failed(format!(
                        "{op} isn't available for a session on a paired computer"
                    )))
                });
            }
            // A chat op may name its host outright (the web's cleanup
            // right after a Cloud placement): any paired host, unless the
            // chat is one of this account's own devices'.
            _ => {
                // Only an op on a chat (it names one): never an account op
                // like `setMesh` sent on to a host.
                let chat_id = field("chatId")?;
                if self.workspace.chat(chat_id).ok().flatten().is_some() {
                    None
                } else {
                    paired_device("targetDeviceId")
                        .map(str::to_string)
                        .or_else(|| host_of_chat("chatId"))
                }
            }
        }?;
        let client = match peers.client(&host) {
            Some(client) => client,
            None if !mutate_wakes_cloud_computer(op) => {
                return Some(Err(peers.unreachable(&host)));
            }
            // A write to a chat on a stopped Cloud computer wakes it.
            None => match self.wake_cloud_host(peers, &host).await {
                Ok(Some(client)) => client,
                Ok(None) => return Some(Err(peers.unreachable(&host))),
                Err(error) => return Some(Err(error)),
            },
        };
        Some(
            match tokio::time::timeout(
                forward_deadline(methods::MUTATE),
                client.call(methods::MUTATE, params.clone()),
            )
            .await
            {
                Ok(reply) => reply.map(RpcReply::Value),
                Err(_) => Err(RpcError::Transport(format!(
                    "no reply from device {host} for {}",
                    methods::MUTATE
                ))),
            },
        )
    }

    /// The paired host owning the chat `params` name, when the call names no
    /// device and the account registry doesn't have the chat.
    fn paired_chat_host(&self, params: &serde_json::Value) -> Option<String> {
        let peers = self.peers.as_ref()?;
        if params.get("targetDeviceId").is_some() {
            return None;
        }
        let chat_id = params.get("chatId")?.as_str()?;
        let host = peers.chat_host(chat_id)?;
        if self.workspace.chat(chat_id).ok().flatten().is_some() {
            return None;
        }
        Some(host)
    }

    pub fn with_previews(mut self, previews: halterio_preview::PreviewService) -> Self {
        self.previews = Some(previews);
        self
    }

    /// Attach the auth service (AuthStatus + AuthRpc mutations).
    pub fn with_auth(mut self, auth: Auth) -> Self {
        self.auth = Some(auth);
        self
    }

    /// Attach the peer link cache — enables `targetDeviceId` relay forwarding.
    pub fn with_links(mut self, links: std::sync::Arc<LinkCache>) -> Self {
        self.links = Some(links);
        self
    }

    /// Attach the release checker (UpdateStatus stream + ApplyUpdate).
    pub fn with_updater(mut self, updater: halterio_update::Updater) -> Self {
        self.updater = Some(updater);
        let capability = halterio_proto::capabilities::APP_UPDATE_REQUESTS_V1;
        if !self.engine_info.supports(capability) {
            self.engine_info.capabilities.push(capability.to_string());
        }
        self
    }

    /// Share the core's viewport focus (`SetViewportFocus` writes it).
    pub fn with_viewport_focus(mut self, focus: crate::desktop_notify::ViewportFocus) -> Self {
        self.viewport_focus = focus;
        self
    }

    pub fn with_harness_updates(
        mut self,
        coordinator: crate::harness_updates::HarnessUpdateCoordinator,
    ) -> Self {
        self.harness_updates = Some(coordinator);
        self
    }

    /// Attach the local→synced profile importer (synced runtimes only).
    pub fn with_local_import(mut self, importer: crate::local_import::LocalImporter) -> Self {
        self.local_import = Some(importer);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_github(mut self, github: GitHubCli) -> Self {
        self.github = github;
        self
    }

    /// Attach the Cloud runner's credential broker.
    pub fn with_credentials(mut self, broker: crate::credentials::CredentialBroker) -> Self {
        self.credentials = Some(broker);
        self
    }

    fn auth(&self) -> Result<&Auth, RpcError> {
        self.auth
            .as_ref()
            .ok_or_else(|| RpcError::Failed("auth unavailable".into()))
    }

    /// The edge client the IPC-only Cloud / vault methods act through, as the
    /// signed-in user of this runtime's organization — or the unavailable
    /// stand-in (local profile, development without an edge, signed out, no
    /// organization), which answers without any network call.
    fn cloud(&self) -> crate::cloud_client::CloudClient {
        use crate::cloud_client::CloudClient;
        match person_edge(
            self.engine_info.workspace_scope,
            &self.workspace,
            self.auth.as_ref(),
        ) {
            Some((url, org_id, token)) => CloudClient::new(url, org_id, token),
            None => CloudClient::unavailable(),
        }
    }

    /// Whether the engine hosting `chat_id` can switch its provider: this one
    /// can; a peer (a Cloud machine included) says so on its device row.
    fn host_switches_providers(&self, chat_id: &str) -> bool {
        let Some(device_id) = self
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .map(|chat| chat.device_id)
        else {
            return true;
        };
        device_id == self.workspace.device_id()
            || self.workspace.read_devices().is_ok_and(|devices| {
                devices.iter().any(|device| {
                    device.id == device_id
                        && device.supports(halterio_proto::capabilities::PROVIDER_SWITCH_V1)
                })
            })
    }

    /// A deleted Cloud chat takes its machine with it (and whatever is
    /// uncommitted there): otherwise the sandbox outlives every way to reach
    /// it. Best-effort and in the background — the chat is already gone. A
    /// chat with no machine of its own (a side chat in its parent's) has no
    /// session to delete, and the edge says so.
    fn delete_cloud_machines(&self, chat_ids: Vec<String>) {
        if chat_ids.is_empty() {
            return;
        }
        let cloud = self.cloud();
        tokio::spawn(async move {
            for chat_id in chat_ids {
                match cloud.delete_session(&chat_id).await {
                    Ok(_) => tracing::info!(chat = %chat_id, "deleted chat's Cloud machine"),
                    Err(err) => {
                        tracing::warn!(chat = %chat_id, error = %err, "Cloud machine not deleted")
                    }
                }
            }
        });
    }

    /// The logical Cloud device (no engine; the edge writes its row with the
    /// `cloud-account` capability), as opposed to a session's device.
    fn is_cloud_account_device(&self, device_id: &str) -> bool {
        if crate::cloud_accounts::is_cloud_accounts_target(device_id) {
            return true;
        }
        self.workspace.read_devices().is_ok_and(|devices| {
            devices.iter().any(|d| {
                d.id == device_id
                    && d.capabilities
                        .iter()
                        .any(|c| c == halterio_proto::CLOUD_ACCOUNT_CAPABILITY)
            })
        })
    }

    /// Requests aimed at a Cloud device that this engine answers itself:
    /// harness and model catalogs come from this engine's own catalog
    /// restricted to Cloud's harnesses (every session machine has both CLIs),
    /// so opening a composer never dials — let alone wakes — a sandbox. The
    /// logical Cloud device has no engine: its skill/command catalogs are the
    /// global ones, and anything else fails fast. `None` = forward as usual.
    async fn answer_for_cloud(
        &self,
        target: &str,
        method: &str,
        params: &serde_json::Value,
    ) -> Option<Result<RpcReply, RpcError>> {
        let account = self.is_cloud_account_device(target);
        let local = |drop: &[&str]| {
            let mut params = params.clone();
            if let Some(map) = params.as_object_mut() {
                for key in ["targetDeviceId"].iter().chain(drop) {
                    map.remove(*key);
                }
            }
            params
        };
        match method {
            methods::LIST_HARNESSES => {
                // Enabled = Cloud has an account to run it with (unknown
                // while the vault can't be read: then every one is).
                let ready = crate::cloud_accounts::ready_harnesses(&self.cloud()).await;
                let descriptors: Vec<_> = self
                    .registry
                    .descriptors()
                    .into_iter()
                    .filter(|d| crate::registry::CLOUD_HARNESS_IDS.contains(&d.id))
                    .map(|mut d| {
                        d.installed = true;
                        d.enabled = Some(ready.as_ref().is_none_or(|ready| ready.contains(&d.id)));
                        d
                    })
                    .collect();
                Some(RpcReply::value(&descriptors))
            }
            methods::LIST_MODELS => {
                let p: ListModelsParams = match parse_params(local(&[])) {
                    Ok(p) => p,
                    Err(e) => return Some(Err(e)),
                };
                if !crate::registry::CLOUD_HARNESS_IDS.contains(&p.harness) {
                    return Some(Err(RpcError::Failed(
                        "Cloud runs Codex and Claude Code only".into(),
                    )));
                }
                Some(self.handle(method, local(&[])).await)
            }
            methods::LIST_SKILLS | methods::LIST_COMMANDS if account => Some(
                self.handle(method, local(&["chatId", "spaceId", "path"]))
                    .await,
            ),
            _ if account => Some(Err(RpcError::Failed(
                crate::cloud_client::ACCOUNT_DEVICE_HAS_NO_ENGINE.into(),
            ))),
            _ => None,
        }
    }

    /// `ListCloudBranches {repo, defaultBranch?}`: the branches a Cloud
    /// session of `repo` can start from — GitHub's, through the user's
    /// connection — the default first and marked current.
    async fn cloud_branches(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct P {
            repo: String,
            #[serde(default)]
            default_branch: Option<String>,
        }
        let p: P = parse_params(params)?;
        let mut names = self
            .cloud()
            .github_branches(&p.repo)
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if let Some(default) = &p.default_branch {
            names.sort_by_key(|name| name != default);
            if !names.contains(default) {
                names.insert(0, default.clone());
            }
        }
        let refs: Vec<halterio_proto::RepoRef> = names
            .into_iter()
            .map(|name| halterio_proto::RepoRef {
                current: p.default_branch.as_deref() == Some(name.as_str()),
                name,
                worktree_path: None,
            })
            .collect();
        RpcReply::value(&refs)
    }

    /// Where a chat on an old per-chat Cloud machine runs: a side chat of
    /// one shares its machine (and files); a retried create of one stays
    /// there. A new `cloud` chat goes to a Cloud computer instead
    /// ([`cloud_computer_chat`]), so reaching here with one is refused.
    /// `None` = not Cloud; create normally.
    async fn cloud_chat_host(
        &self,
        chat_id: &str,
        parent_chat_id: Option<&str>,
        cloud: bool,
    ) -> Result<Option<CloudHost>, RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        let on_cloud = |device_id: &str| device_id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX);
        // A side chat of a Cloud chat shares its machine (and files), unless
        // it asks for a Cloud session of its own.
        if !cloud
            && let Some(parent) = parent_chat_id
            && let Some(parent) = self.workspace.chat(parent).map_err(failed)?
            && on_cloud(&parent.device_id)
        {
            return Ok(Some(CloudHost {
                device_id: parent.device_id,
                cwd: parent.cwd,
                row_written: false,
            }));
        }
        if !cloud {
            return Ok(None);
        }
        if let Some(existing) = self.workspace.chat(chat_id).map_err(failed)?
            && on_cloud(&existing.device_id)
        {
            return Ok(Some(CloudHost {
                device_id: existing.device_id,
                cwd: existing.cwd,
                // A Cloud machine may not write a delegate's row (the edge did).
                row_written: crate::runner::session().is_some(),
            }));
        }
        // HC11: a new Cloud chat runs on the person's Cloud computer, never
        // on a machine of its own. This engine's own `createChat {cloud}` went
        // there before reaching here; an old Cloud machine has no way to it.
        Err(RpcError::Failed(if crate::runner::session().is_some() {
            "Cloud chats run on your Cloud computer, which this older Cloud session can't reach. Start the chat without cloud (it shares this machine), or from your own computer.".into()
        } else {
            halterio_proto::cloud_chats::NO_CLOUD_COMPUTER.into()
        }))
    }

    fn updater(&self) -> Result<&halterio_update::Updater, RpcError> {
        self.updater
            .as_ref()
            .ok_or_else(|| RpcError::Failed("updates unavailable".into()))
    }

    fn harness_updates(
        &self,
    ) -> Result<&crate::harness_updates::HarnessUpdateCoordinator, RpcError> {
        self.harness_updates
            .as_ref()
            .ok_or_else(|| RpcError::Failed("agent updates unavailable".into()))
    }

    fn boot_status(&self) -> crate::boot_hold::BootStatus {
        self.workspace.boot_hold().status(|chat_id| {
            self.workspace
                .chat(chat_id)
                .ok()
                .flatten()
                .and_then(|chat| chat.title)
        })
    }

    fn local_importer(&self) -> Result<&crate::local_import::LocalImporter, RpcError> {
        self.local_import
            .as_ref()
            .ok_or_else(|| RpcError::Failed("local import requires a synced workspace".into()))
    }

    /// `GetChatCheckout` / `RemoveChatWorktree` (O6), kept out of the
    /// `HiveFiles`: what is in a bug's home, or one file of it
    /// (`crate::hive`). An empty listing for a session that isn't a bug.
    fn hive_files(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Params {
            chat_id: String,
            #[serde(default)]
            file: Option<String>,
        }
        let p: Params = parse_params(params)?;
        let Some(home) = self.sessions.hive_home(&p.chat_id) else {
            return RpcReply::value(&halterio_proto::hive::HomeFiles::default());
        };
        match p.file {
            None => RpcReply::value(&crate::hive::list(&home)),
            Some(file) => match crate::hive::read(&home, &file) {
                Some(content) => RpcReply::value(&content),
                None => Err(RpcError::Failed(format!("There is no file {file:?} to read."))),
            },
        }
    }

    /// dispatcher's frame.
    async fn chat_checkout(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use crate::chat_checkout as checkout;
        if method == methods::GET_CHAT_CHECKOUT {
            let p: checkout::GetParams = parse_params(params)?;
            let found = checkout::get(&self.workspace, &self.doc_host, &self.repos, p)
                .await
                .map_err(RpcError::Failed)?;
            return RpcReply::value(&found);
        }
        let p: checkout::RemoveParams = parse_params(params)?;
        let removed = checkout::remove(&self.workspace, &self.doc_host, &self.repos, p)
            .await
            .map_err(RpcError::Failed)?;
        RpcReply::value(&removed)
    }

    fn local_project_action_space(&self, space_id: &str) -> Result<Space, RpcError> {
        let space = self
            .workspace
            .space(space_id)
            .map_err(|err| RpcError::Failed(err.to_string()))?
            .ok_or_else(|| RpcError::Failed("Project space not found".into()))?;
        if space.device_id != self.doc_host.device_id() {
            return Err(RpcError::Failed(
                "Project space belongs to another device".into(),
            ));
        }
        Ok(space)
    }

    /// Resolve a mention-search root from synced workspace rows. A client may
    /// name an existing linked worktree for a new chat, but it is verified
    /// against the space repository before any filesystem walk begins.
    async fn file_search_root(&self, p: &FileSearchParams) -> Result<std::path::PathBuf, RpcError> {
        let target = halterio_proto::WorkspaceTarget {
            chat_id: p.chat_id.clone(),
            space_id: p.space_id.clone(),
            checkout_path: p.path.clone(),
        };
        self.workspace_files
            .resolve_target(&target)
            .await
            .map(|workspace| workspace.root)
            .map_err(Into::into)
    }

    /// Catalogs also serve projectless sessions, which have no workspace space.
    /// Keep workspace validation for project targets and use only a known local
    /// chat's persisted cwd (or home) for a projectless conversation.
    async fn catalog_root(&self, p: &FileSearchParams) -> Result<std::path::PathBuf, RpcError> {
        if p.space_id.is_none() && p.path.is_none() {
            let Some(chat_id) = &p.chat_id else {
                return session_home_dir().map_err(|error| RpcError::Failed(error.to_string()));
            };
            let chat = self
                .workspace
                .chat(chat_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::BadParams("chat not found".into()))?;
            if chat.device_id != self.doc_host.device_id() {
                return Err(RpcError::BadParams("chat belongs to another device".into()));
            }
            if chat.space_id.is_none() {
                let cwd = chat.cwd.as_deref().unwrap_or("~");
                return crate::repos::resolve_chat_cwd(cwd, &self.repos.scratch_root())
                    .map(std::path::PathBuf::from)
                    .map_err(RpcError::Failed);
            }
        }
        self.file_search_root(p).await
    }

    /// Accept only a checkout already named by a local chat or contained in a
    /// local space. Remote clients must not turn this RPC into an arbitrary path probe.
    async fn change_request_root(&self, cwd: &str) -> Result<std::path::PathBuf, RpcError> {
        let requested = std::path::PathBuf::from(cwd);
        let local_device = self.doc_host.device_id();
        let mut chats_rx = self.workspace.watch_chats();
        let mut spaces_rx = self.workspace.watch_spaces();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        loop {
            let chats = chats_rx.borrow_and_update().clone();
            if chats.iter().any(|chat| {
                chat.device_id == local_device
                    && chat.cwd.as_deref().map(std::path::Path::new) == Some(requested.as_path())
            }) {
                return Ok(requested);
            }

            let spaces = spaces_rx.borrow_and_update().clone();
            for space in spaces
                .iter()
                .filter(|space| space.device_id == local_device)
            {
                if let Some(checkout) = self
                    .repos
                    .workspace_checkout(std::path::Path::new(&space.path), &requested)
                    .await
                {
                    return Ok(checkout);
                }
            }

            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                _ = chats_rx.changed() => {}
                _ = spaces_rx.changed() => {}
                _ = tokio::time::sleep_until(deadline) => break,
            }
        }
        Err(RpcError::BadParams(
            "cwd is not a known checkout on this device".into(),
        ))
    }

    /// Most-recent-first paths the current chat actually touched, followed by
    /// files still changed in its checkout. The search worker validates and
    /// normalizes them against the resolved root before using them as ranking
    /// hints, so stale or out-of-workspace tool paths simply disappear.
    fn featured_file_paths(&self, chat_id: &str) -> Vec<String> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        if let Ok(handle) = self.doc_host.open(chat_id)
            && let Ok(entries) = handle.doc().read_entries()
        {
            for entry in entries.into_iter().rev() {
                for part in entry.parts.into_iter().rev() {
                    if let MessagePart::Tool { call, .. } = part
                        && let Some(path) = tool_file_path(&call)
                        && !path.trim().is_empty()
                        && seen.insert(path.to_string())
                    {
                        paths.push(path.to_string());
                        if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                            break;
                        }
                    }
                }
                if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                    break;
                }
            }
        }

        if let Ok(Some(chat)) = self.workspace.chat(chat_id) {
            let diffs = self.diff_sync.watch_diffs().borrow().clone();
            let diff = chat
                .checkout_id
                .as_deref()
                .and_then(|id| diffs.iter().find(|diff| diff.checkout_id == id))
                .or_else(|| {
                    chat.cwd
                        .as_deref()
                        .and_then(|cwd| diffs.iter().find(|diff| diff.cwd == cwd))
                });
            if let Some(diff) = diff {
                for file in &diff.files {
                    if paths.len() == FILE_SEARCH_FEATURED_PATHS {
                        break;
                    }
                    if seen.insert(file.path.clone()) {
                        paths.push(file.path.clone());
                    }
                }
            }
        }
        paths
    }

    /// An agent login runs on `target`, but the browser that finishes it runs
    /// HERE: while the login waits on a loopback callback, this device's same
    /// port forwards to it over P2P ([`halterio_preview::login`]). The forwarder
    /// opens when a reply first names the port and closes when the login
    /// finishes, fails, is cancelled or its time runs out; a port taken here
    /// fails the login with that reason instead of stranding the browser.
    /// Whether a sign-in on `target` needs its redirect port forwarded here.
    /// A WSL distro's doesn't: its loopback already is ([`crate::wsl::WslHosts::shares_loopback`]).
    fn needs_login_tunnel(&self, target: &str) -> bool {
        !self
            .wsl
            .as_ref()
            .is_some_and(|wsl| wsl.shares_loopback(target))
    }

    async fn forward_agent_login(
        &self,
        target: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use halterio_proto::{AgentLoginPoll, AgentLoginStart, AgentLoginStatus};
        // Passing a paired device's sign-in on to a WSL distro: the browser
        // is on that device, so it keeps its own requester id and does the
        // tunnelling (or the callback relay) itself (docs/design/wsl.md §2.9).
        if self.peers.as_ref().is_some_and(|p| p.relays_only()) {
            return self.forward(target, method, params).await;
        }
        let login_id = params
            .get("loginId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if method == methods::START_AGENT_LOGIN
            && let Some(object) = params.as_object_mut()
        {
            object.insert(
                "requesterDeviceId".into(),
                serde_json::json!(self.doc_host.device_id()),
            );
        }
        let reply = self.forward(target, method, params).await;
        let Some(previews) = &self.previews else {
            return reply;
        };
        let value = match &reply {
            Ok(RpcReply::Value(value)) => Some(value.clone()),
            _ => None,
        };
        match method {
            methods::START_AGENT_LOGIN => {
                let Some(start) =
                    value.and_then(|v| serde_json::from_value::<AgentLoginStart>(v).ok())
                else {
                    return reply;
                };
                // A computer paired over Direct Link (a Cloud computer) is
                // out of the callback tunnel's reach, which rides the preview
                // mesh, even when this device is signed in: the browser landed
                // on a dead `localhost` callback. Start on the pasted code.
                if starts_on_pasted_code(
                    &start,
                    self.needs_login_tunnel(target),
                    self.peers.as_ref().is_some_and(|p| p.is_host(target)),
                ) {
                    return RpcReply::value(&AgentLoginStart {
                        url: start.paste_url.clone().unwrap_or_default(),
                        mode: halterio_proto::AgentLoginMode::PasteCode,
                        callback_port: None,
                        paste_url: None,
                        ..start
                    });
                }
                if let Some(port) = start.callback_port
                    && self.needs_login_tunnel(target)
                    && let Err(error) = if crate::agent_accounts::tunnel_port_allowed(
                        port,
                        Some(start.url.as_str()),
                    ) {
                        previews
                            .open_login_tunnel(&start.login_id, target, port, LOGIN_TUNNEL_TTL)
                            .await
                    } else {
                        Err(anyhow::anyhow!(
                            "The other device reported an unexpected sign-in port."
                        ))
                    }
                {
                    // A sign-in that also takes a pasted code (Claude Code)
                    // goes on without the tunnel: its page shows the code.
                    if let Some(paste_url) = start.paste_url {
                        tracing::warn!(%error, "no sign-in tunnel; pasting the code instead");
                        return RpcReply::value(&AgentLoginStart {
                            url: paste_url,
                            mode: halterio_proto::AgentLoginMode::PasteCode,
                            callback_port: None,
                            paste_url: None,
                            ..start
                        });
                    }
                    self.cancel_remote_login(target, &start.login_id).await;
                    return Err(RpcError::Failed(error.to_string()));
                }
                reply
            }
            methods::POLL_AGENT_LOGIN => {
                let Some(login_id) = login_id else {
                    return reply;
                };
                let poll = value.and_then(|v| serde_json::from_value::<AgentLoginPoll>(v).ok());
                match poll {
                    Some(poll) if poll.status == AgentLoginStatus::Pending => {
                        if let Some(port) = poll.callback_port
                            && self.needs_login_tunnel(target)
                            && let Err(error) = if crate::agent_accounts::tunnel_port_allowed(
                                port,
                                poll.url.as_deref(),
                            ) {
                                previews
                                    .open_login_tunnel(&login_id, target, port, LOGIN_TUNNEL_TTL)
                                    .await
                            } else {
                                Err(anyhow::anyhow!(
                                    "The other device reported an unexpected sign-in port."
                                ))
                            }
                        {
                            self.cancel_remote_login(target, &login_id).await;
                            return RpcReply::value(&AgentLoginPoll {
                                status: AgentLoginStatus::Error,
                                message: Some(error.to_string()),
                                url: None,
                                callback_port: None,
                                user_code: None,
                            });
                        }
                        reply
                    }
                    // Done, failed, expired, or unreachable: the login is over.
                    _ => {
                        previews.close_login_tunnel(&login_id);
                        reply
                    }
                }
            }
            _ => {
                if let Some(login_id) = login_id {
                    previews.close_login_tunnel(&login_id);
                }
                reply
            }
        }
    }

    /// A paired host with no live link: if it's one of the user's Cloud
    /// computers, start it through the edge and wait for its link to come
    /// back. `Ok(None)`: not a Cloud computer (the caller reports offline).
    async fn wake_cloud_host(
        &self,
        peers: &crate::remote_peers::PeerView,
        host: &str,
    ) -> Result<Option<std::sync::Arc<halterio_rpc::RpcClient>>, RpcError> {
        // Only the person at this computer wakes their Cloud computers, and
        // a paired device the person let use Cloud (§5.3a).
        if !peers.reaches_cloud() {
            return Ok(None);
        }
        match self.cloud().wake_computer_of_device(host).await {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(error) => return Err(RpcError::Failed(error.to_string())),
        }
        peers.wake(host);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
        loop {
            if let Some(client) = peers.client(host) {
                return Ok(Some(client));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(RpcError::Failed(
                    "The Cloud computer started but didn't connect yet; try again in a moment.".into(),
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }

    /// An account call to a Cloud computer's card (`cloudKeys`): a key's
    /// switch or removal goes to the vault, anything else to the machine,
    /// and the reply is the machine's accounts plus the keys
    /// ([`crate::cloud_accounts`]).
    async fn accounts_with_cloud_keys(
        &self,
        target: &str,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(map) = params.as_object_mut() {
            map.remove(crate::cloud_accounts::CLOUD_KEYS_PARAM);
        }
        let cloud = self.cloud();
        let (method, params) = if method != methods::LIST_AGENT_ACCOUNTS
            && crate::cloud_accounts::names_key(&params)
        {
            crate::cloud_accounts::key_call(&cloud, method, params).await?;
            (
                methods::LIST_AGENT_ACCOUNTS,
                serde_json::json!({ "targetDeviceId": target, "forceUsage": false }),
            )
        } else {
            (method, params)
        };
        let reply = self.forward(target, method, params).await?;
        let RpcReply::Value(value) = reply else {
            return Ok(reply);
        };
        let Ok(mut snapshot) =
            serde_json::from_value::<halterio_proto::AgentAccountsSnapshot>(value.clone())
        else {
            return Ok(RpcReply::Value(value));
        };
        crate::cloud_accounts::add_keys(&cloud, &mut snapshot).await;
        RpcReply::value(&snapshot)
    }

    /// `CloudComputerConnect {id}`: the edge opens a one-time pairing offer
    /// on the running Cloud computer, and this engine pairs with it over its
    /// `wss://` address, as Settings' Connect form does.
    async fn connect_cloud_computer(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let p: crate::cloud_client::ComputerParams = parse_params(params)?;
        let host_id = self.pair_cloud_computer(&p.id).await?;
        RpcReply::value(&serde_json::json!({ "hostId": host_id }))
    }

    /// Pair this engine with the running Cloud computer `id`: its host id.
    pub(super) async fn pair_cloud_computer(&self, id: &str) -> Result<String, RpcError> {
        let Some(peers) = &self.peers else {
            return Err(RpcError::Failed("Direct Link isn't available on this engine.".into()));
        };
        let own = self.doc_host.device_id();
        let name = self
            .workspace
            .read_devices()
            .ok()
            .and_then(|devices| devices.into_iter().find(|d| d.id == own).map(|d| d.name))
            .unwrap_or_else(|| "Halterio".into());
        let pairing = self
            .cloud()
            .pair_computer(id, &name, &own)
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        // Marked as a Cloud computer here, by how it was paired (D-03).
        let reply = peers.add_cloud_host(
            serde_json::json!({ "link": pairing.link, "address": pairing.address }),
        )?;
        let RpcReply::Stream(mut events) = reply else {
            return Err(RpcError::Failed("pairing returned no progress".into()));
        };
        let wait = async {
            while let Some(event) = events.next().await {
                match event["event"].as_str() {
                    Some("paired") => {
                        return event["host"]["id"]
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| RpcError::Failed("the paired computer has no id".into()));
                    }
                    Some("failed") => {
                        return Err(RpcError::Failed(format!(
                            "Couldn't connect to {}: {}",
                            pairing.name,
                            event["message"].as_str().unwrap_or("pairing failed")
                        )));
                    }
                    _ => {}
                }
            }
            Err(RpcError::Failed("pairing stopped without an answer".into()))
        };
        let host_id = tokio::time::timeout(std::time::Duration::from_secs(120), wait)
            .await
            .map_err(|_| RpcError::Failed(format!("Connecting to {} timed out", pairing.name)))??;
        // Account lock (P5): the device that connects a Cloud computer first
        // approves its directory entry, with the key the pairing just proved.
        if let (Some(remote), Some(key)) = (self.remote.clone(), peers.host_key(&host_id)) {
            let id = host_id.clone();
            tokio::spawn(async move { remote.approve_cloud_computer(&id, &key).await });
        }
        Ok(host_id)
    }

    /// Settings → Cloud → Update (HC13): the edge moves a running Cloud
    /// computer to the latest release, restarting its engine if that changed,
    /// which drops this engine's link to it. Once it reads `ready` again the
    /// link is redialed at once, not after its backoff (up to a minute).
    async fn update_cloud_computer(&self, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let p: crate::cloud_client::ComputerParams = parse_params(params)?;
        let cloud = self.cloud();
        let computer = cloud
            .computer_action(&p.id, crate::cloud_client::ComputerAction::Update)
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if let (Some(peers), Some(device)) = (self.peers.clone(), computer.device_id.clone()) {
            let id = p.id.clone();
            tokio::spawn(async move {
                let done = cloud.await_update(&id, Duration::from_secs(3)).await;
                if done.is_some_and(|c| c.is_ready()) {
                    tracing::info!(computer = %id, "Cloud computer updated; redialing it");
                    peers.wake(&device);
                }
            });
        }
        RpcReply::value(&computer)
    }

    async fn cancel_remote_login(&self, target: &str, login_id: &str) {
        let params = serde_json::json!({ "loginId": login_id, "targetDeviceId": target });
        if let Err(error) = self
            .forward(target, methods::CANCEL_AGENT_LOGIN, params)
            .await
        {
            tracing::debug!(%error, "cancelling the remote login failed (best-effort)");
        }
    }

    /// Let the Cloud computer `device` reach `repo` on GitHub, before it is
    /// asked to clone or work there: the edge gives it tokens for the
    /// repositories a person's app named and no other (C-02). Nothing for any
    /// other device, or for a caller that may not use Cloud. Best effort: the
    /// computer's own answer then says what is missing.
    async fn allow_cloud_repo(&self, device: &str, repo: &str) {
        let may = self
            .peers
            .as_ref()
            .is_some_and(|peers| peers.reaches_cloud_computer(device));
        if may && let Err(error) = self.cloud().allow_computer_repo(device, repo).await {
            tracing::warn!(%error, device, repo, "couldn't give the Cloud computer access to the repository");
        }
    }

    /// Forward a device-addressed call: over the Direct Link to a host this
    /// engine paired with, else over the target device's relay. On transport
    /// failure the cached relay link is invalidated so the next call re-dials.
    async fn forward(
        &self,
        target: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if method == methods::CLONE_REPO
            && let Some(repo) = params
                .get("url")
                .and_then(serde_json::Value::as_str)
                .and_then(crate::runner::github_full_name)
        {
            self.allow_cloud_repo(target, &repo).await;
        }
        if let Some(peers) = &self.peers
            && peers.is_host(target)
        {
            if let Some(client) = peers.client(target) {
                return forward_via(client, target, method, params, &|| {}).await;
            }
            // Doing something on a stopped Cloud computer wakes it; reading
            // (viewing a chat, a status poll) never does, unless the caller
            // asks (a new Cloud chat's composer listing the computer's agents).
            let asked = params
                .get(halterio_proto::cloud_chats::WAKE_CLOUD_COMPUTER_PARAM)
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            if (wakes_cloud_computer(method) || asked)
                && let Some(client) = self.wake_cloud_host(peers, target).await?
            {
                return forward_via(client, target, method, params, &|| {}).await;
            }
            // A paired host that is also an account device can still be
            // reached through its relay.
            let account_device = self
                .workspace
                .read_devices()
                .is_ok_and(|devices| devices.iter().any(|d| d.id == target));
            if !account_device || self.links.is_none() {
                return Err(peers.unreachable(target));
            }
        }
        let Some(links) = &self.links else {
            return Err(RpcError::Failed(format!(
                "cannot reach device {target}: remote routing unavailable (offline)"
            )));
        };
        let client = links.client(target).await?;
        forward_via(client, target, method, params, &|| links.invalidate(target)).await
    }

    /// A command queued straight on another device (a Cloud chat's send):
    /// its `transfers` name bytes staged in THIS engine's uploads, which the
    /// host can't fetch. Queue the command there first (it waits on the
    /// bytes), then push them over the same route.
    async fn forward_queue_command(
        &self,
        target: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let transfers: Vec<crate::uploads::AttachmentTransfer> = params
            .as_object_mut()
            .and_then(|map| map.remove("transfers"))
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| RpcError::BadParams(format!("transfers: {e}")))?
            .unwrap_or_default();
        let chat_id = params
            .get("chatId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.seal_forwarded_command(&chat_id, &mut params);
        let reply = self.forward(target, methods::QUEUE_COMMAND, params).await?;
        if !transfers.is_empty() {
            let rpc = self.clone();
            let route = target.to_string();
            let call: crate::doc_host::TransferCall =
                std::sync::Arc::new(move |method, mut params| {
                    let rpc = rpc.clone();
                    let route = route.clone();
                    if let Some(map) = params.as_object_mut() {
                        map.insert("targetDeviceId".into(), serde_json::json!(route));
                    }
                    Box::pin(async move {
                        match rpc.forward(&route, method, params).await? {
                            RpcReply::Value(value) => Ok(value),
                            RpcReply::Stream(_) => Ok(serde_json::Value::Null),
                        }
                    })
                });
            self.doc_host
                .spawn_attachment_delivery_via(&chat_id, target, transfers, call);
        }
        Ok(reply)
    }

    /// Signed rows (P4): a command this engine forwards for its own callers
    /// (its UI, its agents, a Direct Link device) carries this engine's seal
    /// and the id it signed, so the host can check it. A relay caller's
    /// params pass as they came, with whatever seal it made itself.
    fn seal_forwarded_command(&self, chat_id: &str, params: &mut serde_json::Value) {
        let Some(gate) = self.doc_host.row_gate() else {
            return;
        };
        if params.get("seal").is_some() || halterio_rpc::caller().is_relay() {
            return;
        }
        let Some(body) = params.get("command").cloned() else {
            return;
        };
        let id = crate::new_id();
        let Some(seal) = gate.seal_for_caller(
            halterio_proto::signed_rows::RowKind::Command,
            chat_id,
            &id,
            &body,
        ) else {
            return;
        };
        params["commandId"] = serde_json::Value::String(id);
        params["seal"] = serde_json::to_value(seal).unwrap_or_default();
    }

    async fn prepare_voice_bridge(
        &self,
        chat: &str,
    ) -> Result<
        (
            halterio_harness::codex::realtime::RealtimeHandle,
            tokio::sync::broadcast::Receiver<halterio_proto::voice::VoiceEvent>,
            std::sync::Arc<crate::sessions::VoiceActivity>,
        ),
        halterio_proto::voice::VoiceRejection,
    > {
        use halterio_proto::voice::VoiceRejection;
        // Without Codex here a retry can never connect: ask for an install.
        if !self
            .registry
            .resolve(HarnessId::Codex)
            .is_ok_and(|codex| codex.installed())
        {
            return Err(VoiceRejection::NativeRuntimeUnavailable);
        }
        let mut request = self
            .doc_host
            .request_from_chat_row(chat, "")
            .ok_or(VoiceRejection::Unsupported)?;
        if request.cwd.is_empty() {
            request.cwd = "~".into();
        }
        self.sessions
            .start_idle(chat, request)
            .await
            .map_err(|_| VoiceRejection::Unsupported)?;
        self.sessions
            .take_voice_bridge(chat)
            .ok_or(VoiceRejection::Unsupported)
    }

    fn mutate(&self, params: MutateParams) -> Result<(), RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        match params {
            MutateParams::CreateChat {
                chat_id,
                space_id,
                device_id,
                config,
                branch,
                cwd,
                parent_chat_id,
                cloud: _,
            } => {
                // A voice orchestrator is hidden, so the chats it creates are
                // the user's top-level sessions rather than its side chats.
                let parent_chat_id = parent_chat_id
                    .filter(|parent| !halterio_proto::voice::is_orchestrator_chat(parent));
                self.check_remote_chat_cwd(space_id.as_deref(), cwd.as_deref())?;
                self.workspace
                    .create_chat_with_parent(
                        &chat_id,
                        space_id.as_deref(),
                        device_id.as_deref(),
                        config,
                        cwd,
                        parent_chat_id,
                    )
                    .map_err(failed)?;
                if let Some(branch) = branch.as_deref().filter(|b| !b.is_empty()) {
                    self.workspace
                        .set_chat_branch(&chat_id, branch)
                        .map_err(failed)?;
                }
                Ok(())
            }
            MutateParams::CreateSpace {
                space_id,
                device_id,
                path,
                name,
                git_detected,
                github_repo,
            } => match github_repo {
                Some(repo) if device_id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX) => self
                    .workspace
                    .create_cloud_space(&space_id, &device_id, &path, name, &repo)
                    .map_err(failed),
                _ => self
                    .workspace
                    .create_space(&space_id, &device_id, &path, name, git_detected)
                    .map_err(failed),
            },
            MutateParams::RenameSpace { space_id, name } => self
                .workspace
                .rename_space(&space_id, name.as_deref())
                .map_err(failed)
                .map(drop),
            MutateParams::DeleteSpace { space_id } => {
                // Its sessions go to Recently deleted first, as a Delete
                // sends one (docs/design/inbox.md): restorable for 30 days,
                // runs stopped, a Cloud machine asleep. The folder and its
                // files were never touched. What is left below is only what
                // arrived meanwhile, removed as before.
                let in_space: Vec<String> = self
                    .workspace
                    .read_chats()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|chat| chat.space_id.as_deref() == Some(space_id.as_str()))
                    .map(|chat| chat.id)
                    .collect();
                for chat_id in in_space {
                    self.trash_chat_op(chat_id)?;
                }
                let chats = self.workspace.read_chats().unwrap_or_default();
                let mut cloud_chats: Vec<String> = chats
                    .iter()
                    .filter(|chat| {
                        chat.space_id.as_deref() == Some(space_id.as_str())
                            && halterio_proto::is_cloud_device(&chat.device_id, "")
                    })
                    .map(|chat| chat.id.clone())
                    .collect();
                // Their children on Cloud with no project of their own (side
                // chats on a deleted machine, delegates) go with them.
                let orphans: Vec<String> = chats
                    .iter()
                    .filter(|chat| {
                        chat.space_id.is_none()
                            && halterio_proto::is_cloud_device(&chat.device_id, "")
                            && chat
                                .parent_chat_id
                                .as_ref()
                                .is_some_and(|parent| cloud_chats.contains(parent))
                    })
                    .map(|chat| chat.id.clone())
                    .collect();
                let deleted = self.workspace.delete_space(&space_id).map_err(failed)?;
                for orphan in &orphans {
                    if let Err(err) = self.workspace.delete_chat(orphan) {
                        tracing::warn!(chat = %orphan, error = %err, "deleting a Cloud chat's child failed");
                    }
                    self.doc_host.purge_chat(orphan);
                }
                cloud_chats.extend(orphans);
                self.delete_cloud_machines(cloud_chats);
                // Best-effort teardown of live runs we host for the deleted chats
                // (the doc rows are already tombstoned; a straggler run would only
                // write into an orphaned session doc).
                let sessions = self.sessions.clone();
                let doc_host = self.doc_host.clone();
                let chat_ids = deleted.chat_ids;
                tokio::spawn(async move {
                    for chat_id in chat_ids {
                        if let Err(err) = sessions.terminate(&chat_id).await {
                            tracing::debug!(chat = %chat_id, error = %err, "deleteSpace teardown skipped");
                        }
                        doc_host.purge_chat(&chat_id);
                        sessions.forget_status(&chat_id);
                    }
                });
                Ok(())
            }
            MutateParams::RenameChat { chat_id, title } => self
                .workspace
                .rename_chat(&chat_id, &title)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatBranch { chat_id, branch } => self
                .workspace
                .set_chat_branch(&chat_id, &branch)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatCwd { chat_id, cwd } => {
                self.check_remote_cwd(&cwd)?;
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_cwd(&chat_id, &cwd)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetChatActivity {
                chat_id,
                last_message_at,
                created_at,
            } => self
                .workspace
                .set_chat_activity(&chat_id, last_message_at, created_at)
                .map_err(failed)
                .map(drop),
            MutateParams::SetChatHost { chat_id, device_id } => {
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_host(&chat_id, &device_id)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetChatArchived { chat_id, archived } => {
                // A bug in the Hive is a long-lived teammate: it never
                // settles (`crate::session_idle`). Taken out of the Hive, it
                // is a session like any other again.
                if archived {
                    hive_settle::refuse_settling_a_bug(&self.workspace, &chat_id)?;
                }
                self.workspace
                    .set_chat_archived(&chat_id, archived)
                    .map_err(failed)?;
                // An archived chat's settled status row goes once nothing
                // runs there; unarchived before then, it stays.
                if archived {
                    self.sessions.forget_status(&chat_id);
                } else {
                    self.sessions.keep_status(&chat_id);
                }
                Ok(())
            }
            MutateParams::ChangeSidebarPin { change } => {
                self.workspace.change_sidebar_pin(&change).map_err(failed)
            }
            MutateParams::SetChatConfig { chat_id, config } => {
                // A chat may change provider between turns, never during one:
                // the live run belongs to the old harness and would keep
                // writing into the transcript the new one is about to read.
                // (Only a hosting engine knows about the turn; on any other
                // device the row simply syncs to the host, which turns the
                // stale session away at dispatch.)
                let switching = self
                    .workspace
                    .chat(&chat_id)
                    .map_err(failed)?
                    .and_then(|chat| chat.config)
                    .is_some_and(|current| current.harness != config.harness);
                if switching && self.sessions.turn_in_flight(&chat_id) {
                    return Err(RpcError::Failed(
                        "Wait for the current turn to finish before switching provider".into(),
                    ));
                }
                if switching && !self.host_switches_providers(&chat_id) {
                    return Err(RpcError::Failed(
                        "This chat's computer needs a newer Halterio to switch provider".into(),
                    ));
                }
                self.voice.retire_chat(&chat_id);
                self.workspace
                    .set_chat_config(&chat_id, &config)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::TrashChat { chat_id } => self.trash_chat_op(chat_id),
            MutateParams::RestoreChat { chat_id } => self.restore_chat_op(chat_id),
            MutateParams::PurgeChat { chat_id } => self.purge_chat_op(chat_id),
            MutateParams::DeleteChat { chat_id } => {
                let on_cloud = self
                    .workspace
                    .chat(&chat_id)
                    .ok()
                    .flatten()
                    .is_some_and(|chat| halterio_proto::is_cloud_device(&chat.device_id, ""));
                // A Cloud chat's children on Cloud go with it: its delegates
                // (each on a machine of its own, which would otherwise outlive
                // the parent) and its side chats (on its machine, now gone).
                let children: Vec<String> = if on_cloud {
                    self.workspace
                        .read_chats()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|chat| {
                            chat.parent_chat_id.as_deref() == Some(chat_id.as_str())
                                && halterio_proto::is_cloud_device(&chat.device_id, "")
                        })
                        .map(|chat| chat.id)
                        .collect()
                } else {
                    Vec::new()
                };
                self.voice.retire_chat(&chat_id);
                self.workspace.delete_chat(&chat_id).map_err(failed)?;
                self.doc_host.purge_chat(&chat_id);
                crate::design::service().forget_chat(&chat_id);
                for child in &children {
                    self.voice.retire_chat(child);
                    if let Err(err) = self.workspace.delete_chat(child) {
                        tracing::warn!(chat = %child, error = %err, "deleting a Cloud chat's child failed");
                    }
                    self.doc_host.purge_chat(child);
                }
                // End the runtimes this engine hosts for them, as DeleteSpace
                // does. A finished turn parks its agent process with the
                // chat's doc for the 30-minute idle window, so without this
                // every deleted chat kept both alive that long (about 2 MiB
                // of engine memory per chat, docs/performance-budget.md).
                let deleted: Vec<String> = std::iter::once(chat_id).chain(children).collect();
                let sessions = self.sessions.clone();
                let doc_host = self.doc_host.clone();
                let teardown = deleted.clone();
                tokio::spawn(async move {
                    for chat_id in teardown {
                        if let Err(err) = sessions.terminate(&chat_id).await {
                            tracing::debug!(chat = %chat_id, error = %err, "deleteChat teardown skipped");
                        }
                        // The ended run's last writes may have reopened it.
                        doc_host.purge_chat(&chat_id);
                        sessions.forget_status(&chat_id);
                    }
                });
                if on_cloud {
                    self.delete_cloud_machines(deleted);
                }
                Ok(())
            }
            MutateParams::RenameDevice { device_id, name } => self
                .workspace
                .rename_device(&device_id, &name)
                .map_err(failed)
                .map(drop),
            MutateParams::RemoveDevice { device_id } => {
                if device_id == self.workspace.device_id() {
                    return Err(RpcError::BadParams("cannot remove this device".into()));
                }
                self.workspace
                    .delete_device(&device_id)
                    .map_err(failed)
                    .map(drop)
            }
            MutateParams::SetMesh {
                agents,
                device_id,
                takes_work,
            } => {
                if let Some(on) = agents {
                    self.workspace.set_mesh_agents(on);
                }
                match (device_id, takes_work) {
                    (Some(device), Some(on)) => self
                        .workspace
                        .set_mesh_takes_work(&device, on)
                        .map_err(failed),
                    (None, None) => Ok(()),
                    _ => Err(RpcError::BadParams(
                        "takesWork needs a deviceId, and a deviceId needs takesWork".into(),
                    )),
                }
            }
            MutateParams::SetChatContinuedTo { chat_id, to } => {
                let to = chat_continuation::checked_link(to)?;
                match self.workspace.set_chat_continued_to(&chat_id, &to) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(RpcError::Failed("That session no longer exists".into())),
                    Err(error) => Err(failed(error)),
                }
            }
            MutateParams::SetChatSnooze { chat_id, until } => self
                .workspace
                .set_chat_snooze(&chat_id, until)
                .map_err(failed),
            MutateParams::SetChatNotifyLevel { chat_ids, level } => self
                .workspace
                .set_chat_notify_level(&chat_ids, level)
                .map_err(failed),
            MutateParams::SetHiveBug {
                chat_id,
                species,
                space_ids,
                github_repos,
                purpose,
                hue,
                template,
                template_tz,
                rejoin,
            } => (if rejoin {
                self.workspace
                    .rejoin_hive_bug(&chat_id, species, &space_ids, &github_repos)
            } else {
                self.workspace
                    .set_hive_bug(&chat_id, species, &space_ids, &github_repos)
            })
            .and_then(|()| match purpose {
                Some(purpose) => self.workspace.set_hive_purpose(&chat_id, &purpose),
                None => Ok(()),
            })
            .and_then(|()| match hue {
                Some(hue) => self.workspace.set_hive_hue(&chat_id, hue),
                None => Ok(()),
            })
            .map(|()| {
                // A template this row can't keep costs the template, not
                // the bug: it is then a plain one.
                if let Some(template) = template
                    && let Err(error) = self.workspace.set_hive_template(
                        &chat_id,
                        &template,
                        template_tz.as_deref(),
                    )
                {
                    tracing::warn!(%error, chat = %chat_id, "couldn't keep the bug's template");
                }
            })
            .map_err(failed),
            MutateParams::RemoveHiveBug { chat_id } => {
                self.workspace.remove_hive_bug(&chat_id).map_err(failed)
            }
            MutateParams::SetHivePullRequestNews { chat_id, on } => self
                .workspace
                .set_hive_pull_request_news(&chat_id, on)
                .map_err(failed),
            MutateParams::SetHivePaused { chat_id, paused } => self
                .workspace
                .set_hive_paused(&chat_id, paused)
                .map_err(failed),
            MutateParams::SetHiveTidyNotes { chat_id, on } => self
                .workspace
                .set_hive_tidy_notes(&chat_id, on)
                .map_err(failed),
            MutateParams::SetHivePurpose { chat_id, purpose } => self
                .workspace
                .set_hive_purpose(&chat_id, &purpose)
                .map_err(failed),
            MutateParams::SnoozeHiveNeed {
                chat_id,
                item,
                until_ms,
                restore,
            } => {
                use halterio_doc::NeedPutOff;
                let put_off = match (restore, until_ms) {
                    (true, _) => NeedPutOff::Restore,
                    (false, Some(until)) => NeedPutOff::Until(until),
                    (false, None) => NeedPutOff::LetGo,
                };
                self.workspace
                    .snooze_hive_need(&chat_id, &item, put_off)
                    .map_err(failed)
            }
            MutateParams::SaveHiveTemplate {
                id,
                name,
                description,
                purpose,
                rules,
                crew,
            } => self
                .workspace
                .save_hive_template(&halterio_proto::hive::own_templates::OwnTemplate {
                    id,
                    name,
                    description,
                    purpose,
                    rules,
                    crew,
                    created_at: chrono::Utc::now(),
                })
                .map_err(failed),
            MutateParams::RemoveHiveTemplate { id } => {
                self.workspace.remove_hive_template(&id).map_err(failed)
            }
            MutateParams::AdoptIntoCrew {
                chat_id,
                bug_chat_id,
            } => self.adopt_into_crew_op(chat_id, bug_chat_id),
            MutateParams::ReleaseFromCrew {
                chat_id,
                bug_chat_id,
            } => self.release_from_crew_op(chat_id, bug_chat_id),
            // H13: on the bug's host, the needs of all its conversations
            // are merged into its row; elsewhere, written as given.
            MutateParams::SetHiveNeeds { chat_id, needs } => {
                if self.sessions.sync_hive_needs(&chat_id, &needs) {
                    Ok(())
                } else {
                    self.workspace
                        .set_hive_needs(&chat_id, &needs)
                        .map(drop)
                        .map_err(failed)
                }
            }
            MutateParams::SetHiveThread {
                chat_id,
                bug_chat_id,
            } => self.set_hive_thread_op(chat_id, bug_chat_id),
            MutateParams::SetSettleOnMerge { on } => {
                self.workspace.set_settle_on_merge(on);
                Ok(())
            }
            MutateParams::SetChatSettleOnMerge { chat_id, on } => self
                .workspace
                .set_chat_settle_on_merge(&chat_id, on)
                .map_err(failed),
            MutateParams::SetSettleIdleDays { days } => {
                self.workspace.set_settle_idle_days(days).map_err(failed)
            }
            MutateParams::SetAutoFixCi { on } => {
                self.workspace.set_auto_fix_ci(on);
                Ok(())
            }
            MutateParams::SetChatAutoFixCi { chat_id, url, on } => self
                .workspace
                .set_pull_request_auto_fix(&chat_id, &url, on)
                .map_err(failed),
            MutateParams::SetLimitResume { on } => {
                self.workspace.set_limit_resume(on);
                Ok(())
            }
            MutateParams::SetChatLimitResume { chat_id, on } => self
                .workspace
                .set_chat_limit_resume(&chat_id, on)
                .map_err(failed),
            MutateParams::SetTurnRetry { on } => {
                self.workspace.set_turn_retry(on);
                Ok(())
            }
            MutateParams::SetPromptSuggestions { on } => {
                self.workspace.set_prompt_suggestions(on);
                Ok(())
            }
            MutateParams::LinkChatPullRequest {
                chat_id,
                url,
                by_agent,
            } => {
                use halterio_proto::session_pull_requests::PullRequestLinkSource::{Agent, Manual};
                let source = if by_agent { Agent } else { Manual };
                self.workspace
                    .link_pull_request(&chat_id, &url, source)
                    .map(drop)
                    .map_err(failed)
            }
            MutateParams::UnlinkChatPullRequest { chat_id, url } => self
                .workspace
                .unlink_pull_request(&chat_id, &url)
                .map(drop)
                .map_err(failed),
            MutateParams::MarkChatSeen { chat_id, at } => {
                let at = at
                    .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
                    .unwrap_or_else(chrono::Utc::now);
                self.workspace
                    .mark_chat_seen(&chat_id, at)
                    .map_err(failed)
                    .map(drop)
            }
        }
    }
}

/// An RPC rejection is scoped to the requested capability. Only a broken
/// transport means the shared device link itself cannot carry other calls.
fn should_invalidate_link(error: &RpcError) -> bool {
    matches!(error, RpcError::Closed | RpcError::Transport(_))
}

fn change_request_rpc_error(error: ChangeRequestError) -> RpcError {
    let code = match error {
        ChangeRequestError::CliUnavailable => capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE,
        ChangeRequestError::Authentication => capability_errors::PULL_REQUESTS_AUTHENTICATION,
        ChangeRequestError::RateLimited => capability_errors::PULL_REQUESTS_RATE_LIMITED,
        ChangeRequestError::Timeout => capability_errors::PULL_REQUESTS_TIMEOUT,
        ChangeRequestError::Decode => capability_errors::PULL_REQUESTS_DECODE,
        ChangeRequestError::RepositoryUnavailable
        | ChangeRequestError::UnsupportedRepository
        | ChangeRequestError::CommandFailed => capability_errors::PULL_REQUESTS_COMMAND_FAILED,
    };
    RpcError::Capability(code.into())
}

/// Reply deadline for a relay-forwarded unary call. The relay is WebSocket
/// frames through a DO: a dropped frame (host socket replaced mid-call, DO
/// restart) loses the reply SILENTLY — the DO's auto-pong keeps the client
/// socket looking healthy — and an unbounded await wedged callers forever
/// (the composer's permanent "Sending…", 2026-08-18). Network-bound git and
/// update methods get a long leash; worktree creation checks out a full tree;
/// everything else is interactive and must fail fast.
/// The CLI installs running on this engine, one per harness. Shared (cheap
/// clone) so an install's guard can live in its own task: the install keeps
/// going when the caller that asked for it goes away (a Providers page
/// reopened mid-install, the app quitting), and `ListHarnesses` reports it
/// through [`HarnessDescriptor::installing`](crate::registry::HarnessDescriptor).
#[derive(Default, Clone)]
pub(crate) struct Installations(
    std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<HarnessId, halterio_harness::CancellationToken>>,
    >,
);

struct Installing {
    installs: Installations,
    harness: HarnessId,
    cancel: halterio_harness::CancellationToken,
}
impl Drop for Installing {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.installs
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.harness);
    }
}
impl Installations {
    fn begin(&self, harness: HarnessId) -> Result<Installing, RpcError> {
        let mut installs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if installs.contains_key(&harness) {
            return Err(RpcError::Failed("already installing".into()));
        }
        let cancel = halterio_harness::CancellationToken::new();
        installs.insert(harness, cancel.clone());
        Ok(Installing {
            installs: self.clone(),
            harness,
            cancel,
        })
    }
    fn cancel(&self, harness: HarnessId) {
        if let Some(cancel) = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&harness)
        {
            cancel.cancel();
        }
    }
    /// Whether `harness`'s CLI is being installed right now.
    pub(crate) fn running(&self, harness: HarnessId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&harness)
    }
}

/// Run `harness`'s install in a task of its own (see [`Installations`]) and
/// answer with the device's catalog once it ends.
async fn run_install_detached(
    registry: std::sync::Arc<HarnessRegistry>,
    harness: HarnessId,
) -> Result<Vec<crate::registry::HarnessDescriptor>, RpcError> {
    let installing = registry.installs.begin(harness)?;
    let task = tokio::spawn(async move {
        let cancel = installing.cancel.clone();
        let result =
            install_harness_with(&registry, harness, || run_requested_install(harness, cancel))
                .await;
        // The catalog is read after the guard is gone, so it no longer
        // reports this install as running.
        drop(installing);
        result.map(|()| registry.descriptors())
    });
    task.await
        .map_err(|error| RpcError::Failed(format!("install task failed: {error}")))?
}

async fn run_requested_install(
    harness: HarnessId,
    cancel: halterio_harness::CancellationToken,
) -> Result<(), halterio_harness::HarnessError> {
    #[cfg(test)]
    if let Ok(script) = std::env::var(format!("HALTERIO_INSTALLER_COMMAND_{harness:?}").to_uppercase())
    {
        return halterio_harness::install::install_with_command(harness, &script, cancel).await;
    }
    halterio_harness::install::install_harness(harness, cancel).await
}

async fn install_harness_with<F, Fut>(
    registry: &HarnessRegistry,
    harness: HarnessId,
    install: F,
) -> Result<(), RpcError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), halterio_harness::HarnessError>>,
{
    // A Cloud device registers only Codex + Claude Code; installing anything
    // else would put a CLI on it that nothing may run (or probe).
    if !registry.is_registered(harness) {
        return Err(RpcError::Failed(format!(
            "{harness:?} is not available on this device"
        )));
    }
    if !halterio_harness::install::can_install(harness) {
        return Err(RpcError::Failed(
            "No supported installer or required tools available on this device".into(),
        ));
    }
    install()
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))
}

/// The device-addressed call on `client`: streams are proxied item by item,
/// unary calls get [`forward_deadline`]. `invalidate` drops a link that
/// failed or went silent, so the next call re-dials.
async fn forward_via(
    client: std::sync::Arc<halterio_rpc::RpcClient>,
    target: &str,
    method: &str,
    params: serde_json::Value,
    invalidate: &(dyn Fn() + Sync),
) -> Result<RpcReply, RpcError> {
    if is_stream_method(method) {
        // Streams are unbounded by design (a quiet WATCH_* is healthy);
        // only unary calls below get the reply deadline.
        if matches!(
            method,
            methods::OWN_VOICE_V2
                | methods::WATCH_CHECKOUT_CHANGE_REQUEST
                | methods::WATCH_WORKSPACE_GIT_STATUS
                | methods::WATCH_HARNESS_UPDATES
        ) {
            let rx = match client.subscribe_checked(method, params).await {
                Ok(rx) => rx,
                Err(err) => {
                    if should_invalidate_link(&err) {
                        invalidate();
                    }
                    return Err(err);
                }
            };
            let stream = futures::stream::unfold((rx, client), |(mut rx, client)| async move {
                rx.recv().await.map(|item| (item, (rx, client)))
            });
            return Ok(RpcReply::Stream(stream.boxed()));
        }
        let rx = match client.subscribe_scoped(method, params).await {
            Ok(rx) => rx,
            Err(err) => {
                if should_invalidate_link(&err) {
                    invalidate();
                }
                return Err(err);
            }
        };
        // Pipe remote items; the held client keeps the link's RpcClient alive for
        // the stream's lifetime. A remote error just ends the stream (the relay
        // link-down path fails pending calls; stream receivers close).
        let stream = futures::stream::unfold((rx, client), |(mut rx, client)| async move {
            rx.recv().await.map(|item| (item, (rx, client)))
        });
        return Ok(RpcReply::Stream(stream.boxed()));
    }
    let deadline = forward_deadline(method);
    match tokio::time::timeout(deadline, client.call(method, params)).await {
        Ok(Ok(value)) => Ok(RpcReply::Value(value)),
        Ok(Err(err)) => {
            if should_invalidate_link(&err) {
                invalidate();
            }
            Err(err)
        }
        Err(_) => {
            // No reply inside the deadline. The link may be a zombie — the
            // relay's auto-pong keeps a dead host socket looking alive
            // (ws3 auto-pong incident) — so drop it; the next call re-dials.
            // NOTE: the remote may still complete the forwarded work; the
            // caller sees a retryable failure instead of hanging forever
            // (the "Sending…" wedge, 2026-08-18).
            invalidate();
            Err(RpcError::Transport(format!(
                "no reply from device {target} for {method} within {}s",
                deadline.as_secs()
            )))
        }
    }
}

/// Whether a forwarded call may wake a stopped Cloud computer: only one that
/// does something the person asked for. Reads never do, whatever their
/// scope: `observe` and `review` calls, watches (a panel resubscribes every
/// few seconds while its host is away), and the listing, searching and
/// reading a chat view or the Files panel does on its own. Neither does
/// housekeeping that means nothing on a stopped machine (closing or resizing
/// a terminal, cancelling). Otherwise an open window keeps waking a machine
/// the edge just put to sleep for idleness.
fn wakes_cloud_computer(method: &str) -> bool {
    use halterio_remote::Scope;
    use halterio_remote::policy::{Rule, rule};
    const READS: &[&str] = &[
        "List",
        "Search",
        "Read",
        "Get",
        "Watch",
        "Subscribe",
        "Warm",
        "Poll",
        "Check",
        "Release",
        "Renew",
    ];
    if matches!(rule(method), Rule::Remote(Scope::Observe | Scope::Review))
        || is_stream_method(method)
        || READS.iter().any(|prefix| method.starts_with(prefix))
    {
        return false;
    }
    !matches!(
        method,
        methods::RESIZE_TERMINAL
            | methods::CLOSE_TERMINAL
            | methods::STOP_CHAT_PROGRAM
            | methods::CANCEL_INSTALL
            | methods::CANCEL_AGENT_LOGIN
            | methods::CANCEL_HARNESS_UPDATE
            | methods::DISMISS_HARNESS_UPDATE
    )
}

/// `Mutate` ops a chat view sends on its own: one on a chat whose Cloud
/// computer is stopped is not worth waking it for (it fails as unreachable,
/// which the sender only logs).
fn mutate_wakes_cloud_computer(op: &str) -> bool {
    !matches!(op, "markChatSeen" | "trashChat")
}

fn forward_deadline(method: &str) -> std::time::Duration {
    if method == methods::PREPARE_VOICE_V2 {
        return Duration::from_secs(65);
    }
    if method == methods::NEGOTIATE_VOICE_V2 {
        return Duration::from_secs(95);
    }
    if let Some(deadline) = chat_continuation::deadline(method) {
        return deadline;
    }
    use std::time::Duration;
    match method {
        methods::CLONE_REPO
        | methods::CLONE_PROJECT_COPY
        // Clones the project when it isn't there.
        | methods::PREPARE_CHAT_HANDOFF
        | methods::FETCH_ALL
        | methods::APPLY_UPDATE => {
            Duration::from_secs(15 * 60)
        }
        methods::INSTALL_HARNESS => Duration::from_secs(15 * 60),
        // A clone there, then up to 1 GB of files.
        methods::HAND_OFF_CHAT => Duration::from_secs(60 * 60),
        // Unpacking, a worktree and its hooks.
        methods::RECEIVE_CHAT_HANDOFF => Duration::from_secs(10 * 60),
        methods::PUT_CHAT_HANDOFF_CHUNK | methods::START_HANDED_OFF_CHAT => {
            Duration::from_secs(60)
        }
        // A full fleet of enabled providers is checked two at a time; each
        // provider may need both a CLI probe and a network request.
        methods::CHECK_HARNESS_UPDATES => Duration::from_secs(4 * 60),
        // Leave headroom beyond the provider's 15-minute mutation timeout for
        // queueing, verification, and the relayed response itself.
        methods::APPLY_HARNESS_UPDATE => Duration::from_secs(20 * 60),
        methods::CREATE_WORKTREE => Duration::from_secs(120),
        // A read may wait two minutes for its text (DAN-113).
        methods::READ_CHAT_PROGRAM_OUTPUT => Duration::from_secs(130),
        // T17: git init, then up to 60 s of `gh repo create`.
        methods::CREATE_REPO => Duration::from_secs(90),
        // Walks every worktree; a cleanup runs teardown Actions too.
        methods::GET_STORAGE_USAGE | methods::CLEAN_UP_STORAGE => Duration::from_secs(300),
        // A worktree, then the harness forking its session (60 s at most).
        methods::FORK_CHAT_AT | methods::EDIT_CHAT_MESSAGE => Duration::from_secs(150),
        // IM37: a two-minute shallow clone, then the copy.
        methods::PREVIEW_SKILL | methods::INSTALL_SKILL | methods::UPDATE_SKILL => {
            Duration::from_secs(150)
        }
        // Three 30-second title attempts and model discovery.
        methods::REGENERATE_CHAT_TITLE => Duration::from_secs(120),
        // Allow the adapter discovery budget plus relay and shutdown overhead.
        methods::LIST_MODELS | methods::LIST_COMMANDS => Duration::from_secs(100),
        // The commit writer's 90 s, a commit's hooks (5 min), push (3 min)
        // and `gh` (1 min), and a discard's captures (web-app.md §5.5).
        methods::DRAFT_COMMIT_MESSAGE => Duration::from_secs(100),
        methods::COMMIT_CHECKOUT => Duration::from_secs(10 * 60),
        // A fetch (60 s) and the counts; a pull's own fetch and merge,
        // checkout hooks included (3 min).
        methods::GET_CHECKOUT_UPSTREAM => Duration::from_secs(90),
        methods::PULL_CHECKOUT => Duration::from_secs(4 * 60),
        methods::DISCARD_WORKING_TREE => Duration::from_secs(2 * 60),
        _ => Duration::from_secs(30),
    }
}

/// How long this device forwards a remote login's callback at most — the
/// running engine reaps an abandoned login after the same 15 minutes.
const LOGIN_TUNNEL_TTL: Duration = Duration::from_secs(15 * 60);

/// ControlRpc methods that honor `targetDeviceId` (feature-inventory §2.1). Extend this
/// list (plus [`is_stream_method`] for streams) to make more of the surface
/// device-addressable — the handlers themselves need no changes.
pub(crate) fn forwardable(method: &str) -> bool {
    if voice_remote::handles(method) {
        return true;
    }
    // A session's sandbox is its host's.
    if crate::cloud_sandbox::dispatch::forwardable(method) {
        return true;
    }
    // A chat's programs run in terminals on its host (DAN-113).
    if chat_programs::forwardable(method) {
        return true;
    }
    // A continuation's steps run on the two computers it names (DAN-130).
    if chat_continuation::forwardable(method) {
        return true;
    }
    matches!(
        method,
        methods::FORK_SIDE_CHAT
            | methods::FORK_CHAT_AT
            | methods::EDIT_CHAT_MESSAGE
            // A session is sent by its host, and taken by the target.
            | methods::HAND_OFF_CHAT
            | methods::PREPARE_CHAT_HANDOFF
            | methods::PUT_CHAT_HANDOFF_CHUNK
            | methods::RECEIVE_CHAT_HANDOFF
            | methods::START_HANDED_OFF_CHAT
            // A refused run runs again on its chat's host (DAN-118).
            | methods::RERUN_AT_LEVEL
            | methods::LIST_CLI_SESSIONS
            | methods::IMPORT_CLI_SESSION
            | methods::LIST_HARNESSES
            | methods::INSTALL_HARNESS
            | methods::CANCEL_INSTALL
            | methods::GET_TITLE_SETTINGS
            | methods::SET_TITLE_SETTINGS
            | methods::GET_WRITING_SETTINGS
            | methods::SET_WRITING_SETTINGS
            | methods::REGENERATE_CHAT_TITLE
            | methods::GET_COMMIT_CREDIT
            | methods::SET_COMMIT_CREDIT
            // The shell is spawned by the device that opens the terminal.
            | methods::GET_TERMINAL_SHELL
            | methods::SET_TERMINAL_SHELL
            | methods::SET_HARNESS_ENABLED
            | methods::LIST_MODELS
            | methods::LIST_SKILLS
            // IM37: a computer's own `~/.agents/skills`.
            | methods::LIST_GLOBAL_SKILLS
            | methods::PREVIEW_SKILL
            | methods::INSTALL_SKILL
            | methods::UPDATE_SKILL
            | methods::REMOVE_SKILL
            | methods::LIST_COMMANDS
            | methods::QUEUE_COMMAND
            // The chat's host owns the wait; controllers only ask it to act.
            | methods::LIMIT_RESUME
            | methods::TURN_RETRY
            // The subagent runs in the chat host's runtime.
            | methods::STOP_SUBAGENT
            // The host owns the goal row and runs its loop.
            | methods::GOAL
            // Only the host writes the chat's messages.
            | methods::SET_CHAT_WAITING
            | methods::RESOLVE_DIALOG
            | methods::TAKE_PROJECT_ACTION_SETUP
            | methods::WATCH_DOC_MESSAGES
            // The queue lives on the chat doc, and only its host may send from
            // it — same addressing as the command ledger next door.
            | methods::WATCH_QUEUE
            | methods::QUEUE_MESSAGE
            | methods::UPDATE_QUEUED_MESSAGE
            | methods::SET_QUEUED_MESSAGE_TIME
            | methods::BEGIN_QUEUED_MESSAGE_EDIT
            | methods::RENEW_QUEUED_MESSAGE_EDIT
            | methods::FINISH_QUEUED_MESSAGE_EDIT
            | methods::MOVE_QUEUED_MESSAGE
            | methods::REMOVE_QUEUED_MESSAGE
            | methods::SEND_QUEUED_MESSAGE_NOW
            | methods::STEER_QUEUED_MESSAGE_NOW
            // Repos/worktrees/folders are device-local filesystem state.
            | methods::LIST_REPOS
            | methods::ADD_REPO
            | methods::CLONE_REPO
            // Answered by the Cloud device, which holds the GitHub grant.
            | methods::LIST_GITHUB_REPOS
            | methods::CREATE_REPO
            | methods::GITHUB_CLI_STATUS
            | methods::LIST_BRANCHES
            | methods::LIST_REFS
            | methods::LIST_GIT_HISTORY
            | methods::SEARCH_GIT_HISTORY
            | methods::RESOLVE_GIT_AVATARS
            | methods::FETCH_ALL
            | methods::SWITCH_REF
            | methods::LIST_FOLDERS
            | methods::GET_WORKTREE_SETTINGS
            | methods::SET_WORKTREE_SETTINGS
            | methods::LIST_DRIVES
            | methods::SEARCH_HOME_FOLDERS
            | methods::RELEASE_HOME_FOLDER_SEARCH
            | methods::SEARCH_FILES
            | methods::LIST_WORKSPACE_DIRECTORY
            | methods::SEARCH_WORKSPACE_FILES
            | methods::WARM_WORKSPACE_SEARCH
            | methods::SEARCH_WORKSPACE_CONTENT
            // IM5: a device answers from its own message index.
            | methods::SEARCH_MESSAGES
            | methods::READ_WORKSPACE_IMAGE
            | methods::READ_WORKSPACE_FILE
            // Design assets come from the checkout on the chat's host device.
            | methods::READ_DESIGN_ASSET
            | methods::WRITE_DESIGN_EXPORT
            | methods::WRITE_DESIGN_CANVAS
            | methods::DELETE_WORKSPACE_ENTRY
            | methods::MOVE_WORKSPACE_ENTRY
            | methods::WRITE_WORKSPACE_FILE
            | methods::WATCH_WORKSPACE_FILES
            | methods::CREATE_WORKTREE
            | methods::DELETE_WORKTREE
            // A chat's checkout lives on the chat's host (O6).
            | methods::GET_CHAT_CHECKOUT
            // A bug's home is on the bug's host.
            | methods::HIVE_FILES
            | methods::WRITE_HIVE_FILE
            // Its host measures a bug's outcome and counts its turns (H20).
            | methods::HIVE_OUTCOME
            | methods::APPROVE_HIVE_OUTCOME
            | methods::REMOVE_CHAT_WORKTREE
            // Settings → Storage measures and cleans the computer it names.
            | methods::GET_STORAGE_USAGE
            | methods::CLEAN_UP_STORAGE
            // Project Actions live in the owning engine's private profile store.
            | methods::LIST_PROJECT_ACTIONS
            | methods::UPSERT_PROJECT_ACTION
            | methods::DELETE_PROJECT_ACTION
            | methods::RUN_PROJECT_ACTION
            // So do project variables (IM17); a value is never revealed to
            // another device.
            | methods::GET_PROJECT_ENVIRONMENT
            | methods::SET_PROJECT_VARIABLES
            | methods::CREATE_WORKTREE_INCLUDE
            // A project copy (T14) reads on the project's computer and clones
            // and writes on the target; `CopyProject` itself runs here.
            | methods::GET_PROJECT_COPY_PLAN
            | methods::READ_PROJECT_COPY_FILE
            | methods::CLONE_PROJECT_COPY
            | methods::WRITE_PROJECT_COPY_FILE
            // Connectors are the computer's own; a token reaches it only
            // over Direct Link (`secret_requests::refused_over_relay`).
            | methods::LIST_CONNECTORS
            | methods::SAVE_CONNECTOR
            | methods::REMOVE_CONNECTOR
            // Checkout diffs are produced on the device holding the checkout.
            | methods::WATCH_CHECKOUT_DIFFS
            | methods::WATCH_CHECKOUT_DIFF_STATS
            | methods::WATCH_WORKSPACE_GIT_STATUS
            | methods::WATCH_CHECKOUT_CHANGE_REQUEST
            | methods::LIST_CHANGE_REQUEST_PAGE
            | methods::GET_CHANGE_REQUEST_REPOSITORY
            | methods::GET_CHANGE_REQUEST
            | methods::GET_CHANGE_REQUEST_DIFF
            | methods::POST_CHANGE_REQUEST_COMMENT
            | methods::GET_CHECKOUT_DIFF
            | methods::DISCARD_WORKING_TREE
            | methods::DRAFT_COMMIT_MESSAGE
            | methods::COMMIT_CHECKOUT
            | methods::GET_CHECKOUT_UPSTREAM
            | methods::PULL_CHECKOUT
            | methods::GET_CHECKOUT_FILE_DIFF_TEXT
            // Terminals live on the chat's host device.
            | methods::OPEN_TERMINAL
            | methods::SUBSCRIBE_TERMINAL
            | methods::WRITE_TERMINAL
            | methods::RESIZE_TERMINAL
            | methods::CLOSE_TERMINAL
            // Agent accounts are per-device CLI logins (the device switcher
            // retargets which device's logins are shown).
            | methods::LIST_AGENT_ACCOUNTS
            | methods::ACTIVATE_AGENT_ACCOUNT
            | methods::FORGET_AGENT_ACCOUNT
            | methods::SET_PROJECT_ACCOUNT
            | methods::START_AGENT_LOGIN
            | methods::COMPLETE_AGENT_LOGIN
            | methods::POLL_AGENT_LOGIN
            | methods::CANCEL_AGENT_LOGIN
            | methods::RELAY_AGENT_LOGIN_CALLBACK
            // Uploads/attachments target the chat's host device (the agent reads
            // the committed file from that device's disk).
            | methods::UPLOAD_CHUNK
            | methods::UPLOAD_COMMIT
            | methods::READ_ATTACHMENT_CHUNK
            // Updates report/apply on the device whose binary they concern.
            | methods::UPDATE_STATUS
            | methods::APPLY_UPDATE
            // The computer's own CPU, memory and disk (T16).
            | methods::MACHINE_USAGE
            | methods::WATCH_HARNESS_UPDATES
            | methods::CHECK_HARNESS_UPDATES
            | methods::APPLY_HARNESS_UPDATE
            | methods::CANCEL_HARNESS_UPDATE
            | methods::DISMISS_HARNESS_UPDATE
            | methods::SET_HARNESS_UPDATE_POLICY
            // Automations are owned by the device that runs them. Agent
            // reports and proposals stay on the agent's own engine.
            | methods::WATCH_AUTOMATIONS
            | methods::LIST_AUTOMATIONS
            | methods::SAVE_AUTOMATION
            | methods::DELETE_AUTOMATION
            | methods::SET_AUTOMATION_ENABLED
            | methods::RUN_AUTOMATION
            | methods::LIST_AUTOMATION_RUNS
            | methods::UPDATE_AUTOMATION_RUN
            | methods::CANCEL_AUTOMATION_RUN
            | methods::GET_AUTOMATION_MEMORY
            | methods::SET_AUTOMATION_MEMORY
            | methods::RESOLVE_AUTOMATION_CHANGE
            | methods::TEST_AUTOMATION_PREFLIGHT
            | methods::LIST_AUTOMATION_PROMPT_FILES
            | methods::CONFIGURE_AUTOMATIONS
            | methods::CONNECT_AUTOMATION_INTEGRATION
            | methods::DISCONNECT_AUTOMATION_INTEGRATION
            | methods::LIST_LINEAR_TEAMS
            // H15: a webhook's key is set on its computer, over Direct Link
            // only (`secret_requests::refused_over_relay`). Delivering a call
            // isn't forwardable at all.
            | methods::SET_AUTOMATION_WEBHOOK_KEY
            // The Halterio bot's task settings are the computer's; a task
            // itself is delivered on it only.
            | methods::GET_BOT_TASK_SETTINGS
            | methods::SET_BOT_TASK_SETTINGS
            // A chat's secret cards are answered on its host (Direct Link only;
            // see the relay check in `handle`).
            | methods::WATCH_SECRET_REQUESTS
            | methods::ANSWER_SECRET_REQUEST
    )
}

/// Forwardable methods whose reply is a stream (proxied item-by-item).
fn is_stream_method(method: &str) -> bool {
    if method == methods::OWN_VOICE_V2 || crate::cloud_sandbox::dispatch::is_stream(method) {
        return true;
    }
    matches!(
        method,
        methods::WATCH_DOC_MESSAGES
            | methods::WATCH_SECRET_REQUESTS
            | methods::WATCH_QUEUE
            | methods::SUBSCRIBE_TERMINAL
            | methods::WATCH_CHAT_PROGRAMS
            | methods::WATCH_CHECKOUT_DIFFS
            | methods::WATCH_CHECKOUT_DIFF_STATS
            | methods::WATCH_WORKSPACE_GIT_STATUS
            | methods::WATCH_CHECKOUT_CHANGE_REQUEST
            | methods::WATCH_WORKSPACE_FILES
            | methods::UPDATE_STATUS
            | methods::WATCH_HARNESS_UPDATES
            | methods::WATCH_AUTOMATIONS
    )
}

/// A watch receiver as a stream: current value first, then every change.
fn watch_stream<T>(rx: watch::Receiver<T>) -> BoxStream<'static, serde_json::Value>
where
    T: serde::Serialize + Clone + Send + Sync + 'static,
{
    futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
        if emitted {
            rx.changed().await.ok()?;
        }
        let value = {
            let borrowed = rx.borrow_and_update();
            serde_json::to_value(&*borrowed).ok()?
        };
        Some((value, (rx, true)))
    })
    .boxed()
}

/// The checkout-diff watch reduced to counts: first value, then only when a
/// count changes. Patch-only edits (same totals) send nothing.
fn diff_stats_stream(
    rx: watch::Receiver<Vec<halterio_proto::CheckoutDiff>>,
) -> BoxStream<'static, serde_json::Value> {
    futures::stream::unfold(
        (rx, None::<Vec<halterio_proto::CheckoutDiffStat>>),
        |(mut rx, previous)| async move {
            loop {
                if previous.is_some() {
                    rx.changed().await.ok()?;
                }
                let stats: Vec<halterio_proto::CheckoutDiffStat> =
                    rx.borrow_and_update().iter().map(Into::into).collect();
                if previous.as_ref() != Some(&stats) {
                    let value = serde_json::to_value(&stats).ok()?;
                    return Some((value, (rx, Some(stats))));
                }
            }
        },
    )
    .boxed()
}

/// The transcript watch as delta frames (`halterio_doc::transcript_delta`): a
/// full `reset` first, then only changed entries per commit — the whole-Vec
/// serialization here was the per-tick cost that scaled with transcript size.
fn doc_messages_stream(
    rx: watch::Receiver<crate::doc_host::TranscriptSnapshot>,
    doc: std::sync::Arc<halterio_doc::SessionDoc>,
) -> BoxStream<'static, serde_json::Value> {
    use halterio_doc::transcript_delta::{TranscriptFrame, diff_transcript};
    futures::stream::unfold(
        (
            rx,
            None::<crate::doc_host::TranscriptSnapshot>,
            doc,
            (None, None),
            halterio_doc::TranscriptBaseline::default(),
        ),
        |(mut rx, mut prev, doc, mut previous_meta, mut opening_baseline)| async move {
            loop {
                if prev.is_some() {
                    rx.changed().await.ok()?;
                }
                // Watchers retain the immutable published snapshot. Each
                // connection used to deep-copy the entire transcript here.
                let current = rx.borrow_and_update().clone();
                let frame = match prev.as_ref() {
                    None => TranscriptFrame::reset(&current.entries),
                    Some(prev) => diff_transcript(&prev.entries, &current.entries),
                };
                let replay_baseline = match prev.as_ref() {
                    None => {
                        opening_baseline = halterio_doc::TranscriptBaseline::capture(&current.entries);
                        Some(opening_baseline.clone())
                    }
                    Some(prev)
                        if !std::sync::Arc::ptr_eq(
                            &prev.replay_baseline,
                            &current.replay_baseline,
                        ) =>
                    {
                        // The tracker only observes changes after attach; its
                        // baseline omits unchanged cached parts. Preserve this
                        // subscription's opening cutoff without capturing live
                        // appends or sharing another viewer's later cutoff.
                        // Ordinary live updates never rebuild this metadata.
                        let mut baseline = (*current.replay_baseline).clone();
                        for (entry, parts) in &opening_baseline.entries {
                            let merged = baseline.entries.entry(entry.clone()).or_default();
                            for (part, &len) in parts {
                                let cutoff = merged.entry(part.clone()).or_default();
                                *cutoff = (*cutoff).max(len);
                            }
                        }
                        Some(baseline)
                    }
                    _ => None,
                };
                prev = Some(current);
                // No-op commits (a second watcher attaching, command-only
                // changes) produce empty deltas — skip the frame entirely.
                let usage = doc.context_usage();
                let suggestion = doc.prompt_suggestion();
                let meta = (usage, suggestion.clone());
                if frame.is_empty_delta() && meta == previous_meta && replay_baseline.is_none() {
                    continue;
                }
                previous_meta = meta;
                let value = serde_json::to_value(halterio_doc::TranscriptUpdate {
                    frame,
                    context_usage: usage,
                    prompt_suggestion: suggestion,
                    replay_baseline,
                })
                .ok()?;
                return Some((value, (rx, prev, doc, previous_meta, opening_baseline)));
            }
        },
    )
    .boxed()
}

/// First paint reads only the local tail; full history is deferred until the
/// next stream poll. No network dependency or persisted truncation.
async fn opening_doc_messages_stream(
    host: crate::doc_host::DocHost,
    chat_id: String,
) -> Result<BoxStream<'static, serde_json::Value>, RpcError> {
    let (handle, preview) = tokio::task::spawn_blocking(move || {
        let handle = host.open(&chat_id)?;
        let entries = handle.doc().read_opening_tail(128)?;
        let mut preview = serde_json::to_value(halterio_doc::TranscriptUpdate {
            frame: halterio_doc::TranscriptFrame::reset(&entries),
            context_usage: handle.doc().context_usage(),
            prompt_suggestion: handle.doc().prompt_suggestion(),
            replay_baseline: Some(halterio_doc::TranscriptBaseline::capture(&entries)),
        })
        .map_err(|e| crate::EngineError::Other(e.to_string()))?;
        preview["historyPending"] = serde_json::Value::Bool(true);
        Ok::<_, crate::EngineError>((handle, preview))
    })
    .await
    .map_err(|e| RpcError::Failed(e.to_string()))?
    .map_err(|e| RpcError::Failed(e.to_string()))?;
    // Do not build the full mirror before yielding the preview.
    // The next poll attaches normally and begins with a complete
    // authoritative reset; subsequent frames use normal deltas.
    let full = futures::stream::once(async move {
        match tokio::task::spawn_blocking(move || (handle.watch_messages(), handle.doc_arc())).await
        {
            Ok((rx, doc)) => doc_messages_stream(rx, doc),
            Err(error) => {
                tracing::warn!(%error, "transcript opening failed");
                futures::stream::empty().boxed()
            }
        }
    })
    .flatten();
    Ok(futures::stream::once(async move { preview })
        .chain(full)
        .boxed())
}

/// Authentication-only RPC surface used while the headed app is waiting for a
/// production WorkOS session. Keeping this independent from [`EngineRpc`] lets
/// the UI show its sign-in and organization gates before identity-scoped Loro
/// stores are opened.
#[derive(Clone)]
pub struct AuthRpc {
    auth: Auth,
}

impl AuthRpc {
    pub fn new(auth: Auth) -> Self {
        Self { auth }
    }

    pub fn handles(method: &str) -> bool {
        matches!(
            method,
            methods::AUTH_STATUS
                | methods::SIGN_IN
                | methods::SIGN_IN_HEADLESS
                | methods::COMPLETE_SIGN_IN
                | methods::SIGN_OUT
                | methods::LIST_ORGS
                | methods::CREATE_ORG
                | methods::SELECT_ORG
        )
    }
}

#[async_trait]
impl RpcService for AuthRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::AUTH_STATUS => Ok(RpcReply::Stream(watch_stream(self.auth.watch_state()))),
            methods::SIGN_IN => {
                let url = self
                    .auth
                    .start_sign_in()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "url": url }))
            }
            methods::SIGN_IN_HEADLESS => {
                let url = self.auth.start_headless_sign_in();
                RpcReply::value(&serde_json::json!({ "url": url }))
            }
            methods::COMPLETE_SIGN_IN => {
                #[derive(Deserialize)]
                struct P {
                    code: String,
                }
                let p: P = parse_params(params)?;
                self.auth
                    .complete_sign_in(&p.code)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SIGN_OUT => {
                self.auth.sign_out();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::LIST_ORGS => {
                let orgs = self
                    .auth
                    .list_orgs()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "orgs": orgs }))
            }
            methods::CREATE_ORG => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                }
                let p: P = parse_params(params)?;
                self.auth
                    .create_org(&p.name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SELECT_ORG => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    organization_id: String,
                }
                let p: P = parse_params(params)?;
                self.auth
                    .select_org(&p.organization_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            _ => Err(RpcError::UnknownMethod(method.to_string())),
        }
    }
}

/// Where the edge is and as whom to call it for the signed-in person of this
/// runtime's organization: `(edge url, org id, bearer)`. `None` for a
/// runtime that can't use Cloud (local profile, development without an
/// edge, signed out, no organization).
pub(crate) fn person_edge(
    scope: WorkspaceScope,
    workspace: &WorkspaceHost,
    auth: Option<&Auth>,
) -> Option<(String, String, std::sync::Arc<dyn halterio_rpc::TokenSource>)> {
    if scope == WorkspaceScope::Local {
        return None;
    }
    let edge = workspace.edge()?;
    let org_id = match auth {
        Some(auth) if auth.workos_enabled() => match auth.state() {
            crate::auth::AuthState::SignedIn {
                org_id: Some(org_id),
                ..
            } => org_id,
            _ => return None,
        },
        // Development bearer: the profile's org scopes every room.
        _ => workspace.org_id().to_string(),
    };
    if org_id.trim().is_empty() {
        return None;
    }
    Some((edge.url.clone(), org_id, edge.token.clone()))
}

#[async_trait]
impl RpcService for EngineRpc {
    async fn handle(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        // A session on a paired host has no doc here: its chat-addressed
        // calls (the transcript watch, the queue) go to that host even when
        // the client didn't name it, as the account path opens the doc.
        if forwardable(method)
            && let Some(host) = self.paired_chat_host(&params)
            && let Some(map) = params.as_object_mut()
        {
            map.insert("targetDeviceId".into(), serde_json::json!(host));
        }
        // Mesh (M3): an agent's call names the device the agent runs on, so a
        // forward carries it, and is checked against the switches both here
        // and at the device it would start work on.
        if let Some(origin) = params
            .get_mut("agentOrigin")
            .and_then(serde_json::Value::as_object_mut)
            && !origin.get("deviceId").is_some_and(serde_json::Value::is_string)
        {
            origin.insert(
                "deviceId".into(),
                serde_json::json!(self.doc_host.device_id()),
            );
        }
        self.agent_gate(method, &mut params)?;
        self.mesh_gate(method, &params)?;
        self.screen_queue_command(method, &mut params)?;
        // Device-addressed routing: forward calls that target another device over its
        // relay. The target compares the id to its own, so forwards cannot loop.
        if forwardable(method)
            && let Some(target) = params.get("targetDeviceId").and_then(|v| v.as_str())
            && target != self.doc_host.device_id()
        {
            let target = target.to_string();
            // A secret goes to its host only over Direct Link (Noise), never
            // through the account relay, whose frames the edge can read.
            if crate::secret_requests::refused_over_relay(method)
                && !self
                    .peers
                    .as_ref()
                    .is_some_and(|peers| peers.is_host(&target) && peers.client(&target).is_some())
            {
                return Err(RpcError::Failed(
                    crate::secret_requests::RELAY_REFUSAL.into(),
                ));
            }
            // IM37: fetching and installing a skill, the same way.
            if crate::skills_manager::refused_over_relay(method)
                && !self
                    .peers
                    .as_ref()
                    .is_some_and(|peers| peers.is_host(&target) && peers.client(&target).is_some())
            {
                return Err(RpcError::Failed(
                    crate::skills_manager::RELAY_REFUSAL.into(),
                ));
            }
            // Settings → Providers' Cloud: its logins live in the vault.
            if crate::cloud_accounts::is_cloud_accounts_target(&target)
                && crate::cloud_accounts::handles(method)
            {
                return Box::pin(crate::cloud_accounts::dispatch(
                    self.cloud(),
                    self.agent_accounts.clone(),
                    method,
                    params,
                ))
                .await;
            }
            if (target.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX)
                || crate::cloud_accounts::is_cloud_accounts_target(&target))
                && let Some(reply) = self.answer_for_cloud(&target, method, &params).await
            {
                return reply;
            }
            // A Cloud computer's card on Providers: its accounts plus the
            // Cloud API keys.
            if crate::cloud_accounts::wants_keys(method, &params) {
                return Box::pin(self.accounts_with_cloud_keys(&target, method, params)).await;
            }
            if matches!(
                method,
                methods::START_AGENT_LOGIN
                    | methods::POLL_AGENT_LOGIN
                    | methods::COMPLETE_AGENT_LOGIN
                    | methods::CANCEL_AGENT_LOGIN
            ) {
                return self.forward_agent_login(&target, method, params).await;
            }
            if method == methods::QUEUE_COMMAND {
                return self.forward_queue_command(&target, params).await;
            }
            return self.forward(&target, method, params).await;
        }
        if matches!(
            method,
            methods::SIGN_OUT
                | methods::SELECT_ORG
                | methods::COMPLETE_AGENT_LOGIN
                | methods::ACTIVATE_AGENT_ACCOUNT
                | methods::FORGET_AGENT_ACCOUNT
        ) {
            self.voice.retire();
        }
        if voice_remote::handles(method) {
            return self.voice_remote(method, params).await;
        }
        if computer_use::handles(method) {
            return computer_use::dispatch(method, params).await;
        }
        if design::handles(method) {
            return self.design(method, params).await;
        }
        if html::handles(method) {
            return self.html(method, params).await;
        }
        if shown_images::handles(method) {
            return self.shown_images(method, params).await;
        }
        if agent_dialogs::handles(method) {
            return Box::pin(self.agent_dialogs(method, params)).await;
        }
        if pull_request_tool::handles(method) {
            return Box::pin(self.pull_request_tool(params)).await;
        }
        if simulators::handles(method) {
            return simulators::dispatch(method, params).await;
        }
        if session_import::handles(method) {
            return self.session_import(method, params).await;
        }
        if chat_fork::handles(method) {
            return self.chat_fork(method, params).await;
        }
        if chat_handoff::handles(method) {
            return Box::pin(self.chat_handoff(method, params)).await;
        }
        if chat_programs::handles(method) {
            return Box::pin(self.chat_programs(method, params)).await;
        }
        if crate::preview_links::handles(method) {
            return crate::preview_links::dispatch(self.previews.as_ref(), method, params).await;
        }
        if message_search::handles(method) {
            return self.message_search(params).await;
        }
        if automations::handles(method) {
            let Some(service) = &self.automations else {
                return Err(RpcError::Failed("automations are not available".into()));
            };
            return automations::dispatch(service, self.secret_requests.as_ref(), method, params)
                .await;
        }
        if bot_tasks::handles(method) {
            let Some(tasks) = &self.bot_tasks else {
                return Err(RpcError::Failed(
                    "Tasks aren’t available on this computer".into(),
                ));
            };
            return bot_tasks::dispatch(tasks, method, params).await;
        }
        // Halterio: customizations (docs/customizations.md).
        if crate::customizations::handles(method) {
            let Some(customizations) = &self.customizations else {
                return Err(RpcError::Failed("customizations are not available".into()));
            };
            return customizations.dispatch(method, params).await;
        }
        // Phone voice mode (`crate::transcribe`).
        if crate::transcribe::handles(method) {
            let Some(transcriber) = &self.transcriber else {
                return Err(RpcError::Failed(crate::transcribe::NO_WORKER.into()));
            };
            return transcriber.dispatch(method, params).await;
        }
        // Cloud sandboxes: the sandbox side (this engine is one), and the
        // host's manager (docs/design/cloud-sandboxes.md).
        if crate::cloud_sandbox::side::handles(method) {
            let Some(side) = &self.sandbox_side else {
                return Err(RpcError::Failed("this engine runs no sandbox work".into()));
            };
            return Box::pin(side.dispatch(method, params)).await;
        }
        if crate::cloud_sandbox::dispatch::handles(method) {
            let Some(sandboxes) = &self.cloud_sandboxes else {
                return Err(RpcError::Failed("Cloud sandboxes aren’t available here".into()));
            };
            return Box::pin(crate::cloud_sandbox::dispatch::dispatch(sandboxes, method, params))
                .await;
        }
        if crate::keep_awake::handles(method) {
            let Some(keep_awake) = &self.keep_awake else {
                return Err(RpcError::Failed("keep awake is not available".into()));
            };
            return keep_awake.dispatch(method, params).await;
        }
        // IM38: beside `ui-settings.json`, in the engine's data folder.
        if crate::notify_hook::handles(method) {
            let data_dir = self.ui_settings.as_deref().and_then(std::path::Path::parent);
            return crate::notify_hook::dispatch(data_dir, method, params).await;
        }
        if project_env::handles(method) {
            return self.project_env_call(method, params).await;
        }
        if project_copy::handles(method) {
            return self.project_copy_call(method, params).await;
        }
        if chat_continuation::handles(method) {
            return Box::pin(self.chat_continuation(method, params)).await;
        }
        if crate::connectors::handles(method) {
            return self.connectors_call(method, params).await;
        }
        if crate::skills_manager::handles(method) {
            return crate::skills_manager::dispatch(method, params).await;
        }
        if secret_requests::handles(method) {
            let Some(requests) = &self.secret_requests else {
                return Err(RpcError::Failed("secret requests are not available".into()));
            };
            return secret_requests::dispatch(requests, method, params).await;
        }
        if crate::wsl::handles(method) {
            let Some(wsl) = &self.wsl else {
                return Err(RpcError::Failed(
                    "WSL distros are only managed on the device itself".into(),
                ));
            };
            return wsl.dispatch(method, params).await;
        }
        if crate::remote_peers::handles(method) {
            let Some(peers) = &self.peers else {
                return Err(RpcError::Failed(
                    "Remote access is only managed on the device itself".into(),
                ));
            };
            return peers.dispatch(method, params).await;
        }
        if crate::remote_host::handles(method) {
            let Some(remote) = &self.remote else {
                return Err(RpcError::Failed(
                    "Remote access is only managed on the device itself".into(),
                ));
            };
            return remote.dispatch(method, params).await;
        }
        if AuthRpc::handles(method) {
            if method == methods::SIGN_OUT {
                // Take this computer off the account first, signed, while the
                // sign-in still works (E-04): every host drops its key. Then
                // end the sign-in itself (M-04).
                if let Some(remote) = &self.remote {
                    remote.revoke_own_entry().await;
                }
                if let Ok(auth) = self.auth() {
                    auth.end_session().await;
                }
            }
            return AuthRpc::new(self.auth()?.clone())
                .handle(method, params)
                .await;
        }
        // Cloud device + credential vault: IPC-only (never in `forwardable`),
        // acting for this runtime's signed-in user against the edge. Boxed so
        // its state stays out of this dispatcher's already-large frame.
        if method == methods::CLOUD_COMPUTER_CONNECT {
            return Box::pin(self.connect_cloud_computer(params)).await;
        }
        if cloud_computer_chat::handles(method) {
            return Box::pin(self.resolve_cloud_computer(params)).await;
        }
        if method == methods::CLOUD_COMPUTER_UPDATE {
            return Box::pin(self.update_cloud_computer(params)).await;
        }
        if method == methods::CLOUD_COMPUTER_DELETE {
            return Box::pin(self.delete_cloud_computer(params)).await;
        }
        if method == methods::CLOUD_COMPUTERS {
            return Box::pin(self.cloud_computers()).await;
        }
        if crate::cloud_client::handles(method) {
            let reply =
                Box::pin(crate::cloud_client::dispatch(self.cloud(), method, params)).await?;
            if crate::cloud_client::changes_providers(method)
                && let Some(sandboxes) = &self.cloud_sandboxes
            {
                sandboxes.forget_limits();
            }
            return Ok(reply);
        }
        match method {
            methods::ENGINE_INFO => RpcReply::value(&self.engine_info),
            methods::LIST_CLOUD_BRANCHES => Box::pin(self.cloud_branches(params)).await,
            methods::ENGINE_READY => RpcReply::value(&serde_json::json!({ "ready": true })),
            methods::LIST_HARNESSES => RpcReply::value(&self.registry.descriptors()),
            methods::INSTALL_HARNESS => {
                let p: ListModelsParams = parse_params(params)?;
                let descriptors = run_install_detached(self.registry.clone(), p.harness).await?;
                RpcReply::value(&descriptors)
            }
            methods::CANCEL_INSTALL => {
                let p: ListModelsParams = parse_params(params)?;
                self.registry.installs.cancel(p.harness);
                RpcReply::value(&serde_json::json!({}))
            }
            methods::GET_TITLE_SETTINGS => RpcReply::value(&self.registry.title_settings()),
            methods::GET_COMMIT_CREDIT => match self.registry.commit_credit() {
                Some(credit) => RpcReply::value(&credit.status()),
                None => Err(RpcError::Failed(
                    "Commit credit isn't available on this engine.".into(),
                )),
            },
            methods::SET_COMMIT_CREDIT => {
                #[derive(serde::Deserialize)]
                struct Params {
                    enabled: bool,
                }
                let p: Params = parse_params(params)?;
                let credit = self.registry.commit_credit().ok_or_else(|| {
                    RpcError::Failed("Commit credit isn't available on this engine.".into())
                })?;
                let status = credit
                    .set(p.enabled)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&status)
            }
            methods::GET_TERMINAL_SHELL | methods::SET_TERMINAL_SHELL => {
                let preferences = self.terminals.shell_preferences().ok_or_else(|| {
                    RpcError::Failed("Terminal shells aren't configurable on this engine.".into())
                })?;
                let status = if method == methods::SET_TERMINAL_SHELL {
                    let p: crate::terminal_shell::SetTerminalShellParams = parse_params(params)?;
                    preferences
                        .set(p.shell)
                        .map_err(|e| RpcError::Failed(e.to_string()))?
                } else {
                    preferences.status()
                };
                RpcReply::value(&status)
            }
            methods::GET_WRITING_SETTINGS => RpcReply::value(&self.registry.writing_settings()),
            methods::SET_WRITING_SETTINGS => {
                let p: halterio_proto::commit_checkout::WritingSettings = parse_params(params)?;
                self.registry
                    .set_writing_settings(p)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.writing_settings())
            }
            methods::SET_TITLE_SETTINGS => {
                let p: crate::registry::TitleSettings = parse_params(params)?;
                self.registry
                    .set_title_settings(p)
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&self.registry.title_settings())
            }
            methods::REGENERATE_CHAT_TITLE => {
                let p: ChatParams = parse_params(params)?;
                let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                let titles = self
                    .sessions
                    .titles()
                    .ok_or_else(|| RpcError::Failed("Titles aren't available here".into()))?;
                let entries = self
                    .doc_host
                    .open(&p.chat_id)
                    .map_err(failed)?
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let harness = self.doc_host.harness_for(&p.chat_id);
                let title = titles
                    .regenerate(&p.chat_id, harness, &entries)
                    .await
                    .map_err(failed)?;
                RpcReply::value(&title)
            }
            methods::SET_HARNESS_ENABLED => {
                let p: SetHarnessEnabledParams = parse_params(params)?;
                update_harness_enabled(&self.registry, p.harness, p.enabled).await?;
                if let Some(coordinator) = &self.harness_updates {
                    coordinator.refresh_enabled();
                }
                // Fresh catalog in the reply: the page repaints from it in one
                // round trip, and a refused/raced toggle self-corrects.
                RpcReply::value(&self.registry.descriptors())
            }
            methods::LIST_MODELS => {
                let p: ListModelsParams = parse_params(params)?;
                let lease = std::sync::Arc::new(self.registry.execution_lease(p.harness).await);
                let account = self.registry.resolve_account(
                    p.harness,
                    p.account.as_deref(),
                    p.project.as_deref(),
                );
                let harness = self
                    .registry
                    .resolve_as(p.harness, account.as_deref())
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let catalog = crate::model_catalogs::list_with_lease(
                    self.repos.data_dir(),
                    harness,
                    match (p.force, p.revalidate) {
                        (true, _) => crate::model_discovery::Ask::Refresh,
                        (false, true) => crate::model_discovery::Ask::Opened,
                        (false, false) => crate::model_discovery::Ask::Prefetch,
                    },
                    Some(lease),
                )
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                if !p.detail {
                    return RpcReply::value(&catalog.models);
                }
                RpcReply::value(&halterio_proto::model_list::ModelList {
                    fallback: catalog.source == "static",
                    models: catalog.models,
                    account,
                })
            }
            methods::LIST_SKILLS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    chat_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let root = self
                    .catalog_root(&FileSearchParams {
                        query: String::new(),
                        chat_id: p.chat_id,
                        space_id: p.space_id,
                        path: p.path,
                    })
                    .await?;
                let skills = self
                    .registry
                    .discover_skills(p.harness, &root)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&skills)
            }
            methods::LIST_COMMANDS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    harness: HarnessId,
                    #[serde(default)]
                    chat_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    path: Option<String>,
                }
                let p: Params = parse_params(params)?;
                let root = self
                    .catalog_root(&FileSearchParams {
                        query: String::new(),
                        chat_id: p.chat_id,
                        space_id: p.space_id,
                        path: p.path,
                    })
                    .await?;
                let commands = self
                    .registry
                    .discover_commands(p.harness, &root)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&commands)
            }
            methods::QUEUE_COMMAND => {
                let body = params.get("command").cloned().unwrap_or_default();
                let p: QueueCommandParams = parse_params(params)?;
                let client = p
                    .command_id
                    .map(|command_id| crate::doc_host::ClientSeal {
                        command_id,
                        body,
                        seal: p.seal,
                    });
                let command_id = self
                    .doc_host
                    .queue_command_from(
                        &p.chat_id,
                        p.command,
                        p.transfers,
                        p.agent_origin,
                        client,
                    )
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "commandId": command_id }))
            }
            methods::GET_COMMAND_STATUS => command_status(&self.doc_host, params),
            methods::PARENT_WAKE => {
                let wake = self
                    .parent_wake
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("side chat reports aren't running".into()))?;
                match parse_params(params)? {
                    ParentWakeParams::Seen {
                        chat_id,
                        finished_at,
                        rejected,
                        by,
                    } => wake.seen(
                        &chat_id,
                        rejected
                            .as_deref()
                            .map(crate::parent_wake::rejected_key)
                            .or_else(|| finished_at.map(crate::parent_wake::completion_key)),
                        by.as_deref(),
                    ),
                    ParentWakeParams::Report { chat_id, report } => {
                        wake.set_report(&chat_id, report)
                    }
                }
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::REPORT_SIDE_CHAT_RESULT => {
                let p: crate::side_result::Params = parse_params(params)?;
                RpcReply::value(
                    &crate::side_result::report(&self.workspace, &self.doc_host, p)
                        .map_err(RpcError::Failed)?,
                )
            }
            methods::SET_CHAT_WAITING => {
                let p: crate::chat_waiting::Params = parse_params(params)?;
                let ended = p.ended.then(|| p.chat_id.clone());
                let reply = crate::chat_waiting::set(&self.workspace, &self.doc_host, p)
                    .map_err(RpcError::Failed)?;
                // Dismiss, or the agent's `done`, stops the chat's watchers
                // too: the line is how the person sees them (DAN-111).
                if let (Some(chat), Some(automations)) = (ended, &self.automations) {
                    let stopped = automations.end_watchers(&chat);
                    if stopped > 0 {
                        tracing::info!(%chat, stopped, "wait ended; stopped the session's watchers");
                    }
                }
                RpcReply::value(&reply)
            }
            methods::PROPOSE_HIVE_BUG => {
                let p: crate::hive_proposal::Params = parse_params(params)?;
                RpcReply::value(
                    &crate::hive_proposal::propose(&self.workspace, &self.doc_host, p)
                        .map_err(RpcError::Failed)?,
                )
            }
            methods::HIVE_OUTCOME | methods::APPROVE_HIVE_OUTCOME => {
                self.hive_outcome(method, params)
            }
            methods::ASK_HIVE_BUG => self.ask_hive_bug(params),
            methods::GET_CHAT_CHECKOUT | methods::REMOVE_CHAT_WORKTREE => {
                Box::pin(self.chat_checkout(method, params)).await
            }
            methods::GET_STORAGE_USAGE | methods::CLEAN_UP_STORAGE => {
                Box::pin(self.storage(method, params)).await
            }
            methods::HIVE_FILES => self.hive_files(params),
            methods::WRITE_HIVE_FILE => self.write_hive_file(params),
            methods::LIMIT_RESUME => {
                let p: LimitResumeParams = parse_params(params)?;
                let applied = crate::limit_resume::act(&self.sessions, &p.chat_id, p.action)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "applied": applied }))
            }
            methods::TURN_RETRY => {
                let p: crate::turn_retry::Params = parse_params(params)?;
                let applied = crate::turn_retry::act(&self.sessions, &p.chat_id, p.action)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "applied": applied }))
            }
            methods::STOP_SUBAGENT => {
                let p: crate::sessions::StopSubagentParams = parse_params(params)?;
                let stop = self
                    .sessions
                    .stop_subagent(&p.chat_id, &p.doc_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let stopped = stop == crate::sessions::SubagentStop::Sent;
                RpcReply::value(&serde_json::json!({ "stopped": stopped }))
            }
            methods::GOAL => {
                let p: crate::goals::GoalParams = parse_params(params)?;
                let goal =
                    crate::goals::act(&self.workspace, &p.chat_id, p.action, chrono::Utc::now())
                        .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "goal": goal }))
            }
            methods::TAKE_PROJECT_ACTION_SETUP => {
                let p: TakeProjectActionSetupParams = parse_params(params)?;
                let outcome = self
                    .project_actions
                    .take_setup_handoff(&p.command_id, &p.chat_id);
                match outcome {
                    Some(outcome) => RpcReply::value(&serde_json::json!({
                        "ready": true,
                        "setupAction": outcome.setup_action,
                        "setupError": outcome.setup_error,
                        "worktreeInclude": outcome.worktree_include,
                    })),
                    None => RpcReply::value(&serde_json::json!({ "ready": false })),
                }
            }
            methods::RETRY_DELIVERY => {
                let p: ChatParams = parse_params(params)?;
                self.doc_host
                    .retry_delivery(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::RERUN_AT_LEVEL => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    chat_id: String,
                    sandbox: halterio_proto::SandboxLevel,
                }
                let p: Params = parse_params(params)?;
                self.doc_host
                    .rerun_at_level(&p.chat_id, p.sandbox)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::RELAY_COMMAND => {
                let p: RelayCommandParams = parse_params(params)?;
                let sealed = p.body.map(|body| halterio_doc::SealedBody {
                    body,
                    seal: p.seal,
                });
                let outcome = self
                    .doc_host
                    .ingest_relayed_sealed(&p.chat_id, p.entry, sealed)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "outcome": outcome }))
            }
            methods::FORK_SIDE_CHAT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForkParams {
                    chat_id: String,
                    source_chat_id: String,
                    /// Where the fork hangs in the tree. Defaults to the
                    /// source; a side chat's own fork button passes the
                    /// side chat's parent so the copy lists as a sibling.
                    #[serde(default)]
                    parent_chat_id: Option<String>,
                }
                let p: ForkParams = parse_params(params)?;
                let parent_chat_id = p
                    .parent_chat_id
                    .clone()
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| p.source_chat_id.clone());
                let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                let source = self
                    .workspace
                    .chat(&p.source_chat_id)
                    .map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("Source chat no longer exists".into()))?;
                if source.device_id != self.doc_host.device_id() {
                    return Err(RpcError::Failed(
                        "Fork must be created on the source device".into(),
                    ));
                }
                if let Some(existing) = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                {
                    if existing.parent_chat_id.as_deref() == Some(parent_chat_id.as_str()) {
                        return RpcReply::value(&existing);
                    }
                    return Err(RpcError::Failed("Chat id already exists".into()));
                }
                let source_doc = self.doc_host.open(&p.source_chat_id).map_err(failed)?;
                let entries = source_doc
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let boundary = entries
                    .iter()
                    .rposition(|entry| {
                        entry.role == halterio_doc::MessageRole::Assistant
                            && entry.status == Some(halterio_doc::MessageStatus::Complete)
                    })
                    .ok_or_else(|| {
                        RpcError::Failed(
                            "Wait for a completed response before starting a side chat".into(),
                        )
                    })?;
                let mut chat = source.clone();
                chat.id = p.chat_id;
                chat.parent_chat_id = Some(parent_chat_id);
                chat.title = None; // First side-chat turn receives its own generated title.
                chat.archived = false;
                chat.created_at = chrono::Utc::now();
                chat.last_message_at = None;
                chat.last_message_preview = None;
                chat.last_seen_at = None;
                chat.harness_session_id = None;
                chat.harness_session_cwd = None;
                chat.room_gen = Some(2);
                chat.clear_continuation();
                // Missing rows open on chat2. Persist history before publishing
                // the registry row so a crash cannot leave a discoverable empty fork.
                let target = self.doc_host.open(&chat.id).map_err(failed)?;
                let existing = target
                    .doc()
                    .read_entries()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                for entry in crate::chat_continuation::carried::kept(&entries, boundary + 1)
                    .iter()
                    .filter(|entry| !existing.iter().any(|e| e.id == entry.id))
                {
                    let mut entry = entry.clone();
                    // Historical approvals belong to the source runtime; they
                    // must never block or send answers from the new composer.
                    for part in &mut entry.parts {
                        if let halterio_doc::MessagePart::Input { resolved, .. } = part {
                            *resolved = true;
                        }
                    }
                    target
                        .doc()
                        .push_message(&entry)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                // The seam: everything above came from the source. Its own
                // entry (system role, complete) so the copied history and the
                // fork's first turn never share a row.
                let marker_id = format!("fork:{}", chat.id);
                if !existing.iter().any(|e| e.id == marker_id) {
                    let source_title = source
                        .title
                        .clone()
                        .or_else(|| source.last_message_preview.clone())
                        .unwrap_or_else(|| "New session".into());
                    target
                        .doc()
                        .push_message(&halterio_doc::SessionMessageEntry {
                            duration_ms: None,
                            id: marker_id.clone(),
                            role: halterio_doc::MessageRole::System,
                            parts: vec![halterio_doc::MessagePart::Fork {
                                id: marker_id,
                                source_chat_id: source.id.clone(),
                                source_title,
                                seam: None,
                            }],
                            created_at: chrono::Utc::now().timestamp_millis(),
                            device_id: self.doc_host.device_id().to_owned(),
                            status: Some(halterio_doc::MessageStatus::Complete),
                            continuation_of: None,
                        })
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                self.doc_host.persist_fork(&target).map_err(failed)?;
                self.workspace.import_chat_row(&chat).map_err(failed)?;
                RpcReply::value(&chat)
            }
            methods::SET_VIEWPORT_FOCUS => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    viewport_id: String,
                    focused: bool,
                }
                let open = crate::notify_hold::OpenSession::from_params(&params);
                let p: Params = parse_params(params)?;
                self.viewport_focus.set_open(&p.viewport_id, p.focused, open);
                RpcReply::value(&serde_json::json!({}))
            }
            methods::FOCUS_CHAT => {
                let p: ChatParams = parse_params(params)?;
                self.doc_host
                    .focus_chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::WATCH_DOC_MESSAGES => {
                // Opt-in: older viewports retain the full-reset contract.
                let opening_tail = params
                    .get("openingTail")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                // Kinds this watcher didn't name go as text: v0.8.0 desktops
                // can't decode them.
                let unknown = halterio_doc::known_parts::unknown_to(&params);
                let p: ChatParams = parse_params(params)?;
                // An open transcript keeps its chat's checkout diff live (and
                // discardable) even when the chat is archived; the guard lives
                // exactly as long as the stream.
                let interest = self.diff_sync.retain_chat(&p.chat_id);
                let stream = if opening_tail {
                    opening_doc_messages_stream(self.doc_host.clone(), p.chat_id).await?
                } else {
                    let handle = self
                        .doc_host
                        .open(&p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    doc_messages_stream(handle.watch_messages(), handle.doc_arc())
                };
                Ok(RpcReply::Stream(
                    stream
                        .map(move |mut frame| {
                            let _held = &interest;
                            if !unknown.is_empty() {
                                halterio_doc::known_parts::fold(&mut frame, &unknown);
                            }
                            frame
                        })
                        .boxed(),
                ))
            }
            methods::WATCH_QUEUE => {
                let p: ChatParams = parse_params(params)?;
                let handle = self
                    .doc_host
                    .open(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let rx = handle.watch_queue();
                Ok(RpcReply::Stream(
                    futures::stream::unfold((rx, true), |(mut rx, first)| async move {
                        if !first {
                            rx.changed().await.ok()?;
                        }
                        let items = rx.borrow_and_update().clone();
                        let value = serde_json::json!({ "items": items });
                        Some((value, (rx, false)))
                    })
                    .boxed(),
                ))
            }
            methods::QUEUE_MESSAGE => {
                let p: QueueMessageParams = parse_params(params)?;
                let id = self
                    .doc_host
                    .queue_message_at(
                        &p.chat_id,
                        &p.text,
                        p.attachments,
                        p.hold_for_turn_end,
                        p.send_at,
                    )
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "id": id }))
            }
            methods::SET_QUEUED_MESSAGE_TIME => {
                let p: SetQueuedMessageTimeParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .set_queued_message_time(&p.chat_id, &p.id, p.send_at)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "changed": changed }))
            }
            methods::UPDATE_QUEUED_MESSAGE => {
                let p: QueuedMessageParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .update_queued_message(&p.chat_id, &p.id, &p.text)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "changed": changed }))
            }
            methods::BEGIN_QUEUED_MESSAGE_EDIT => {
                let p: BeginQueuedMessageEditParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .begin_queued_message_edit(
                        &p.chat_id,
                        &p.id,
                        &p.editor_device_id,
                        &p.editor_instance_id,
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::to_value(outcome).map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::RENEW_QUEUED_MESSAGE_EDIT => {
                let p: RenewQueuedMessageEditParams = parse_params(params)?;
                let outcome = self
                    .doc_host
                    .renew_queued_message_edit(&p.chat_id, &p.id, &p.lease_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::to_value(outcome).map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::FINISH_QUEUED_MESSAGE_EDIT => {
                let p: FinishQueuedMessageEditParams = parse_params(params)?;
                let action = match p.action {
                    FinishQueuedMessageEditAction::Commit => {
                        crate::doc_host::FinishQueueEditAction::Commit
                    }
                    FinishQueuedMessageEditAction::Cancel => {
                        crate::doc_host::FinishQueueEditAction::Cancel
                    }
                    FinishQueuedMessageEditAction::Discard => {
                        crate::doc_host::FinishQueueEditAction::Discard
                    }
                    FinishQueuedMessageEditAction::ReleaseUnchanged => {
                        crate::doc_host::FinishQueueEditAction::ReleaseUnchanged
                    }
                };
                let outcome = self
                    .doc_host
                    .finish_queued_message_edit_with_attachments(
                        &p.chat_id,
                        &p.id,
                        &p.lease_id,
                        action,
                        p.text.as_deref(),
                        p.expected_text_hash.as_deref(),
                        p.attachments.as_deref(),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(
                    &serde_json::to_value(outcome).map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            methods::MOVE_QUEUED_MESSAGE => {
                let p: QueuedMessageParams = parse_params(params)?;
                let changed = self
                    .doc_host
                    .move_queued_message(&p.chat_id, &p.id, p.to_index)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "changed": changed }))
            }
            methods::REMOVE_QUEUED_MESSAGE => {
                let p: QueuedMessageParams = parse_params(params)?;
                let removed = self
                    .doc_host
                    .remove_queued_message(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "removed": removed }))
            }
            methods::SEND_QUEUED_MESSAGE_NOW => {
                let p: QueuedMessageParams = parse_params(params)?;
                let sent = self
                    .doc_host
                    .send_queued_now(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "sent": sent }))
            }
            methods::STEER_QUEUED_MESSAGE_NOW => {
                let p: QueuedMessageParams = parse_params(params)?;
                let sent = self
                    .doc_host
                    .steer_queued_now(&p.chat_id, &p.id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "sent": sent }))
            }
            methods::PROBE_SYNC => {
                // Focus probes remain cheap. An explicit Retry may also allow
                // one fresh, shared auth attempt before its cooldown expires.
                if params.get("retry").and_then(serde_json::Value::as_bool) == Some(true)
                    && let Some(auth) = &self.auth
                {
                    auth.retry_refresh();
                }
                self.workspace.probe();
                self.doc_host.probe_open_chats();
                self.doc_host.probe_edge_reachability();
                RpcReply::value(&serde_json::json!({}))
            }
            methods::SYNC_STATUS => {
                fn room_json(s: &halterio_sync::RoomStatsSnapshot) -> serde_json::Value {
                    serde_json::json!({
                        "connected": s.connected,
                        "synced": s.synced,
                        "lastPushedMs": s.last_pushed_ms,
                        "lastAckMs": s.last_ack_ms,
                        "rejoins": s.rejoins,
                        "probes": s.probes,
                        "fullResyncs": s.full_resyncs,
                        "disconnects": s.disconnects,
                        "rejected": s.rejected,
                    })
                }
                fn chat2_json(s: &halterio_sync::ChatStatsSnapshot) -> serde_json::Value {
                    serde_json::json!({
                        "connected": s.connected,
                        "cursor": s.cursor,
                        "headSeq": s.head_seq,
                        "seqFloor": s.seq_floor,
                        "checkpointSeq": s.checkpoint_seq,
                        "checkpointSize": s.checkpoint_size,
                        "rowCount": s.row_count,
                        "rowBytes": s.row_bytes,
                        "pendingPushes": s.pending_pushes,
                        "rejoins": s.rejoins,
                        "disconnects": s.disconnects,
                        "rejected": s.rejected,
                        "serverResets": s.server_resets,
                    })
                }
                let workspace = self.workspace.sync_status();
                let chats: Vec<serde_json::Value> = self
                    .doc_host
                    .sync_statuses()
                    .iter()
                    .map(|(chat_id, room)| {
                        serde_json::json!({
                            "chatId": chat_id,
                            "room": room.as_ref().map(chat2_json),
                            "state": self.doc_host.chat_sync_state(chat_id),
                        })
                    })
                    .collect();
                RpcReply::value(&serde_json::json!({
                    "deviceId": self.doc_host.device_id(),
                    "nowMs": crate::now_ms(),
                    "workspace": workspace.as_ref().map(room_json),
                    "chats": chats,
                    "resources": self.doc_host.sync_resources(),
                }))
            }
            methods::WATCH_CONNECTIVITY => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_connectivity(),
            ))),
            methods::WATCH_TRANSFERS => Ok(RpcReply::Stream(watch_stream(
                self.doc_host.watch_transfers(),
            ))),
            methods::WATCH_PREVIEWS => {
                let p: halterio_proto::WatchPreviewsParams = parse_params(params)?;
                // A chat on a paired computer has no row in this workspace;
                // it comes with that computer's.
                let chats = self.with_overlay(self.workspace.watch_chats(), |o| &o.chats, |c| &c.id);
                if self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .is_none()
                    && !chats.borrow().iter().any(|c| c.id == p.chat_id)
                {
                    return Err(RpcError::Failed("Project session not found".into()));
                }
                let previews = self
                    .previews
                    .as_ref()
                    .ok_or_else(|| RpcError::Failed("Preview discovery unavailable".into()))?;
                let catalog = previews.catalog().clone();
                let changes = catalog.subscribe();
                let workspace = self.workspace.clone();
                // This subscription stays on the viewing device. A remote chat
                // selects advertised services, but its URL uses our local proxy.
                let stream = futures::stream::unfold(
                    (changes, chats, true, workspace, catalog, p.chat_id),
                    |(mut changes, mut chats, first, workspace, catalog, chat_id)| async move {
                        if !first {
                            tokio::select! {
                                result = changes.changed() => { if result.is_err() { return None; } }
                                result = chats.changed() => { if result.is_err() { return None; } }
                            }
                        }
                        let mut snapshot = changes.borrow_and_update().clone();
                        let listed = chats
                            .borrow_and_update()
                            .iter()
                            .find(|c| c.id == chat_id)
                            .cloned();
                        let chat = workspace.chat(&chat_id).ok().flatten().or(listed);
                        let device = chat
                            .as_ref()
                            .map(|c| c.device_id.clone())
                            .unwrap_or_default();
                        snapshot.remote = device != catalog.device_id();
                        let cwd = chat.and_then(|c| c.cwd);
                        let cwd = cwd.map(|cwd| {
                            if snapshot.remote {
                                std::path::PathBuf::from(cwd)
                            } else {
                                std::path::PathBuf::from(&cwd)
                                    .canonicalize()
                                    .unwrap_or_else(|_| cwd.into())
                            }
                        });
                        snapshot.project_name = cwd
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|s| s.to_string_lossy().into_owned());
                        snapshot.services.retain(|service| {
                            service.device_id == device
                                && (cwd.as_ref().is_some_and(|cwd| {
                                    cwd == std::path::Path::new(&service.project_cwd)
                                }) || snapshot.remote
                                    && service.chat_id.as_ref() == Some(&chat_id))
                        });
                        let value = serde_json::to_value(snapshot).ok()?;
                        Some((value, (changes, chats, false, workspace, catalog, chat_id)))
                    },
                );
                Ok(RpcReply::Stream(Box::pin(stream)))
            }
            methods::WATCH_CHATS => Ok(RpcReply::Stream(watch_stream(self.with_overlay(
                self.workspace.watch_chats(),
                |o| &o.chats,
                |c| &c.id,
            )))),
            methods::WATCH_SIDEBAR_PREFERENCES => Ok(RpcReply::Stream(watch_stream(
                self.workspace.watch_sidebar_preferences(),
            ))),
            methods::GET_MESH_SETTINGS => RpcReply::value(&self.workspace.mesh_settings()),
            methods::GET_ORCHESTRATION_SETTINGS => RpcReply::value(&crate::delegation::settings(
                self.ui_settings.as_deref(),
            )),
            methods::WATCH_MESH_SETTINGS => Ok(RpcReply::Stream(watch_stream(
                self.workspace.watch_mesh_settings(),
            ))),
            methods::WATCH_DEVICES => Ok(RpcReply::Stream(watch_stream(self.with_overlay(
                self.workspace.watch_devices(),
                |o| &o.devices,
                |d| &d.id,
            )))),
            methods::WATCH_SPACES => Ok(RpcReply::Stream(watch_stream(self.with_overlay(
                self.workspace.watch_spaces(),
                |o| &o.spaces,
                |s| &s.id,
            )))),
            methods::WATCH_SESSIONS => {
                // Local live statuses merged with remote devices' workspace rows.
                let merged = self
                    .workspace
                    .merged_sessions_watch(self.sessions.watch_sessions());
                let merged = self.with_overlay(merged, |o| &o.sessions, |s| &s.chat_id);
                Ok(RpcReply::Stream(watch_stream(merged)))
            }
            methods::LOCAL_DEVICE => {
                RpcReply::value(&serde_json::json!({ "deviceId": self.doc_host.device_id() }))
            }
            methods::PROCESS_USAGE => crate::process_usage::handle(params).await,
            methods::MACHINE_USAGE => {
                crate::machine_usage::handle(self.repos.data_dir().to_path_buf()).await
            }
            methods::LOCAL_IMPORT_STATUS => {
                let importer = self.local_importer()?.clone();
                let status = tokio::task::spawn_blocking(move || importer.status())
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&status)
            }
            methods::DISMISS_LOCAL_WORK => {
                let importer = self.local_importer()?.clone();
                tokio::task::spawn_blocking(move || importer.dismiss())
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::BOOT_STATUS => RpcReply::value(&self.boot_status()),
            methods::BOOT_ACT => {
                use crate::boot_hold::{BootActParams, BootAction};
                let BootActParams { action } = serde_json::from_value(params)
                    .map_err(|e| RpcError::BadParams(e.to_string()))?;
                let hold = self.workspace.boot_hold();
                match action {
                    BootAction::Release => hold
                        .release()
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                    BootAction::Seen => hold.seen(),
                }
                RpcReply::value(&self.boot_status())
            }
            methods::IMPORT_LOCAL_WORKSPACE => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    #[serde(default)]
                    chat_ids: Option<std::collections::HashSet<String>>,
                }
                let Params { chat_ids } = serde_json::from_value(params)
                    .map_err(|e| RpcError::BadParams(e.to_string()))?;
                let importer = self.local_importer()?.clone();
                // Progress rides an unbounded channel: the importer is
                // blocking (sqlite + fs) and must never wedge on a slow
                // viewer; items are tiny and bounded by the chat count.
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
                tokio::task::spawn_blocking(move || {
                    let emit = |event: crate::local_import::ImportEvent| {
                        if let Ok(item) = serde_json::to_value(&event) {
                            let _ = tx.send(item);
                        }
                    };
                    if let Err(err) = importer.run_for(chat_ids.as_ref(), emit) {
                        tracing::error!(error = %err, "local import failed");
                        let _ = tx.send(serde_json::json!({
                            "kind": "summary",
                            "importedChats": 0, "importedSpaces": 0,
                            "skippedChats": 0, "skippedSpaces": 0,
                            "journalsCopied": 0, "ledgerRowsMerged": 0,
                            "errors": [format!("{err}")],
                        }));
                    }
                    // tx drops here — the stream ends after the summary item.
                });
                Ok(RpcReply::Stream(Box::pin(futures::stream::poll_fn(
                    move |cx| rx.poll_recv(cx),
                ))))
            }
            methods::UPDATE_STATUS => Ok(RpcReply::Stream(watch_stream(self.updater()?.watch()))),
            methods::APPLY_UPDATE => crate::remote_update::apply(self.updater()?, params).await,
            methods::WATCH_APP_UPDATE_REQUESTS | methods::ANSWER_APP_UPDATE_REQUEST => {
                self.updater()?;
                crate::remote_update::handle_app_side(method, params)
            }
            methods::WATCH_HARNESS_UPDATES => {
                let coordinator = self.harness_updates()?;
                // A view of the rows just opened: re-check any CLI that
                // changed on disk since its last check (stat-only otherwise).
                coordinator.recheck_changed_binaries_soon();
                Ok(RpcReply::Stream(watch_stream(coordinator.watch())))
            }
            methods::CHECK_HARNESS_UPDATES => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let coordinator = self.harness_updates()?.clone();
                // Provider checks are engine-owned once accepted. If a
                // Settings view closes or a relay drops, the request future
                // may disappear; detaching the work prevents a permanent
                // `Checking` status and still publishes the result by watch.
                let statuses = tokio::spawn(async move {
                    if let Some(harness) = p.harness {
                        coordinator.check_one(harness).await?;
                    } else {
                        coordinator.check_all().await;
                    }
                    Ok::<_, String>(coordinator.snapshot())
                })
                .await
                .map_err(|error| {
                    RpcError::Failed(format!("agent update check task failed: {error}"))
                })?
                .map_err(RpcError::Failed)?;
                RpcReply::value(&statuses)
            }
            methods::APPLY_HARNESS_UPDATE => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let harness = p
                    .harness
                    .ok_or_else(|| RpcError::BadParams("harness is required".into()))?;
                let version = self
                    .harness_updates()?
                    .apply(harness)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&serde_json::json!({ "ok": true, "version": version }))
            }
            methods::CANCEL_HARNESS_UPDATE => {
                let p: HarnessUpdateParams = parse_params(params)?;
                let harness = p
                    .harness
                    .ok_or_else(|| RpcError::BadParams("harness is required".into()))?;
                RpcReply::value(&serde_json::json!({
                    "cancelled": self.harness_updates()?.cancel(harness),
                }))
            }
            methods::DISMISS_HARNESS_UPDATE => {
                let p: DismissHarnessUpdateParams = parse_params(params)?;
                RpcReply::value(&self.harness_updates()?.dismiss(p.harness, p.version))
            }
            methods::SET_HARNESS_UPDATE_POLICY => {
                let p: SetHarnessUpdatePolicyParams = parse_params(params)?;
                RpcReply::value(&self.harness_updates()?.set_policy(p.harness, p.policy))
            }
            methods::MUTATE => {
                // O7: the depth limit holds for every createChat, not only
                // the MCP server's.
                if params.get("op").and_then(serde_json::Value::as_str) == Some("createChat") {
                    let text = |pointer: &str| params.pointer(pointer).and_then(serde_json::Value::as_str);
                    self.delegation_refusal(text("/parentChatId"), text("/agentOrigin/chatId"))?;
                }
                // A project added from a WSL distro's \\wsl.localhost path
                // belongs to the distro's own device (docs/design/wsl.md §2.7).
                let params = self
                    .wsl
                    .as_ref()
                    .and_then(|wsl| wsl.handoff_space(&params, &self.engine_info.device_id))
                    .unwrap_or(params);
                // HC11: a new Cloud chat runs on the person's Cloud computer.
                if params.get("op").and_then(serde_json::Value::as_str) == Some("createChat")
                    && params.get("cloud").and_then(serde_json::Value::as_bool) == Some(true)
                    && crate::runner::session().is_none()
                    && let Some(reply) = self.create_chat_on_cloud_computer(&params).await
                {
                    return reply;
                }
                if let Some(reply) = self.mutate_on_peer(&params).await {
                    return reply;
                }
                if let Some(Err(error)) = Box::pin(self.tell_bug_host_first(&params)).await {
                    return Err(error);
                }
                let hive = self.hive_follow_up(&params);
                let p: MutateParams = parse_params(params)?;
                if let MutateParams::CreateChat {
                    chat_id,
                    space_id,
                    device_id,
                    config,
                    branch,
                    cwd,
                    parent_chat_id,
                    cloud,
                } = &p
                    && let Some(host) = Box::pin(self.cloud_chat_host(
                        chat_id,
                        parent_chat_id.as_deref(),
                        *cloud,
                    ))
                    .await?
                {
                    if host.row_written {
                        return RpcReply::value(&serde_json::json!({
                            "ok": true, "deviceId": host.device_id, "cwd": host.cwd,
                        }));
                    }
                    let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                    // The machine's checkout, not the project's folder on the
                    // computer it lives on.
                    let cwd = host.cwd.clone().or_else(|| cwd.clone());
                    self.workspace
                        .create_chat_hosted(
                            chat_id,
                            space_id.as_deref(),
                            device_id.as_deref(),
                            Some(&host.device_id),
                            config.clone(),
                            cwd.clone(),
                            parent_chat_id.clone(),
                        )
                        .map_err(failed)?;
                    if let Some(branch) = branch.as_deref().filter(|b| !b.is_empty()) {
                        self.workspace
                            .set_chat_branch(chat_id, branch)
                            .map_err(failed)?;
                    }
                    return RpcReply::value(&serde_json::json!({
                        "ok": true, "deviceId": host.device_id, "cwd": cwd,
                    }));
                }
                let sidebar_pins = matches!(&p, MutateParams::ChangeSidebarPin { .. });
                self.mutate(p)?;
                self.finish_hive_follow_up(hive);
                if sidebar_pins {
                    return RpcReply::value(&serde_json::json!({
                        "ok": true, "sidebarPreferences": self.workspace.sidebar_preferences_snapshot(),
                    }));
                }
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::WATCH_CHECKOUT_DIFFS => {
                Ok(RpcReply::Stream(watch_stream(self.diff_sync.watch_diffs())))
            }
            methods::WATCH_CHECKOUT_DIFF_STATS => Ok(RpcReply::Stream(diff_stats_stream(
                self.diff_sync.watch_diffs(),
            ))),
            methods::WATCH_WORKSPACE_GIT_STATUS => {
                let request: halterio_proto::WatchWorkspaceFilesRequest = parse_params(params)?;
                let workspace = self.workspace_files.resolve_target(&request.target).await?;
                let rx = self.diff_sync.watch_git_statuses();
                // Only this authorized checkout crosses the connection. None means
                // unavailable, including plain folders and initial/restarting engines.
                let stream = futures::stream::unfold(
                    (rx, workspace.checkout_id, None, false),
                    |(mut rx, checkout_id, mut previous, mut emitted)| async move {
                        loop {
                            if emitted {
                                rx.changed().await.ok()?;
                            }
                            let next = rx
                                .borrow_and_update()
                                .iter()
                                .find(|s| s.checkout_id == checkout_id)
                                .cloned();
                            if !emitted || previous != next {
                                emitted = true;
                                previous = next.clone();
                                let value =
                                    serde_json::to_value(halterio_proto::WorkspaceGitStatusFrame {
                                        status: next,
                                    })
                                    .ok()?;
                                return Some((value, (rx, checkout_id, previous, emitted)));
                            }
                        }
                    },
                );
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::WATCH_CHECKOUT_CHANGE_REQUEST => {
                let p: CheckoutChangeRequestParams = parse_params(params)?;
                let cwd = self.change_request_root(&p.cwd).await?;
                let stream = self
                    .change_requests
                    .watch_for_branch(&cwd, p.branch.as_deref())
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?
                    .filter_map(|status| async move { serde_json::to_value(status).ok() });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::GET_CHANGE_REQUEST_REPOSITORY => {
                #[derive(Deserialize)]
                struct P {
                    cwd: String,
                    #[serde(default)]
                    repository: Option<String>,
                }
                let p: P = parse_params(params)?;
                // Only a chat or project checkout on this device: a caller
                // never probes arbitrary directories for their remotes.
                let cwd = self.change_request_root(&p.cwd).await?;
                let cwd = cwd.as_path();
                let resolver = crate::source_control::ChangeRequestResolver::new();
                let repository = match p.repository {
                    Some(repository) => {
                        resolver
                            .matching_repository_for_checkout(cwd, &repository, &self.github)
                            .await
                    }
                    None => resolver.repository_for_checkout(cwd).await,
                };
                RpcReply::value(&repository)
            }
            methods::LIST_CHANGE_REQUEST_PAGE => {
                #[derive(Deserialize)]
                struct P {
                    repository: String,
                    #[serde(default)]
                    filter: halterio_proto::ChangeRequestFilter,
                    /// Open only unless asked; older clients never ask.
                    #[serde(default)]
                    state: halterio_proto::ChangeRequestStateFilter,
                    #[serde(default)]
                    after: Option<String>,
                    #[serde(default)]
                    refresh: bool,
                    /// Serve the first page's on-disk copy when there is one.
                    #[serde(default)]
                    cached: bool,
                }
                let p: P = parse_params(params)?;
                if !crate::source_control::valid_pr_repository(&p.repository) {
                    return Err(RpcError::BadParams("repository must be owner/repo".into()));
                }
                if p.after
                    .as_deref()
                    .is_some_and(|cursor| !crate::source_control::valid_page_cursor(cursor))
                {
                    return Err(RpcError::BadParams("invalid page cursor".into()));
                }
                let page = self
                    .github
                    .list_page(
                        &p.repository,
                        p.filter,
                        p.state,
                        p.after.as_deref(),
                        p.refresh,
                        p.cached,
                    )
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&page)
            }
            methods::POST_CHANGE_REQUEST_COMMENT => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    body: String,
                }
                let p: P = parse_params(params)?;
                if p.body.trim().is_empty() || p.body.len() > 60_000 {
                    return Err(RpcError::BadParams(
                        "Comment must contain 1–60000 bytes".into(),
                    ));
                }
                let comment = self
                    .github
                    .post_comment(&p.url, &p.body)
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&comment)
            }
            methods::MERGE_CHANGE_REQUEST => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    url: String,
                    method: halterio_proto::change_request_merge::MergeMethod,
                    head_ref_oid: String,
                    #[serde(default)]
                    target_device_id: Option<String>,
                }
                let p: P = parse_params(params)?;
                // Not forwarded: a merge runs with this computer's GitHub
                // account, so one meant for another device is refused rather
                // than run here.
                if p
                    .target_device_id
                    .as_deref()
                    .is_some_and(|target| target != self.doc_host.device_id())
                {
                    return Err(RpcError::Failed(
                        "Merge from the device that holds this pull request.".into(),
                    ));
                }
                self.github
                    .merge(&p.url, p.method, &p.head_ref_oid)
                    .await
                    .map_err(|error| match error {
                        crate::source_control::MergeError::Refused(reason) => {
                            RpcError::Failed(reason.into())
                        }
                        crate::source_control::MergeError::Request(error) => {
                            change_request_rpc_error(error)
                        }
                    })?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::GET_CHANGE_REQUEST | methods::GET_CHANGE_REQUEST_DIFF => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    url: String,
                    #[serde(default)]
                    refresh: bool,
                    #[serde(default)]
                    head_ref_oid: Option<String>,
                    #[serde(default)]
                    base_ref_oid: Option<String>,
                }
                let p: P = parse_params(params)?;
                let value = self
                    .github
                    .detail_request(
                        &p.url,
                        method == methods::GET_CHANGE_REQUEST_DIFF,
                        p.refresh,
                        p.head_ref_oid.as_deref(),
                        p.base_ref_oid.as_deref(),
                    )
                    .await
                    .map_err(change_request_rpc_error)?;
                RpcReply::value(&value)
            }
            // One-shot scoped capture for the Changes pane: `branch` diffs the
            // working tree against merge-base(baseRef, HEAD); `turn` diffs the
            // turn-start tree snapshot against the current tree; anything else
            // is the plain working-tree capture.
            methods::GET_CHECKOUT_DIFF => {
                // Keep the scoped-diff future off the dispatcher's stack. The
                // per-commit path adds another nested git-capture future.
                Box::pin(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct P {
                        cwd: String,
                        #[serde(default)]
                        mode: String,
                        base_ref: Option<String>,
                        chat_id: Option<String>,
                        commit_sha: Option<String>,
                    }
                    let p: P = parse_params(params)?;
                    let identity = self
                        .repos
                        .checkout_identity(std::path::Path::new(&p.cwd))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let root = identity.root.as_path();
                    let snapshot = match p.mode.as_str() {
                        "branch" => {
                            let base_ref = p
                                .base_ref
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("baseRef required".into()))?;
                            let base = crate::diff_sync::merge_base(root, base_ref)
                                .await
                                .map_err(|e| RpcError::Failed(e.to_string()))?;
                            crate::diff_sync::capture_diff_against(&self.repos, root, Some(&base))
                                .await
                        }
                        // One commit's own changes (History → per-commit tab):
                        // parent (or the empty tree) vs the commit itself.
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            crate::diff_sync::capture_commit_diff(&self.repos, root, sha).await
                        }
                        "turn" => {
                            let chat_id = p
                                .chat_id
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("chatId required".into()))?;
                            let snapshot = self
                                .diff_sync
                                .turn_snapshot(chat_id)
                                .filter(|s| s.root == identity.root)
                                .ok_or_else(|| RpcError::Failed("no turn recorded".into()))?;
                            crate::diff_sync::capture_turn_diff(&self.repos, root, &snapshot.tree)
                                .await
                        }
                        _ => crate::diff_sync::capture_diff(&self.repos, root).await,
                    }
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&halterio_proto::CheckoutDiff {
                        checkout_id: identity.id,
                        device_id: self.doc_host.device_id().to_string(),
                        cwd: identity.root.to_string_lossy().to_string(),
                        patch: snapshot.patch,
                        files: snapshot.files,
                        additions: snapshot.additions,
                        deletions: snapshot.deletions,
                        truncated: snapshot.truncated,
                        checksum: snapshot.checksum,
                        updated_at: chrono::Utc::now(),
                    })
                })
                .await
            }
            methods::DISCARD_WORKING_TREE => {
                // This destructive branch performs several nested filesystem
                // futures. Box it so unrelated RPC calls do not inherit that
                // state in the already-large dispatcher stack frame.
                Box::pin(async move {
                    let p: DiscardWorkingTreeParams = parse_params(params)?;
                    let context = self.commit_context();
                    let (_, identity) = context
                        .chat_checkout(&p.chat_id, &p.checkout_id)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    // Refuse the mutation when any local chat on this exact
                    // checkout has a live run. We never interrupt an agent as a
                    // side effect of discarding files.
                    if context.agent_active(&identity).await {
                        return Err(RpcError::Failed(
                            "an agent is active in this working tree".into(),
                        ));
                    }

                    let snapshot = self
                        .diff_sync
                        .discard_working_tree(&identity, &p.expected_checksum)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&serde_json::json!({
                        "ok": true,
                        "checksum": snapshot.checksum,
                    }))
                })
                .await
            }
            methods::DRAFT_COMMIT_MESSAGE => {
                Box::pin(async move {
                    let p: halterio_proto::commit_checkout::DraftCommitMessageRequest =
                        parse_params(params)?;
                    let titles = self.sessions.titles().ok_or_else(|| {
                        RpcError::Failed("Commit messages aren't available here".into())
                    })?;
                    let harness = self.doc_host.harness_for(&p.chat_id);
                    let draft = self
                        .commit_context()
                        .draft(
                            titles,
                            harness,
                            &p.chat_id,
                            p.cwd.as_deref(),
                            &p.checkout_id,
                        )
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&draft)
                })
                .await
            }
            methods::COMMIT_CHECKOUT => {
                // Commit, push and `gh` nest several process futures: keep
                // them off the dispatcher's stack frame, like Discard.
                Box::pin(async move {
                    let p: halterio_proto::commit_checkout::CommitCheckoutRequest =
                        parse_params(params)?;
                    let harness = self.doc_host.harness_for(&p.chat_id);
                    let titles = self.sessions.titles().cloned();
                    // What the session was asked, for the pull request's
                    // reviewer (t3code's thread reference).
                    let session = (p.then
                        == halterio_proto::commit_checkout::CommitFollowUp::PullRequest)
                        .then(|| {
                            self.doc_host
                                .open(&p.chat_id)
                                .ok()?
                                .doc()
                                .read_entries()
                                .ok()
                        })
                        .flatten()
                        .map(|entries| crate::titles::session_requests(&entries))
                        .filter(|requests| !requests.trim().is_empty());
                    // Its own task: a call dropped mid-commit lets the
                    // commit, push and pull request finish (WA15).
                    let context = crate::commit_checkout::OwnedCommitContext {
                        workspace: self.workspace.clone(),
                        repos: self.repos.clone(),
                        sessions: self.sessions.clone(),
                        diff_sync: self.diff_sync.clone(),
                        registry: self.registry.clone(),
                        device_id: self.doc_host.device_id().to_owned(),
                    };
                    let outcome = context
                        .commit_in_task(titles, harness, p, session)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&outcome)
                })
                .await
            }
            methods::GET_CHECKOUT_UPSTREAM => Box::pin(async move {
                let p: halterio_proto::commit_checkout::CheckoutUpstreamRequest =
                    parse_params(params)?;
                let path = std::path::Path::new(&p.cwd);
                if p.fetch {
                    // A Cloud computer: a fresh token for the checkout's
                    // GitHub repository first (HC11), as FetchAll does.
                    if self.credentials.is_none()
                        && let Some(Err(reason)) =
                            self.registry.github_access_for_checkout(path).await
                    {
                        tracing::debug!(%reason, "fetching without GitHub access");
                    }
                }
                let status = crate::commit_checkout::sync::upstream(&self.repos, path, p.fetch)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&status)
            })
            .await,
            methods::PULL_CHECKOUT => Box::pin(async move {
                let p: halterio_proto::commit_checkout::PullCheckoutRequest =
                    parse_params(params)?;
                if self.credentials.is_none()
                    && let Some(Err(reason)) = self
                        .registry
                        .github_access_for_checkout(std::path::Path::new(&p.cwd))
                        .await
                {
                    tracing::debug!(%reason, "pulling without GitHub access");
                }
                // Its own task: a dropped call lets the pull finish.
                let context = crate::commit_checkout::OwnedCommitContext {
                    workspace: self.workspace.clone(),
                    repos: self.repos.clone(),
                    sessions: self.sessions.clone(),
                    diff_sync: self.diff_sync.clone(),
                    registry: self.registry.clone(),
                    device_id: self.doc_host.device_id().to_owned(),
                };
                let outcome = context
                    .pull_in_task(p)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // The pane and the card show the new HEAD at once.
                self.diff_sync.sync_all();
                RpcReply::value(&outcome)
            })
            .await,
            methods::GET_CHECKOUT_FILE_DIFF_TEXT => {
                // This branch contains several large nested async futures. Keep it
                // behind an allocation so every unrelated RPC does not carry that
                // state in `EngineRpc::handle`'s stack frame.
                Box::pin(async move {
                    let p: halterio_proto::GetCheckoutFileDiffTextRequest = parse_params(params)?;
                    let identity =
                        Box::pin(self.repos.checkout_identity(std::path::Path::new(&p.cwd)))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if identity.id != p.checkout_id {
                        return Err(RpcError::Failed("checkoutId does not match cwd".into()));
                    }
                    let root = identity.root.as_path();
                    // A turn's base tree lives in the snapshot's own object
                    // store, so the snapshot rides along with its sha.
                    let mut turn_snapshot = None;
                    let (snapshot, base, target) = match p.mode.as_str() {
                        "branch" => {
                            let base_ref = p
                                .base_ref
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("baseRef required".into()))?;
                            let base = Box::pin(crate::diff_sync::merge_base(root, base_ref))
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let snapshot = Box::pin(crate::diff_sync::capture_diff_against(
                                &self.repos,
                                root,
                                Some(&base),
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, None)
                        }
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            let base =
                                Box::pin(crate::diff_sync::commit_diff_base(root, sha)).await;
                            let snapshot = Box::pin(crate::diff_sync::capture_commit_diff(
                                &self.repos,
                                root,
                                sha,
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, Some(sha.to_string()))
                        }
                        "turn" => {
                            let chat_id = p
                                .chat_id
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("chatId required".into()))?;
                            let turn = self
                                .diff_sync
                                .turn_snapshot(chat_id)
                                .filter(|snapshot| snapshot.root == identity.root)
                                .ok_or_else(|| RpcError::Failed("no turn recorded".into()))?;
                            let snapshot = Box::pin(crate::diff_sync::capture_turn_diff(
                                &self.repos,
                                root,
                                &turn.tree,
                            ))
                            .await
                            .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let base = turn.tree.tree().to_string();
                            turn_snapshot = Some(turn.tree);
                            (snapshot, base, None)
                        }
                        _ => {
                            let base = Box::pin(crate::diff_sync::working_diff_base(root))
                                .await
                                .map_err(|error| RpcError::Failed(error.to_string()))?;
                            let snapshot =
                                Box::pin(crate::diff_sync::capture_diff(&self.repos, root))
                                    .await
                                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                            (snapshot, base, None)
                        }
                    };
                    let stale = || halterio_proto::CheckoutFileDiffText {
                        diff_checksum: p.diff_checksum.clone(),
                        old_text: None,
                        new_text: None,
                        old_content_hash: None,
                        new_content_hash: None,
                        binary: false,
                        truncated: false,
                        stale: true,
                    };
                    if snapshot.checksum != p.diff_checksum {
                        return RpcReply::value(&stale());
                    }
                    let file = snapshot
                        .files
                        .iter()
                        .find(|file| file.path == p.path)
                        .ok_or_else(|| {
                            RpcError::Failed("path is not part of diff snapshot".into())
                        })?;
                    let pair = Box::pin(crate::diff_sync::read_diff_file_text_at(
                        root,
                        &base,
                        turn_snapshot.as_ref(),
                        target.as_deref(),
                        file,
                    ))
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                    let current = match p.mode.as_str() {
                        "branch" => {
                            Box::pin(crate::diff_sync::capture_diff_against(
                                &self.repos,
                                root,
                                Some(&base),
                            ))
                            .await
                        }
                        "turn" => match turn_snapshot.as_ref() {
                            Some(turn) => {
                                Box::pin(crate::diff_sync::capture_turn_diff(
                                    &self.repos,
                                    root,
                                    turn,
                                ))
                                .await
                            }
                            None => Err(crate::EngineError::Other("no turn recorded".into())),
                        },
                        "commit" => {
                            let sha = p
                                .commit_sha
                                .as_deref()
                                .ok_or_else(|| RpcError::Failed("commitSha required".into()))?;
                            Box::pin(crate::diff_sync::capture_commit_diff(
                                &self.repos,
                                root,
                                sha,
                            ))
                            .await
                        }
                        _ => Box::pin(crate::diff_sync::capture_diff(&self.repos, root)).await,
                    }
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                    if current.checksum != p.diff_checksum {
                        return RpcReply::value(&stale());
                    }
                    RpcReply::value(&halterio_proto::CheckoutFileDiffText {
                        diff_checksum: p.diff_checksum,
                        old_text: pair.old_text,
                        new_text: pair.new_text,
                        old_content_hash: pair.old_content_hash,
                        new_content_hash: pair.new_content_hash,
                        binary: pair.binary,
                        truncated: pair.truncated,
                        stale: false,
                    })
                })
                .await
            }
            methods::LIST_REPOS => RpcReply::value(&self.repos.list().await),
            methods::ADD_REPO => {
                #[derive(Deserialize)]
                struct P {
                    path: String,
                }
                let p: P = parse_params(params)?;
                let repo = self
                    .repos
                    .add(&p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&repo)
            }
            methods::LIST_GITHUB_REPOS => {
                #[derive(Deserialize, Default)]
                #[serde(default)]
                struct P {
                    query: Option<String>,
                }
                let p: P = if params.is_null() {
                    P::default()
                } else {
                    parse_params(params)?
                };
                // A session machine lists with its own grant; any other device
                // asks the edge, whose vault calls GitHub without the token
                // ever leaving it.
                let repos = match &self.credentials {
                    Some(broker) => broker
                        .list_github_repos(p.query.as_deref())
                        .await
                        .map_err(RpcError::Failed)?,
                    None => Box::pin(self.cloud().github_repos(p.query.as_deref()))
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                };
                RpcReply::value(&serde_json::json!({ "repos": repos }))
            }
            methods::CLONE_REPO => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                    /// Clone into `<parent>/<name>`; default `{data_dir}/repos`.
                    #[serde(default)]
                    parent: Option<String>,
                    /// In the default folder, another repository of the same
                    /// name moves this one to `<name>-<owner>` (a Cloud
                    /// computer's clones for Cloud chats).
                    #[serde(default, rename = "ownerFallback")]
                    owner_fallback: bool,
                }
                let p: P = parse_params(params)?;
                // Cloud: wire the GitHub grant into git's credential helper
                // first, so private repositories clone. A Cloud computer asks
                // for the repository being cloned (HC11).
                let no_credentials = match &self.credentials {
                    Some(broker) => broker.ensure_git_credentials().await.err(),
                    None => match crate::runner::github_full_name(&p.url) {
                        Some(repo) => self
                            .registry
                            .github_access(&repo)
                            .await
                            .and_then(Result::err),
                        None => None,
                    },
                };
                let cloned = match p
                    .parent
                    .as_deref()
                    .filter(|parent| !parent.trim().is_empty())
                {
                    Some(parent) => self.repos.clone_repo_in(&p.url, parent).await,
                    None if p.owner_fallback => self.repos.clone_repo_owner_aware(&p.url).await,
                    None => self.repos.clone_repo(&p.url).await,
                };
                let repo = cloned.map_err(|e| {
                    let github = no_credentials
                        .map(|reason| format!(" (no GitHub access: {reason})"))
                        .unwrap_or_default();
                    RpcError::Failed(format!("{e}{github}"))
                })?;
                RpcReply::value(&repo)
            }
            methods::CREATE_REPO => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                    /// Create in `<parent>/<name>`; default `{data_dir}/repos`.
                    #[serde(default)]
                    parent: Option<String>,
                    /// Also create a GitHub repository with `gh` (T17).
                    #[serde(default)]
                    github: Option<halterio_proto::new_project::NewProjectGithub>,
                }
                let p: P = parse_params(params)?;
                let created = crate::repo_create::create(
                    &self.repos,
                    &crate::repo_create::SystemGh,
                    &p.name,
                    p.parent.as_deref(),
                    p.github,
                )
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&created)
            }
            methods::GITHUB_CLI_STATUS => RpcReply::value(
                &crate::repo_create::status(&crate::repo_create::SystemGh).await,
            ),
            methods::LIST_BRANCHES => {
                let p: RepoPathParams = parse_params(params)?;
                let branches = self
                    .repos
                    .branches(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&branches)
            }
            methods::LIST_REFS => {
                let p: RepoPathParams = parse_params(params)?;
                let refs = self
                    .repos
                    .refs(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&refs)
            }
            methods::LIST_GIT_HISTORY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_history_limit")]
                    limit: usize,
                }
                fn default_git_history_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let history = self
                    .repos
                    .history(std::path::Path::new(&p.cwd), p.cursor, p.limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&history)
            }
            methods::SEARCH_GIT_HISTORY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    query: String,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_history_search_limit")]
                    limit: usize,
                }
                fn default_git_history_search_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let history = self
                    .repos
                    .search_history(std::path::Path::new(&p.cwd), &p.query, p.cursor, p.limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&history)
            }
            methods::RESOLVE_GIT_AVATARS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    cwd: String,
                    authors: Vec<GitAvatarAuthor>,
                    #[serde(default)]
                    cursor: usize,
                    #[serde(default = "default_git_avatar_limit")]
                    limit: usize,
                }
                #[derive(Deserialize)]
                struct GitAvatarAuthor {
                    sha: String,
                    email: String,
                }
                fn default_git_avatar_limit() -> usize {
                    crate::repos::GIT_HISTORY_DEFAULT_LIMIT
                }
                let p: P = parse_params(params)?;
                let authors: Vec<_> = p
                    .authors
                    .into_iter()
                    .take(crate::repos::GIT_HISTORY_MAX_LIMIT)
                    .filter(|author| author.sha.len() <= 64 && author.email.len() <= 512)
                    .map(|author| (author.sha, author.email))
                    .collect();
                let avatar_paths = self
                    .repos
                    .history_avatar_urls(std::path::Path::new(&p.cwd), &authors, p.cursor, p.limit)
                    .await;
                let mut avatars = std::collections::HashMap::new();
                for (email, path) in avatar_paths {
                    if let Ok(bytes) = tokio::fs::read(path).await {
                        avatars.insert(
                            email,
                            base64::engine::general_purpose::STANDARD.encode(bytes),
                        );
                    }
                }
                RpcReply::value(&avatars)
            }
            methods::FETCH_ALL => {
                let p: RepoPathParams = parse_params(params)?;
                // A Cloud computer: a fresh token for the checkout's GitHub
                // repository first (HC11).
                if self.credentials.is_none()
                    && let Some(Err(reason)) = self
                        .registry
                        .github_access_for_checkout(std::path::Path::new(&p.repo_path))
                        .await
                {
                    tracing::debug!(%reason, "fetching without GitHub access");
                }
                self.repos
                    .fetch_all(std::path::Path::new(&p.repo_path))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Remote refs are repository state too. Force the checkout
                // watchers to publish a fresh snapshot instead of waiting for
                // the repair tick (some platforms do not report packed-refs).
                self.diff_sync.sync_all();
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::SWITCH_REF => {
                let p: SwitchRefParams = parse_params(params)?;
                let branch = self
                    .repos
                    .switch_ref(std::path::Path::new(&p.repo_path), &p.ref_name)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "branch": branch }))
            }
            methods::GET_WORKTREE_SETTINGS => RpcReply::value(&self.repos.worktree_settings()),
            methods::SET_WORKTREE_SETTINGS => {
                let settings: halterio_proto::WorktreeSettings = parse_params(params)?;
                let status = self
                    .repos
                    .set_worktree_settings(settings)
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&status)
            }
            methods::LIST_FOLDERS => {
                let p: ListFoldersParams = parse_params(params)?;
                let listing = self
                    .repos
                    .list_folders(p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&listing)
            }
            methods::SEARCH_HOME_FOLDERS => {
                let request: halterio_proto::SearchHomeFoldersRequest = parse_params(params)?;
                if request.query.chars().count() > 256 {
                    return Err(RpcError::BadParams(
                        "SearchHomeFolders query must not exceed 256 characters".into(),
                    ));
                }
                let limit = request
                    .limit
                    .map_or(crate::repos::HOME_FOLDER_RESULTS, usize::from)
                    .min(crate::repos::HOME_FOLDER_MAX_RESULTS);
                let result = self
                    .repos
                    .search_home_folders(request.query, limit)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&result)
            }
            methods::RELEASE_HOME_FOLDER_SEARCH => {
                self.repos.release_home_folder_search();
                RpcReply::value(&serde_json::json!({}))
            }
            methods::LIST_DRIVES => {
                let mut drives = self
                    .repos
                    .list_drives()
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if let Some(wsl) = &self.wsl {
                    drives.extend(wsl.drive_roots());
                }
                RpcReply::value(&halterio_proto::DriveListing { drives })
            }
            methods::SEARCH_FILES => {
                let p: FileSearchParams = parse_params(params)?;
                if p.query.chars().count() > 256 {
                    return Err(RpcError::BadParams(
                        "SearchFiles query must not exceed 256 characters".into(),
                    ));
                }
                let matches = tokio::time::timeout(FILE_SEARCH_RPC_TIMEOUT, async {
                    let root = self.file_search_root(&p).await?;
                    let featured_paths = p
                        .chat_id
                        .as_deref()
                        .filter(|_| p.query.is_empty())
                        .map(|chat_id| self.featured_file_paths(chat_id))
                        .unwrap_or_default();
                    self.repos
                        .search_files(root, p.query, featured_paths)
                        .await
                        .map_err(|e| RpcError::Failed(e.to_string()))
                })
                .await
                .map_err(|_| RpcError::Failed("file search timed out".into()))??;
                RpcReply::value(&matches)
            }
            methods::LIST_WORKSPACE_DIRECTORY => {
                let request: halterio_proto::ListWorkspaceDirectoryRequest = parse_params(params)?;
                let page = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.list_directory(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace directory listing timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&page)
            }
            methods::SEARCH_WORKSPACE_FILES => {
                let request: halterio_proto::SearchWorkspaceFilesRequest = parse_params(params)?;
                let matches = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.search(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file search timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&matches)
            }
            methods::SEARCH_WORKSPACE_CONTENT => {
                let request: halterio_proto::SearchWorkspaceContentRequest = parse_params(params)?;
                let result = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.search_content(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace content search timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&result)
            }
            methods::WARM_WORKSPACE_SEARCH => {
                let request: halterio_proto::WarmWorkspaceSearchRequest = parse_params(params)?;
                let result = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.warm_search(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace search warm-up timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&result)
            }
            methods::READ_WORKSPACE_IMAGE => {
                let request: halterio_proto::ReadWorkspaceImageRequest = parse_params(params)?;
                let chunk = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_image(request),
                )
                .await
                .map_err(|_| RpcError::Failed("Workspace image read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&chunk)
            }
            methods::READ_WORKSPACE_FILE => {
                let request: halterio_proto::ReadWorkspaceFileRequest = parse_params(params)?;
                let file = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.read_file(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file read timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&file)
            }
            methods::DELETE_WORKSPACE_ENTRY => {
                let request: halterio_proto::DeleteWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .delete_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::MOVE_WORKSPACE_ENTRY => {
                let request: halterio_proto::MoveWorkspaceEntryRequest = parse_params(params)?;
                let outcome = self
                    .workspace_files
                    .move_entry(request)
                    .await
                    .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::WRITE_WORKSPACE_FILE => {
                let request: halterio_proto::WriteWorkspaceFileRequest = parse_params(params)?;
                let outcome = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    self.workspace_files.write_file(request),
                )
                .await
                .map_err(|_| RpcError::Failed("workspace file write timed out".into()))?
                .map_err(RpcError::from)?;
                RpcReply::value(&outcome)
            }
            methods::WATCH_WORKSPACE_FILES => {
                let request: halterio_proto::WatchWorkspaceFilesRequest = parse_params(params)?;
                let subscription = self
                    .workspace_files
                    .watch_files(request)
                    .await
                    .map_err(RpcError::from)?;
                let stream = futures::stream::unfold(subscription, |mut subscription| async move {
                    let changes = subscription.recv().await?;
                    let value = serde_json::to_value(changes).ok()?;
                    Some((value, subscription))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::CREATE_WORKTREE => {
                let p: CreateWorktreeParams = parse_params(params)?;
                let setup_space = match p.space_id.as_deref() {
                    Some(space_id) => {
                        let space = self.local_project_action_space(space_id)?;
                        let space_root = std::fs::canonicalize(&space.path)
                            .map_err(|_| RpcError::Failed("Project root is unavailable".into()))?;
                        let repo_root = std::fs::canonicalize(&p.repo_path).map_err(|_| {
                            RpcError::Failed("Worktree repository is unavailable".into())
                        })?;
                        if space_root != repo_root {
                            return Err(RpcError::Failed(
                                "Worktree repository does not match project space".into(),
                            ));
                        }
                        Some((space, space_root))
                    }
                    None => None,
                };
                let worktree = self
                    .repos
                    .create_worktree(std::path::Path::new(&p.repo_path), &p.branch)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let worktree_include = self
                    .repos
                    .take_worktree_include_report(std::path::Path::new(&worktree.path));
                let mut outcome = CreateWorktreeOutcome {
                    worktree,
                    setup_action: None,
                    setup_error: None,
                    worktree_include,
                };
                if let Some((space, project_root)) = setup_space {
                    match crate::project_actions::start_worktree_setup(
                        &self.project_actions,
                        &self.terminals,
                        &space,
                        &project_root,
                        std::path::Path::new(&outcome.worktree.path),
                    ) {
                        Ok(run) => outcome.setup_action = run,
                        Err(err) => outcome.setup_error = Some(err.to_string()),
                    }
                }
                RpcReply::value(&outcome)
            }
            methods::DELETE_WORKTREE => {
                let p: DeleteWorktreeParams = parse_params(params)?;
                let teardown = self
                    .repos
                    .delete_worktree_reporting(
                        std::path::Path::new(&p.repo_path),
                        std::path::Path::new(&p.worktree_path),
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true, "teardown": teardown }))
            }
            methods::LIST_PROJECT_ACTIONS => {
                let p: ListProjectActionsParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                // Snapshots discover repository files; keep all filesystem work
                // (including mutation persistence below) off the async worker.
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.snapshot(&space.id, std::path::Path::new(&space.path))
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::UPSERT_PROJECT_ACTION => {
                let p: UpsertProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.upsert(
                        &space.id,
                        std::path::Path::new(&space.path),
                        p.action_id.as_deref(),
                        p.action,
                    )
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::DELETE_PROJECT_ACTION => {
                let p: DeleteProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                let actions = self.project_actions.clone();
                let snapshot = tokio::task::spawn_blocking(move || {
                    actions.delete(&space.id, std::path::Path::new(&space.path), &p.action_id)
                })
                .await
                .map_err(|err| RpcError::Failed(err.to_string()))?
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                RpcReply::value(&snapshot)
            }
            methods::RUN_PROJECT_ACTION => {
                let p: RunProjectActionParams = parse_params(params)?;
                let space = self.local_project_action_space(&p.space_id)?;
                // The new-session canvas (`space-canvas:{spaceId}`) has no
                // chat yet: its actions run in the project's own folder.
                let on_canvas = canvas_space_id(&p.chat_id) == Some(space.id.as_str());
                let cwd = if on_canvas {
                    std::path::PathBuf::from(&space.path)
                } else {
                    let chat = self
                        .workspace
                        .chat(&p.chat_id)
                        .map_err(|err| RpcError::Failed(err.to_string()))?
                        .ok_or_else(|| RpcError::Failed("Project chat not found".into()))?;
                    if chat.device_id != self.doc_host.device_id() {
                        return Err(RpcError::Failed(
                            "Project chat belongs to another device".into(),
                        ));
                    }
                    if chat.space_id.as_deref() != Some(space.id.as_str()) {
                        return Err(RpcError::Failed(
                            "Project chat belongs to another space".into(),
                        ));
                    }
                    chat.cwd.map(std::path::PathBuf::from).ok_or_else(|| {
                        RpcError::Failed("Project chat has no checkout".into())
                    })?
                };
                let checkout = self
                    .repos
                    .workspace_checkout(std::path::Path::new(&space.path), &cwd)
                    .await
                    .ok_or_else(|| {
                        RpcError::Failed("Project chat checkout is unavailable".into())
                    })?;
                let project_root = std::fs::canonicalize(&space.path)
                    .map_err(|_| RpcError::Failed("Project root is unavailable".into()))?;
                let action = self
                    .project_actions
                    .action(&space.id, std::path::Path::new(&space.path), &p.action_id)
                    .map_err(|err| RpcError::Failed(err.to_string()))?
                    .ok_or_else(|| RpcError::Failed("Project action not found".into()))?;
                let run = crate::project_actions::launch_project_action(
                    &self.terminals,
                    &action,
                    &project_root,
                    &checkout,
                    p.cols,
                    p.rows,
                )
                .map_err(|err| RpcError::Failed(err.to_string()))?;
                if !on_canvas {
                    self.terminals
                        .associate_chat(&run.terminal.id, &p.chat_id)
                        .map_err(|err| RpcError::Failed(err.to_string()))?;
                }
                RpcReply::value(&run)
            }
            methods::OPEN_TERMINAL => {
                let p: OpenTerminalParams = parse_params(params)?;
                // Prefer an explicit real path (new-chat canvas has no row
                // yet). `space-canvas:{spaceId}` names the selected project
                // so a missing/tilde cwd still lands in that folder.
                let chat_cwd = self
                    .workspace
                    .chat(&p.chat_id)
                    .ok()
                    .flatten()
                    .and_then(|chat| chat.cwd);
                let space_cwd = canvas_space_id(&p.chat_id).and_then(|space_id| {
                    self.workspace
                        .space(space_id)
                        .ok()
                        .flatten()
                        .map(|space| space.path)
                });
                let cwd = resolve_open_terminal_cwd(
                    p.cwd,
                    chat_cwd,
                    space_cwd,
                    &self.repos.scratch_root(),
                )
                .map_err(|error| RpcError::Failed(error.to_string()))?;
                let session = self
                    .terminals
                    .open(&cwd, p.cols, p.rows)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if self.workspace.chat(&p.chat_id).ok().flatten().is_some() {
                    self.terminals
                        .associate_chat(&session.id, &p.chat_id)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                }
                RpcReply::value(&session)
            }
            methods::SUBSCRIBE_TERMINAL => {
                let p: SubscribeTerminalParams = parse_params(params)?;
                let rx = self
                    .terminals
                    .subscribe(&p.terminal_id, p.after_seq)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let stream = futures::stream::unfold(rx, |mut rx| async move {
                    let event = rx.recv().await?;
                    let value = serde_json::to_value(&event).ok()?;
                    Some((value, rx))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::WRITE_TERMINAL => {
                let p: WriteTerminalParams = parse_params(params)?;
                self.terminals
                    .write(&p.terminal_id, &p.data)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::RESIZE_TERMINAL => {
                let p: ResizeTerminalParams = parse_params(params)?;
                self.terminals
                    .resize(&p.terminal_id, p.cols, p.rows)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::CLOSE_TERMINAL => {
                let p: TerminalIdParams = parse_params(params)?;
                self.terminals
                    .close(&p.terminal_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::LIST_AGENT_ACCOUNTS => {
                let p: ListAgentAccountsParams = parse_params(params)?;
                let mut snapshot = self
                    .agent_accounts
                    .list(p.force_usage.unwrap_or(false))
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                self.registry.add_accounts(&mut snapshot.accounts).await;
                RpcReply::value(&snapshot)
            }
            methods::ACTIVATE_AGENT_ACCOUNT => {
                self.voice.retire();
                let p: AgentAccountParams = parse_params(params)?;
                let mut snapshot = self
                    .agent_accounts
                    .activate(p.harness, &p.account_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                self.registry.add_accounts(&mut snapshot.accounts).await;
                RpcReply::value(&snapshot)
            }
            methods::FORGET_AGENT_ACCOUNT => {
                self.voice.retire();
                let p: AgentAccountParams = parse_params(params)?;
                let mut snapshot = self
                    .agent_accounts
                    .forget(p.harness, &p.account_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                crate::model_discovery::credentials_changed(p.harness);
                self.registry.add_accounts(&mut snapshot.accounts).await;
                RpcReply::value(&snapshot)
            }
            methods::SET_PROJECT_ACCOUNT => {
                let p: ProjectAccountParams = parse_params(params)?;
                let mut snapshot = self
                    .agent_accounts
                    .set_project_account(&p.project, p.harness, p.account_id.as_deref())
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                self.registry.add_accounts(&mut snapshot.accounts).await;
                RpcReply::value(&snapshot)
            }
            methods::START_AGENT_LOGIN => {
                let p: StartAgentLoginParams = parse_params(params)?;
                // A requester naming this device is no remote login at all:
                // publishing a callback route for ourselves would be a no-op
                // at best, so never register one.
                let own_id = self.doc_host.device_id();
                let requester = p
                    .requester_device_id
                    .as_deref()
                    .filter(|requester| !requester.is_empty() && *requester != own_id);
                let start = self
                    .agent_accounts
                    .start_account_login(
                        p.harness,
                        p.provider.as_deref(),
                        p.account_id.as_deref(),
                        requester,
                    )
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&start)
            }
            methods::RELAY_AGENT_LOGIN_CALLBACK => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    login_id: String,
                    requester_device_id: String,
                    path: String,
                }
                let p: Params = parse_params(params)?;
                let relayed = self
                    .agent_accounts
                    .relay_callback(&p.login_id, &p.requester_device_id, &p.path)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&relayed)
            }
            methods::COMPLETE_AGENT_LOGIN => {
                let p: CompleteAgentLoginParams = parse_params(params)?;
                let mut snapshot = self
                    .agent_accounts
                    .complete_login(&p.login_id, &p.code)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                self.registry.add_accounts(&mut snapshot.accounts).await;
                RpcReply::value(&snapshot)
            }
            methods::POLL_AGENT_LOGIN => {
                let p: LoginIdParams = parse_params(params)?;
                let poll = self
                    .agent_accounts
                    .poll_login(&p.login_id)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&poll)
            }
            methods::CANCEL_AGENT_LOGIN => {
                let p: LoginIdParams = parse_params(params)?;
                self.agent_accounts.cancel_login(&p.login_id);
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::UPLOAD_CHUNK => {
                let p: UploadChunkParams = parse_params(params)?;
                self.uploads
                    .append(&p.upload_id, &p.data, p.seq)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
            methods::UPLOAD_COMMIT => {
                let p: UploadCommitParams = parse_params(params)?;
                let path = self
                    .uploads
                    .commit(&p.upload_id, &p.file_name)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                // Bytes just landed on this device: any command deferred on
                // them (queued-attachment refs) is executable NOW.
                self.doc_host.kick_drains();
                RpcReply::value(&serde_json::json!({ "path": path }))
            }
            methods::READ_ATTACHMENT_CHUNK => {
                let p: ReadAttachmentChunkParams = parse_params(params)?;
                // Path jail: the uploads dir plus the folders of the chats
                // this computer hosts (A-10: never another device's, and
                // never `/`, home or the engine's data folder).
                let roots = crate::uploads::attachment_roots(
                    self.workspace.read_chats().unwrap_or_default(),
                    self.workspace.device_id(),
                    &self.repos,
                );
                let uploads = self.uploads.clone();
                let chunk = tokio::task::spawn_blocking(move || {
                    uploads.read_chunk(&p.path, p.offset, &roots)
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&chunk)
            }
            methods::PUBLISH_VISUAL => {
                let p: PublishVisualParams = parse_params(params)?;
                let title: String = p
                    .title
                    .trim()
                    .chars()
                    .take(halterio_proto::VISUAL_MAX_TITLE_CHARS)
                    .collect();
                if title.is_empty() {
                    return Err(RpcError::BadParams("title is empty".into()));
                }
                if p.script.trim().is_empty() || p.script.len() > halterio_proto::VISUAL_MAX_BYTES {
                    return Err(RpcError::BadParams(format!(
                        "script must be 1 to {} bytes",
                        halterio_proto::VISUAL_MAX_BYTES
                    )));
                }
                // Before decoding and storing anything (checked again below).
                if !self.sessions.has_run(&p.chat_id) {
                    return Err(no_turn_for_visual());
                }
                let id = format!("v:{}", crate::new_id());
                let assets = decode_visual_assets(&p.assets)?;
                // Run the script the way the desktop will (setup, render,
                // every draw, every control) before anyone sees it, so the
                // agent gets its errors with line numbers and can fix them.
                let uploads = self.uploads.clone();
                let (stored_id, script) = (id.clone(), p.script);
                let (path, report) = tokio::task::spawn_blocking(move || {
                    let files = halterio_visual::Assets::new(
                        assets
                            .iter()
                            .map(|(name, bytes)| (name.clone(), bytes.as_slice().into()))
                            .collect(),
                    );
                    let checked = halterio_visual::check_with_assets(
                        &script,
                        halterio_visual::seed_for(&stored_id),
                        files,
                    );
                    let report = checked
                        .map_err(|e| RpcError::BadParams(format!("visual script failed: {e}")))?;
                    // Assets first: a script is only ever found with its files.
                    uploads
                        .store_visual_assets(&stored_id, &assets)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let path = uploads.store_visual(&stored_id, &script).map_err(|e| {
                        uploads.remove_visual(&stored_id);
                        RpcError::Failed(e.to_string())
                    })?;
                    Ok::<_, RpcError>((path, report))
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))??;
                let event = AgentEvent::Visual {
                    id: id.clone(),
                    path: path.clone(),
                    title: title.clone(),
                };
                if !self.sessions.inject_event(&p.chat_id, event) {
                    self.uploads.remove_visual(&id);
                    return Err(no_turn_for_visual());
                }
                RpcReply::value(&serde_json::json!({
                    "id": id,
                    "title": title,
                    "checkedInteractions": report.interactions,
                    "printed": report.logs,
                }))
            }
            methods::FETCH_TOOL_BLOB => {
                let p: FetchToolBlobParams = parse_params(params)?;
                let text = self
                    .doc_host
                    .fetch_tool_blob(&p.blob_ref)
                    .await
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                RpcReply::value(&serde_json::json!({ "text": text }))
            }
            other => Err(RpcError::UnknownMethod(other.to_string())),
        }
    }
}

/// Whether a sign-in started on another device should begin on the page
/// that shows a code to paste: it takes one (`paste_url`, Claude Code), its
/// redirect needs a loopback callback here, and the device is a Direct Link
/// host (a Cloud computer), which the callback tunnel can't reach. Pure.
fn starts_on_pasted_code(
    start: &halterio_proto::AgentLoginStart,
    needs_tunnel: bool,
    direct_link_host: bool,
) -> bool {
    start.callback_port.is_some() && start.paste_url.is_some() && needs_tunnel && direct_link_host
}

#[cfg(test)]
mod tests {
    /// A Cloud computer's Claude sign-in starts on the pasted code: its
    /// `localhost` callback is out of reach from here. Other cases keep the
    /// browser callback (tunnel or shared loopback).
    #[test]
    fn a_direct_link_host_signs_claude_in_with_a_pasted_code() {
        let start = halterio_proto::AgentLoginStart {
            login_id: "l".into(),
            url: "https://claude.com/cai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A34991%2Fcallback".into(),
            mode: halterio_proto::AgentLoginMode::Browser,
            callback_port: Some(34991),
            paste_url: Some("https://claude.com/cai/oauth/authorize?code=true".into()),
            user_code: None,
        };
        assert!(super::starts_on_pasted_code(&start, true, true));
        assert!(!super::starts_on_pasted_code(&start, true, false), "a mesh peer keeps the tunnel");
        assert!(!super::starts_on_pasted_code(&start, false, true), "WSL shares the loopback");
        let codex = halterio_proto::AgentLoginStart { paste_url: None, ..start.clone() };
        assert!(!super::starts_on_pasted_code(&codex, true, true), "nothing to paste");
    }

    use super::*;

    #[test]
    fn only_calls_that_do_something_wake_a_cloud_computer() {
        assert!(!wakes_cloud_computer(methods::ENGINE_INFO));
        assert!(wakes_cloud_computer(methods::MUTATE));
        assert!(wakes_cloud_computer(methods::START_AGENT_LOGIN));
        // What an open chat or Files panel does on its own (2026-11-10: a
        // Windows app woke an idle-stopped Cloud computer minutes after each
        // stop).
        for passive in [
            methods::WATCH_WORKSPACE_FILES,
            methods::LIST_WORKSPACE_DIRECTORY,
            methods::LIST_PROJECT_ACTIONS,
            methods::WARM_WORKSPACE_SEARCH,
            methods::READ_WORKSPACE_FILE,
            methods::SUBSCRIBE_TERMINAL,
            methods::RESIZE_TERMINAL,
            methods::CHECK_HARNESS_UPDATES,
            methods::POLL_AGENT_LOGIN,
            methods::RENEW_QUEUED_MESSAGE_EDIT,
        ] {
            assert!(!wakes_cloud_computer(passive), "{passive} must not wake");
        }
        for action in [
            methods::QUEUE_MESSAGE,
            methods::QUEUE_COMMAND,
            methods::OPEN_TERMINAL,
            methods::WRITE_TERMINAL,
            methods::WRITE_WORKSPACE_FILE,
            methods::WRITE_HIVE_FILE,
            methods::RUN_PROJECT_ACTION,
            methods::CREATE_WORKTREE,
            methods::CLONE_REPO,
            methods::INSTALL_HARNESS,
            // Continuing a session from or on one (DAN-130).
            methods::PREPARE_CHAT_CONTINUATION,
            methods::PREPARE_CONTINUATION_TARGET,
            methods::START_CHAT_CONTINUATION,
        ] {
            assert!(wakes_cloud_computer(action), "{action} must wake");
        }
        assert!(!mutate_wakes_cloud_computer("markChatSeen"));
        assert!(mutate_wakes_cloud_computer("createChat"));
        assert!(mutate_wakes_cloud_computer("renameChat"));
    }

    /// Paired devices are checked per `Mutate` op, so a new op stays out of
    /// their reach only until it's classified in `policy::MUTATE_OPS`.
    #[test]
    fn every_mutate_op_has_a_remote_rule() {
        // "unknown variant `?`, expected one of `createChat`, `createSpace`, …"
        let err = serde_json::from_value::<MutateParams>(serde_json::json!({"op": "?"}))
            .unwrap_err()
            .to_string();
        let ops: std::collections::BTreeSet<&str> = err.split('`').skip(3).step_by(2).collect();
        let ruled: std::collections::BTreeSet<&str> = halterio_remote::policy::MUTATE_OPS
            .iter()
            .map(|(op, _)| *op)
            .collect();
        assert!(ops.contains("createChat"), "{err}");
        assert_eq!(ops, ruled, "classify these in policy::MUTATE_OPS");
    }

    #[tokio::test]
    async fn diff_stats_stream_sends_counts_only_when_they_change() {
        use futures::StreamExt;
        let diff = |patch: &str, additions: u32| halterio_proto::CheckoutDiff {
            checkout_id: "c1".into(),
            device_id: "d1".into(),
            cwd: "/repo".into(),
            patch: patch.into(),
            files: Vec::new(),
            additions,
            deletions: 2,
            truncated: false,
            checksum: patch.into(),
            updated_at: chrono::Utc::now(),
        };
        let (tx, rx) = watch::channel(vec![diff("a", 3)]);
        let mut stream = diff_stats_stream(rx);
        let first = stream.next().await.unwrap();
        assert_eq!(first[0]["additions"], 3);
        assert!(first[0].get("patch").is_none());
        // Same counts, new patch: nothing crosses the connection.
        tx.send(vec![diff("b", 3)]).unwrap();
        tx.send(vec![diff("c", 5)]).unwrap();
        let next = stream.next().await.unwrap();
        assert_eq!(next[0]["additions"], 5);
    }

    #[tokio::test]
    async fn voice_owner_is_shared_across_services_and_shutdown_retires_it() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let first = core.rpc_service();
        let second = core.rpc_service();
        let lease = first.voice.reserve("chat").unwrap();
        assert!(second.voice.owns_chat("chat"));
        assert_eq!(
            second.voice.reserve("other").unwrap_err(),
            halterio_proto::voice::VoiceRejection::Busy
        );
        let owner = second.voice.own(lease).unwrap();
        core.sessions.shutdown().await;
        assert!(!first.voice.owns_chat("chat"));
        drop(owner);
    }

    #[tokio::test]
    async fn chats_created_by_a_voice_orchestrator_are_top_level() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let orchestrator = format!("{}1", halterio_proto::voice::ORCHESTRATOR_CHAT_PREFIX);
        for (chat, parent, expected) in [
            ("worker", orchestrator.as_str(), None),
            ("side", "ordinary", Some("ordinary")),
        ] {
            rpc.handle(
                methods::MUTATE,
                serde_json::json!({"op":"createChat", "chatId":chat,
                    "parentChatId":parent, "deviceId":core.device_id,
                    "config":{"harness":"codex","sandbox":"workspace-write"}}),
            )
            .await
            .unwrap();
            let row = core.workspace.chat(chat).unwrap().unwrap();
            assert_eq!(row.parent_chat_id.as_deref(), expected);
        }
        core.sessions.shutdown().await;
    }


    #[tokio::test]
    async fn a_session_links_and_unlinks_a_pull_request() {
        use halterio_proto::session_pull_requests::PullRequestLinkSource::{
            Agent, Created, Dismissed, Manual,
        };
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"createChat", "chatId":"c1", "deviceId":core.device_id,
                "config":{"harness":"codex","sandbox":"workspace-write"}}),
        )
        .await
        .unwrap();
        let url = "https://github.com/acme/app/pull/12";
        let links = || core.workspace.sidebar_preferences_snapshot().pull_requests;

        // An agent's `gh pr create`, reported with its output.
        let finished = core.session_pull_requests.clone();
        finished.note_command("c1", "/repo", "gh pr create --fill", Some(url));
        assert_eq!(links()[0].source, Created);
        assert_eq!(links()[0].url, url);
        // A command that only mentions it, or fails to read one, links nothing.
        finished.note_command("c1", "/repo", "gh pr view 13", Some("https://github.com/acme/app/pull/13"));
        assert_eq!(links().len(), 1);

        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"unlinkChatPullRequest", "chatId":"c1", "url":url}),
        )
        .await
        .unwrap();
        assert_eq!(links()[0].source, Dismissed);
        finished.note_command("c1", "/repo", "gh pr create --fill", Some(url));
        assert_eq!(links()[0].source, Dismissed);

        let link = |by_agent| {
            serde_json::json!({"op":"linkChatPullRequest", "chatId":"c1", "url":url, "byAgent":by_agent})
        };
        rpc.handle(methods::MUTATE, link(false)).await.unwrap();
        assert_eq!(links()[0].source, Manual);
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"unlinkChatPullRequest", "chatId":"c1", "url":url}),
        )
        .await
        .unwrap();
        rpc.handle(methods::MUTATE, link(true)).await.unwrap();
        assert_eq!(links()[0].source, Agent);
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn the_limit_resume_switches_reach_the_sidebar_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"createChat", "chatId":"c1", "deviceId":core.device_id,
                "config":{"harness":"codex","sandbox":"workspace-write"}}),
        )
        .await
        .unwrap();
        for op in [
            serde_json::json!({"op":"setLimitResume", "on":false}),
            serde_json::json!({"op":"setChatLimitResume", "chatId":"c1", "on":true}),
        ] {
            rpc.handle(methods::MUTATE, op).await.unwrap();
        }
        let switches = core.workspace.sidebar_preferences_snapshot().limit_resume;
        assert!(!switches.on);
        assert!(switches.resumes("c1"));
        assert!(!switches.resumes("c2"));

        // Nothing is waiting, so neither verb has anything to do.
        for action in ["cancel", "resumeNow"] {
            let params = serde_json::json!({"chatId":"c1", "action":action});
            let reply = rpc.handle(methods::LIMIT_RESUME, params).await.unwrap();
            let RpcReply::Value(reply) = reply else {
                panic!("a unary reply");
            };
            assert_eq!(reply["applied"], false);
        }
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_failed_script_links_only_the_url_it_printed() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        core.rpc_service()
            .handle(
                methods::MUTATE,
                serde_json::json!({"op":"createChat", "chatId":"c1", "deviceId":core.device_id,
                    "config":{"harness":"codex","sandbox":"workspace-write"}}),
            )
            .await
            .unwrap();
        let links = || core.workspace.sidebar_preferences_snapshot().pull_requests;
        let finished = core.session_pull_requests.clone();
        finished.note_failed_command("c1", "gh pr create --fill", Some("a pull request already exists"));
        assert_eq!(links(), []);
        let url = "https://github.com/acme/app/pull/14";
        finished.note_failed_command("c1", "gh pr create --fill && gh pr checks", Some(url));
        assert_eq!(links()[0].url, url);
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn a_snooze_reaches_the_sidebar_preferences_and_wakes() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"createChat", "chatId":"c1", "deviceId":core.device_id,
                "config":{"harness":"codex","sandbox":"workspace-write"}}),
        )
        .await
        .unwrap();
        let snooze = |until: serde_json::Value| {
            serde_json::json!({"op":"setChatSnooze", "chatId":"c1", "until": until})
        };
        rpc.handle(methods::MUTATE, snooze(serde_json::json!(4_102_444_800_000_i64)))
            .await
            .unwrap();
        let snoozes = core.workspace.sidebar_preferences_snapshot().snoozes;
        assert_eq!(snoozes.len(), 1);
        assert_eq!(snoozes[0].session_id, "c1");
        assert_eq!(snoozes[0].until_ms, 4_102_444_800_000);

        rpc.handle(methods::MUTATE, snooze(serde_json::Value::Null))
            .await
            .unwrap();
        assert!(core.workspace.sidebar_preferences_snapshot().snoozes.is_empty());
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn the_settle_switches_reach_the_sidebar_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        core.workspace
            .create_chat("c1", None, Some(&core.device_id), None, None)
            .unwrap();
        for op in [
            serde_json::json!({"op":"setSettleOnMerge", "on":false}),
            serde_json::json!({"op":"setChatSettleOnMerge", "chatId":"c1", "on":true}),
            serde_json::json!({"op":"setSettleIdleDays", "days":14}),
        ] {
            rpc.handle(methods::MUTATE, op).await.unwrap();
        }
        let settle = core.workspace.sidebar_preferences_snapshot().settle;
        assert!(!settle.on_merge);
        assert_eq!(settle.idle_days, 14);
        assert!(settle.settles_on_merge("c1"));
        assert!(!settle.settles_on_merge("c2"));
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn mesh_switches_refuse_an_agents_work_on_other_devices() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let here = rpc.doc_host.device_id().to_string();
        let create = |id: &str, device: &str, agent: bool| {
            let mut params = serde_json::json!({"op":"createChat", "chatId": id, "deviceId": device,
                "config":{"harness":"codex","sandbox":"workspace-write"}});
            if agent {
                params["agentOrigin"] = serde_json::json!({"chatId": "agent-chat"});
            }
            params
        };
        let failure = |result: Result<RpcReply, RpcError>| match result {
            Err(RpcError::Failed(message)) => message,
            Err(other) => panic!("unexpected error {other}"),
            Ok(_) => panic!("expected a refusal"),
        };
        let prompt = serde_json::json!({"targetDeviceId":"remote","chatId":"other",
            "agentOrigin":{"chatId":"agent-chat"},
            "command":{"kind":"steer","prompt":"go","messageId":null}});

        // On by default: the call goes on to routing (offline here).
        assert!(failure(rpc.handle(methods::QUEUE_COMMAND, prompt.clone()).await)
            .contains("cannot reach device remote"));
        rpc.handle(methods::MUTATE, create("c1", "remote", true)).await.unwrap();

        // "remote" stops taking work from agents on other devices.
        rpc.handle(methods::MUTATE, serde_json::json!({"op":"setMesh","deviceId":"remote","takesWork":false}))
            .await
            .unwrap();
        let settings = match rpc.handle(methods::GET_MESH_SETTINGS, serde_json::json!({})).await.unwrap() {
            RpcReply::Value(value) => value,
            RpcReply::Stream(_) => panic!("a value"),
        };
        assert_eq!(settings, serde_json::json!({"agents": true, "refusing": ["remote"]}));
        assert!(failure(rpc.handle(methods::MUTATE, create("c2", "remote", true)).await)
            .contains("doesn't take work from agents"));
        assert!(core.workspace.chat("c2").unwrap().is_none());
        assert!(failure(rpc.handle(methods::QUEUE_COMMAND, prompt.clone()).await)
            .contains("doesn't take work from agents"));
        // A person may, and so may an agent on that device itself, and an
        // interrupt isn't new work.
        rpc.handle(methods::MUTATE, create("c3", "remote", false)).await.unwrap();
        let mut own = create("c4", "remote", true);
        own["agentOrigin"]["deviceId"] = serde_json::json!("remote");
        rpc.handle(methods::MUTATE, own).await.unwrap();
        let mut interrupt = prompt.clone();
        interrupt["command"] = serde_json::json!({"kind":"interrupt"});
        assert!(failure(rpc.handle(methods::QUEUE_COMMAND, interrupt).await)
            .contains("cannot reach device remote"));

        // Off for every device: even one that takes work refuses.
        rpc.handle(methods::MUTATE, serde_json::json!({"op":"setMesh","agents":false}))
            .await
            .unwrap();
        assert!(failure(rpc.handle(methods::MUTATE, create("c5", "elsewhere", true)).await)
            .contains("Mesh is off"));
        // This device is never "another device" to its own agents.
        rpc.handle(methods::MUTATE, create("c6", &here, true)).await.unwrap();
        assert!(matches!(
            rpc.handle(methods::MUTATE, serde_json::json!({"op":"setMesh","deviceId":"remote"}))
                .await,
            Err(RpcError::BadParams(message)) if message.contains("takesWork")
        ));
        core.sessions.shutdown().await;
    }
    #[tokio::test]
    async fn voice_origin_uses_normal_remote_routing() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let lease = rpc.voice.reserve("voice-origin").unwrap();
        let owner = rpc.voice.own(lease).unwrap();
        for method in [methods::QUEUE_COMMAND, methods::QUEUE_MESSAGE] {
            let error = match rpc.handle(method, serde_json::json!({"originChatId":"voice-origin","targetDeviceId":"remote","chatId":"other"})).await {
                Err(error) => error,
                Ok(_) => panic!("offline remote routing unexpectedly succeeded"),
            };
            assert!(
                matches!(error, RpcError::Failed(ref message) if message == "cannot reach device remote: remote routing unavailable (offline)")
            );
        }
        // Voice origin follows the same forwarding boundary as ordinary MCP
        // calls; this fixture has no relay configured.
        rpc.handle(
            methods::MUTATE,
            serde_json::json!({"op":"createChat", "chatId":"remote-grok",
                "originChatId":"voice-origin", "deviceId":"remote",
                "config":{"harness":"grok","sandbox":"workspace-write"}}),
        )
        .await
        .unwrap();
        let chat = core.workspace.chat("remote-grok").unwrap().unwrap();
        assert_eq!(chat.device_id, "remote");
        assert_eq!(chat.config.unwrap().harness, HarnessId::Grok);
        drop(owner);
        core.sessions.shutdown().await;
    }

    // Each subprocess has private HOME/PATH/overrides, avoiding process-global test races.
    #[cfg(unix)]
    async fn installer_rpc_fixture(mode: &str) {
        use std::{os::unix::fs::PermissionsExt, sync::Arc};
        if std::env::var_os("HALTERIO_INSTALL_FIXTURE_CHILD").is_none() {
            let root = tempfile::tempdir().unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let script = match mode {
                "success" => {
                    "test -z \"$HALTERIO_INSTALL_FIXTURE_CHILD\" && test -z \"$CLAUDECODE\" && printf '#!/bin/sh\\necho 99.0.0\\n' > \"$CODEX_EXECUTABLE\" && /bin/chmod +x \"$CODEX_EXECUTABLE\""
                }
                "failure" => "echo 'fixture failure api_key=private' >&2; exit 7",
                "missing" => "exit 0",
                "cancel" => "echo ready > \"$READY_FILE\"; sleep 60",
                "npm" => "npm install -g @openai/codex",
                _ => unreachable!(),
            };
            let test = format!("rpc::tests::installer_rpc_{mode}");
            let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture", "--include-ignored"])
                .env("HALTERIO_INSTALL_FIXTURE_CHILD", root.path())
                .env("HALTERIO_INSTALLER_COMMAND_CODEX", script)
                .env("HALTERIO_NO_LOGIN_SHELL", "1")
                .env("HOME", root.path())
                .env("XDG_CONFIG_HOME", root.path().join("config"))
                .env("CODEX_EXECUTABLE", bin.join("codex"))
                .env("CLAUDECODE", "nested-test")
                .env("READY_FILE", root.path().join("ready"))
                .env("npm_config_prefix", root.path())
                .env("npm_config_cache", root.path().join("npm-cache"))
                .env(
                    "PATH",
                    std::env::join_paths(
                        std::iter::once(bin)
                            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                    )
                    .unwrap(),
                )
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{}", String::from_utf8_lossy(&output.stdout));
            return;
        }
        let root =
            std::path::PathBuf::from(std::env::var_os("HALTERIO_INSTALL_FIXTURE_CHILD").unwrap());
        let registry = Arc::new(HarnessRegistry::new());
        registry.register(Arc::new(halterio_harness::CodexHarness::new()));
        let core = crate::EngineCore::assemble(
            &root.join("engine"),
            registry.clone(),
            HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let params = serde_json::json!({"harness": "codex"});
        assert!(!registry.descriptors()[0].installed);
        assert_eq!(registry.descriptors()[0].enabled, Some(false));
        let result = if mode == "cancel" {
            let rpc = rpc.clone();
            let caller = tokio::spawn(async move {
                rpc.handle(
                    methods::INSTALL_HARNESS,
                    serde_json::json!({"harness": "codex"}),
                )
                .await
            });
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !root.join("ready").exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            // The catalog reports the running install, and the install
            // outlives a caller that went away (a Providers page reopened
            // mid-install used to lose it).
            assert!(registry.descriptors()[0].installing);
            caller.abort();
            let _ = caller.await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(registry.descriptors()[0].installing);
            // A second service for the same device must share the in-flight guard.
            let other = core.rpc_service();
            assert!(
                matches!(other.handle(methods::INSTALL_HARNESS, params.clone()).await, Err(RpcError::Failed(e)) if e == "already installing")
            );
            other.handle(methods::CANCEL_INSTALL, params).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while registry.descriptors()[0].installing {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            Err(RpcError::Failed("cancelled".into()))
        } else {
            rpc.handle(methods::INSTALL_HARNESS, params).await
        };
        match mode {
            "success" | "npm" => {
                let RpcReply::Value(value) = result.unwrap() else {
                    panic!("expected descriptors");
                };
                let list: Vec<crate::registry::HarnessDescriptor> =
                    serde_json::from_value(value).unwrap();
                assert!(list[0].installed);
                assert!(!list[0].installing);
                assert_eq!(list[0].enabled, Some(true));
                assert!(list[0].can_install);
                let path = root.join("bin/codex");
                assert!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o111 != 0);
                println!(
                    "InstallHarness ({mode}): installed=false/enabled=false -> installed=true/enabled=true; {}",
                    path.display()
                );
            }
            "failure" => assert!(
                matches!(result, Err(RpcError::Failed(e)) if e.contains("fixture failure") && e.contains("[REDACTED]") && !e.contains("private"))
            ),
            "missing" => assert!(
                matches!(result, Err(RpcError::Failed(e)) if e.contains("installer finished but `codex` was not found on PATH"))
            ),
            "cancel" => {
                assert!(matches!(result, Err(RpcError::Failed(e)) if e.contains("cancelled")));
                assert!(registry.installs.begin(HarnessId::Codex).is_ok());
            }
            _ => unreachable!(),
        }
        assert!(forwardable(methods::CANCEL_INSTALL));
        core.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_success() {
        installer_rpc_fixture("success").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_failure() {
        installer_rpc_fixture("failure").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_missing() {
        installer_rpc_fixture("missing").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn installer_rpc_cancel() {
        installer_rpc_fixture("cancel").await;
    }
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "downloads the official npm package into an isolated temporary prefix"]
    async fn installer_rpc_npm() {
        installer_rpc_fixture("npm").await;
    }

    #[tokio::test]
    async fn explicit_install_rpc_verifies_archive_and_refreshes_descriptors() {
        use sha2::{Digest, Sha512};
        use std::io::Write;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use halterio_harness::archive_install::{ArchivePin, ensure_installed, installed_entry};
        if std::env::var_os("HALTERIO_INSTALL_RPC_TEST").is_none() {
            let root = tempfile::tempdir().unwrap();
            let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rpc::tests::explicit_install_rpc_verifies_archive_and_refreshes_descriptors",
                    "--nocapture",
                ])
                .env("HALTERIO_INSTALL_RPC_TEST", "1")
                .env("HALTERIO_ADAPTERS_DIR", root.path())
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        if !halterio_harness::acp::can_install(HarnessId::Antigravity) {
            return;
        }
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("server", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let digest = Box::leak(format!("{:x}", Sha512::digest(&bytes)).into_boxed_str());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Box::leak(
            format!("http://{}/archive.zip", listener.local_addr().unwrap()).into_boxed_str(),
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            let mut buf = [0; 4096];
            while !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut buf).await.unwrap();
                assert!(count > 0, "archive request closed before its headers");
                headers.extend_from_slice(&buf[..count]);
            }
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            socket.write_all(&bytes).await.unwrap();
        });
        let pin = ArchivePin {
            name: "explicit-install-test",
            version: "1",
            url,
            entry: "server",
            sha512: digest,
        };
        let registry = HarnessRegistry::new();
        let descriptor = serde_json::from_value(serde_json::json!({
            "id": "antigravity", "name": "Antigravity", "supportsSteering": true,
            "steeringMode": "turn-boundary", "reasoningLevels": [], "installed": false
        }))
        .unwrap();
        registry.register_lazy(
            descriptor,
            Box::new(move || installed_entry(&pin).is_some()),
            Box::new(|| panic!("installation must not spawn the harness")),
        );
        assert!(!registry.descriptors()[0].installed);
        install_harness_with(&registry, HarnessId::Antigravity, || async {
            ensure_installed(pin, "Test adapter").await.map(|_| ())
        })
        .await
        .unwrap();
        let result = registry.descriptors();
        assert!(result[0].installed);
        assert_eq!(result[0].enabled, Some(true));
        assert!(result[0].can_install);
        assert!(installed_entry(&pin).unwrap().is_file());
        server.await.unwrap();
        // The verified marker makes another explicit install idempotent, even
        // after the archive server has stopped.
        install_harness_with(&registry, HarnessId::Antigravity, || async {
            ensure_installed(pin, "Test adapter").await.map(|_| ())
        })
        .await
        .unwrap();
        assert!(
            install_harness_with(&registry, HarnessId::Mock, || async {
                panic!("unsupported harness must not invoke an installer")
            })
            .await
            .is_err()
        );
        assert!(forwardable(methods::INSTALL_HARNESS));
        assert_eq!(
            forward_deadline(methods::INSTALL_HARNESS),
            std::time::Duration::from_secs(15 * 60)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn local_opening_tail_arrives_before_full_mirror_and_keeps_all_history() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(halterio_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store,
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: halterio_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("whale").unwrap();
        handle
            .doc()
            .push_message(&halterio_doc::SessionMessageEntry {
                id: "turn".into(),
                role: halterio_doc::MessageRole::Assistant,
                parts: (0..500)
                    .map(|i| halterio_doc::MessagePart::Text {
                        id: format!("part-{i}"),
                        text: "local text".into(),
                    })
                    .collect(),
                created_at: 0,
                device_id: "host".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        // Hold publication blocked: the opening must not await the full mirror.
        let held = handle.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocker = std::thread::spawn(move || {
            held.import_transcript(|| {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        locked_rx.recv().unwrap();
        let opening = tokio::time::timeout(
            Duration::from_secs(2),
            opening_doc_messages_stream(host.clone(), "whale".into()),
        )
        .await;
        release_tx.send(()).unwrap();
        blocker.join().unwrap();
        let mut stream = opening
            .expect("first paint must not wait for publication")
            .unwrap();
        let preview = stream.next().await.unwrap();
        assert_eq!(preview["historyPending"], true);
        assert_eq!(preview["reset"][0]["parts"].as_array().unwrap().len(), 128);
        assert_eq!(preview["reset"][0]["parts"][0]["id"], "part-372");
        // Changes between preview and subscribe must appear in the full reset.
        handle
            .write_user_message("arrived", "new local message", 1)
            .unwrap();
        let full = stream.next().await.unwrap();
        assert!(full.get("historyPending").is_none());
        assert_eq!(full["reset"][0]["parts"].as_array().unwrap().len(), 500);
        assert_eq!(full["reset"][1]["id"], "arrived");
        handle
            .write_user_message("live", "after attach", 2)
            .unwrap();
        let live = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        let mut entries = Vec::new();
        for value in [full, live] {
            let update: halterio_doc::TranscriptUpdate = serde_json::from_value(value).unwrap();
            halterio_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        }
        assert_eq!(entries.len(), 3);
        assert_eq!(entries.last().unwrap().id, "live");
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn antigravity_disable_does_not_launch_the_server() {
        let registry = HarnessRegistry::new();
        let executable = std::env::current_exe().unwrap();
        registry.register(std::sync::Arc::new(
            halterio_harness::AcpHarness::grok().with_executable(executable.clone()),
        ));
        registry.register(std::sync::Arc::new(
            halterio_harness::AcpHarness::antigravity().with_executable(executable),
        ));
        registry.set_enabled(HarnessId::Antigravity, true).unwrap();

        update_harness_enabled(&registry, HarnessId::Antigravity, false)
            .await
            .unwrap();
        assert!(!registry.enabled_set().contains(&HarnessId::Antigravity));
    }

    /// The UI's Switch/Forget calls send `{id, accountId, harness}` (+ optional
    /// `targetDeviceId`); the extra fields must be tolerated, `accountId` wins.
    #[test]
    fn list_models_force_is_optional_and_backward_compatible() {
        let old: ListModelsParams =
            serde_json::from_value(serde_json::json!({"harness":"codex"})).unwrap();
        assert!(!old.force && !old.detail && old.account.is_none());
        let forced: ListModelsParams =
            serde_json::from_value(serde_json::json!({"harness":"codex","force":true})).unwrap();
        assert!(forced.force);
    }

    #[test]
    fn agent_account_params_accept_ui_shape() {
        let p: AgentAccountParams = parse_params(serde_json::json!({
            "id": "acct-1",
            "accountId": "acct-1",
            "harness": "claude-code",
            "targetDeviceId": "dev-2",
        }))
        .expect("ui param shape");
        assert_eq!(p.account_id, "acct-1");
        assert_eq!(p.harness, HarnessId::ClaudeCode);
    }

    #[test]
    fn sidebar_preferences_mutation_accepts_desktop_wire_shape() {
        let p: MutateParams = parse_params(serde_json::json!({
            "op": "changeSidebarPin",
            "change": {"action":"move","sessionId":"chat-b","before":"chat-a","after":null},
        }))
        .expect("sidebar preferences params");
        assert!(matches!(
            p,
            MutateParams::ChangeSidebarPin { change: halterio_proto::SidebarPinChange::Move { session_id, before, .. } }
                if session_id == "chat-b" && before.as_deref() == Some("chat-a")
        ));
    }

    #[test]
    fn local_device_is_not_forwardable() {
        assert!(!forwardable(methods::LOCAL_DEVICE));
        assert!(!forwardable(methods::FOCUS_CHAT));
        assert!(!forwardable(methods::ENGINE_INFO));
        assert!(!forwardable(methods::ENGINE_READY));
        // T16: a computer's figures come from that computer.
        assert!(forwardable(methods::MACHINE_USAGE));
        assert!(!forwardable(methods::PROCESS_USAGE));
        assert!(forwardable(methods::QUEUE_COMMAND));
        assert!(forwardable(methods::LIMIT_RESUME));
        assert!(forwardable(methods::SEARCH_FILES));
        assert!(forwardable(methods::SEARCH_GIT_HISTORY));
        assert!(forwardable(methods::FETCH_ALL));
        assert!(forwardable(methods::RESOLVE_GIT_AVATARS));
        assert!(forwardable(methods::WATCH_CHECKOUT_CHANGE_REQUEST));
        assert!(is_stream_method(methods::WATCH_CHECKOUT_CHANGE_REQUEST));
        assert!(forwardable(methods::DISCARD_WORKING_TREE));
        assert!(forwardable(methods::GET_CHECKOUT_UPSTREAM));
        assert!(forwardable(methods::PULL_CHECKOUT));
        assert!(forwardable(methods::DRAFT_COMMIT_MESSAGE));
        assert!(forwardable(methods::COMMIT_CHECKOUT));
        assert!(forwardable(methods::GET_WRITING_SETTINGS));
        assert!(forwardable(methods::SET_WRITING_SETTINGS));
        assert!(forwardable(methods::LIST_WORKSPACE_DIRECTORY));
        assert!(forwardable(methods::SEARCH_WORKSPACE_FILES));
        assert!(forwardable(methods::READ_WORKSPACE_FILE));
        assert!(forwardable(methods::READ_WORKSPACE_IMAGE));
        assert!(forwardable(methods::DELETE_WORKSPACE_ENTRY));
        assert!(forwardable(methods::MOVE_WORKSPACE_ENTRY));
        assert!(forwardable(methods::WRITE_WORKSPACE_FILE));
        assert!(forwardable(methods::WATCH_WORKSPACE_FILES));
        assert!(forwardable(methods::WATCH_WORKSPACE_GIT_STATUS));
        assert!(!is_stream_method(methods::LIST_WORKSPACE_DIRECTORY));
        assert!(!is_stream_method(methods::SEARCH_WORKSPACE_FILES));
        assert!(forwardable(methods::WARM_WORKSPACE_SEARCH));
        assert!(!is_stream_method(methods::WARM_WORKSPACE_SEARCH));
        assert!(forwardable(methods::SEARCH_WORKSPACE_CONTENT));
        assert!(!is_stream_method(methods::SEARCH_WORKSPACE_CONTENT));
        assert!(forwardable(methods::SEARCH_HOME_FOLDERS));
        assert!(forwardable(methods::RELEASE_HOME_FOLDER_SEARCH));
        assert!(!is_stream_method(methods::READ_WORKSPACE_FILE));
        assert!(!is_stream_method(methods::WRITE_WORKSPACE_FILE));
        assert!(is_stream_method(methods::WATCH_WORKSPACE_FILES));
        assert!(is_stream_method(methods::WATCH_WORKSPACE_GIT_STATUS));
        assert!(forwardable(methods::WATCH_CHECKOUT_DIFF_STATS));
        assert!(is_stream_method(methods::WATCH_CHECKOUT_DIFF_STATS));
        assert!(forwardable(methods::WATCH_HARNESS_UPDATES));
        assert!(is_stream_method(methods::WATCH_HARNESS_UPDATES));
        assert!(forwardable(methods::CHECK_HARNESS_UPDATES));
        assert!(forwardable(methods::APPLY_HARNESS_UPDATE));
        assert!(forwardable(methods::LIST_CHANGE_REQUEST_PAGE));
        assert!(!is_stream_method(methods::LIST_CHANGE_REQUEST_PAGE));
        assert!(forwardable(methods::GET_CHANGE_REQUEST_REPOSITORY));
        assert!(forwardable(methods::GET_CHANGE_REQUEST));
        assert!(forwardable(methods::GET_CHANGE_REQUEST_DIFF));
        assert!(forwardable(methods::POST_CHANGE_REQUEST_COMMENT));
        // A merge runs with the GitHub account of the device it's called on.
        assert!(!forwardable(methods::MERGE_CHANGE_REQUEST));
        assert!(!is_stream_method(methods::POST_CHANGE_REQUEST_COMMENT));
        assert!(!is_stream_method(methods::GET_CHANGE_REQUEST));
        assert!(!is_stream_method(methods::GET_CHANGE_REQUEST_DIFF));
    }

    /// Every forwardable unary method gets a bounded reply deadline —
    /// interactive calls fail fast, network-bound git/update calls get the
    /// long leash, and nothing awaits forever (the "Sending…" wedge).
    #[test]
    fn forward_deadlines_are_tiered_and_bounded() {
        for method in [methods::LIST_MODELS, methods::LIST_COMMANDS] {
            assert_eq!(
                forward_deadline(method),
                std::time::Duration::from_secs(100)
            );
        }
        use std::time::Duration;
        assert_eq!(
            forward_deadline(methods::CREATE_WORKTREE),
            Duration::from_secs(120)
        );
        assert_eq!(
            forward_deadline(methods::CLONE_REPO),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(
            forward_deadline(methods::CREATE_REPO),
            Duration::from_secs(90)
        );
        assert_eq!(
            forward_deadline(methods::APPLY_HARNESS_UPDATE),
            Duration::from_secs(20 * 60)
        );
        assert_eq!(
            forward_deadline(methods::CHECK_HARNESS_UPDATES),
            Duration::from_secs(4 * 60)
        );
        assert_eq!(
            forward_deadline(methods::LIST_BRANCHES),
            Duration::from_secs(30)
        );
        assert_eq!(
            forward_deadline(methods::QUEUE_COMMAND),
            Duration::from_secs(30)
        );
        assert_eq!(
            forward_deadline(methods::LIST_CHANGE_REQUEST_PAGE),
            Duration::from_secs(30)
        );
        for (method, minutes) in [
            (methods::PREPARE_CHAT_CONTINUATION, 4),
            (methods::PREPARE_CONTINUATION_TARGET, 15),
            (methods::START_CHAT_CONTINUATION, 3),
        ] {
            assert!(forwardable(method), "{method}");
            assert_eq!(forward_deadline(method), Duration::from_secs(minutes * 60));
        }
        assert!(!forwardable(methods::CONTINUE_CHAT), "it runs here");
        // WA15: the commit RPCs outlast the host's own timeouts.
        assert_eq!(
            forward_deadline(methods::DRAFT_COMMIT_MESSAGE),
            Duration::from_secs(100)
        );
        assert_eq!(
            forward_deadline(methods::COMMIT_CHECKOUT),
            Duration::from_secs(10 * 60)
        );
        assert_eq!(
            forward_deadline(methods::DISCARD_WORKING_TREE),
            Duration::from_secs(2 * 60)
        );        // IM37: longer than the host's two-minute clone.
        for method in [methods::PREVIEW_SKILL, methods::INSTALL_SKILL, methods::UPDATE_SKILL] {
            assert!(forward_deadline(method) > crate::skills_manager::CLONE_TIMEOUT);
        }
    }

    #[test]
    fn pull_request_errors_are_stable_and_sanitized() {
        for (error, expected) in [
            (
                ChangeRequestError::CliUnavailable,
                capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE,
            ),
            (
                ChangeRequestError::Authentication,
                capability_errors::PULL_REQUESTS_AUTHENTICATION,
            ),
            (
                ChangeRequestError::RateLimited,
                capability_errors::PULL_REQUESTS_RATE_LIMITED,
            ),
            (
                ChangeRequestError::Timeout,
                capability_errors::PULL_REQUESTS_TIMEOUT,
            ),
            (
                ChangeRequestError::Decode,
                capability_errors::PULL_REQUESTS_DECODE,
            ),
            (
                ChangeRequestError::CommandFailed,
                capability_errors::PULL_REQUESTS_COMMAND_FAILED,
            ),
        ] {
            assert!(matches!(
                change_request_rpc_error(error),
                RpcError::Capability(code) if code == expected
            ));
        }
    }

    #[test]
    fn open_terminal_cwd_prefers_explicit_then_chat_then_space_then_home() {
        let home = crate::repos::session_home_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("/proj".into()),
                Some("/chat".into()),
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/proj"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                None,
                Some("/chat".into()),
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/chat"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("~".into()),
                None,
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/space",
            "tilde is a fallback, not an override of the selected project"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                None,
                None,
                Some("/space".into()),
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/space"
        );
        assert_eq!(
            resolve_open_terminal_cwd(None, None, None, std::path::Path::new("/scratch")).unwrap(),
            home
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("~".into()),
                Some("/chat".into()),
                None,
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/chat"
        );
        assert_eq!(
            resolve_open_terminal_cwd(
                Some("  ".into()),
                Some("/chat".into()),
                None,
                std::path::Path::new("/scratch")
            )
            .unwrap(),
            "/chat"
        );
        assert_eq!(canvas_space_id("space-canvas:s1"), Some("s1"));
        assert_eq!(canvas_space_id("space-canvas:"), None);
        assert_eq!(canvas_space_id("chat-1"), None);
    }

    #[test]
    fn tool_file_paths_keep_workspace_activity_only() {
        assert_eq!(
            tool_file_path(&ToolCall::EditFile {
                path: "src/main.rs".into(),
                old_string: None,
                new_string: None,
            }),
            Some("src/main.rs")
        );
        assert_eq!(
            tool_file_path(&ToolCall::Exec {
                command: "cargo test".into(),
            }),
            None
        );
    }
}

#[cfg(test)]
mod context_usage_tests {
    use super::*;
    use futures::StreamExt;
    use std::sync::Arc;

    #[tokio::test]
    async fn replay_cutoff_travels_with_coalesced_backfill_and_live_content() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use halterio_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(halterio_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: halterio_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("replay-chat").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "replay-chat")
            .with_handle(Arc::downgrade(&handle));
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        let first: halterio_doc::TranscriptUpdate =
            serde_json::from_value(stream.next().await.unwrap()).unwrap();
        assert!(first.replay_baseline.unwrap().entries.is_empty());

        let source = halterio_doc::SessionDoc::init("replay-chat").unwrap();
        let append = |id: &str| {
            source
                .push_message(&halterio_doc::SessionMessageEntry {
                    id: id.into(),
                    role: halterio_doc::MessageRole::Assistant,
                    parts: vec![halterio_doc::MessagePart::Text {
                        id: "text".into(),
                        text: id.into(),
                    }],
                    created_at: 0,
                    device_id: "writer".into(),
                    status: Some(halterio_doc::MessageStatus::Streaming),
                    continuation_of: None,
                    duration_ms: None,
                })
                .unwrap()
        };
        append("cached");
        sink.apply_checkpoint(&source.export_snapshot().unwrap(), 0)
            .unwrap();
        let checkpoint: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            checkpoint
                .replay_baseline
                .unwrap()
                .entries
                .contains_key("cached")
        );

        let version = source.doc().oplog_vv();
        append("away");
        sink.apply_replay_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            1,
        );
        let version = source.doc().oplog_vv();
        append("live");
        sink.apply_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            2,
        );
        // Neither the doc worker nor the RPC consumer ran between these
        // imports. They must not flatten their different presentation origins.
        let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let cutoff = update.replay_baseline.unwrap();
        assert!(cutoff.entries.contains_key("away"));
        assert!(!cutoff.entries.contains_key("live"));
        let mut entries = vec![];
        halterio_doc::apply_transcript_frame(&mut entries, checkpoint.frame).unwrap();
        halterio_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        assert_eq!(entries.len(), 3);

        let version = source.doc().oplog_vv();
        append("next-live");
        sink.apply_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            3,
        );
        let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            update.replay_baseline.is_none(),
            "live updates must not resend the history watermark"
        );
        let mut reopened = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        let opening: halterio_doc::TranscriptUpdate =
            serde_json::from_value(reopened.next().await.unwrap()).unwrap();
        assert_eq!(
            opening.replay_baseline.unwrap().entries.len(),
            4,
            "reopening includes all existing content as history"
        );
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn replay_metadata_and_backfill_leave_interleaved_local_content_live() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use halterio_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(halterio_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "host".into(),
                default_harness: halterio_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("interleaved").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "interleaved")
            .with_handle(Arc::downgrade(&handle));
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        stream.next().await.unwrap();
        let source = halterio_doc::SessionDoc::init("interleaved").unwrap();
        sink.apply_checkpoint(&source.export_snapshot().unwrap(), 0)
            .unwrap();
        let entry = |id: &str| halterio_doc::SessionMessageEntry {
            id: id.into(),
            role: halterio_doc::MessageRole::Assistant,
            parts: vec![halterio_doc::MessagePart::Text {
                id: "text".into(),
                text: id.into(),
            }],
            created_at: 0,
            device_id: "host".into(),
            status: Some(halterio_doc::MessageStatus::Streaming),
            continuation_of: None,
            duration_ms: None,
        };
        handle.doc().push_message(&entry("local-before")).unwrap();
        source.update_context_usage(Some(10), Some(100)).unwrap();
        sink.apply_replay_row(&source.export_snapshot().unwrap(), 1);
        let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            update.replay_baseline.is_none(),
            "metadata must not reset ongoing live animations"
        );
        let mut entries = vec![];
        halterio_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        assert_eq!(entries[0].id, "local-before");
        let version = source.doc().oplog_vv();
        source.push_message(&entry("historical")).unwrap();
        handle.doc().push_message(&entry("local-between")).unwrap();
        sink.apply_replay_row(
            &source
                .doc()
                .export(loro::ExportMode::updates(&version))
                .unwrap(),
            2,
        );
        handle.doc().push_message(&entry("local-after")).unwrap();
        let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let baseline = update.replay_baseline.unwrap();
        assert_eq!(baseline.entries.len(), 1);
        assert!(baseline.entries.contains_key("historical"));
        halterio_doc::apply_transcript_frame(&mut entries, update.frame).unwrap();
        assert_eq!(entries.len(), 4);
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn replay_preserves_each_watchers_opening_cutoff_without_consuming_live_text() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use halterio_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(halterio_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: halterio_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("cached-replay").unwrap();
        let sink =
            crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "cached-replay")
                .with_handle(Arc::downgrade(&handle));
        let source = halterio_doc::SessionDoc::init("cached-replay").unwrap();
        let mut writer = halterio_doc::SegmentWriter::begin(&source, "reply", "host", 0).unwrap();
        let text = |id: &str, value: &str| halterio_doc::MessagePart::Text {
            id: id.into(),
            text: value.into(),
        };
        let cached = text("body", "café histórico");
        writer.sync(&[cached.clone()]).unwrap();
        sink.apply_checkpoint(&source.export_snapshot().unwrap(), 0)
            .unwrap();
        // Cached content exists before the first watcher and never enters
        // the changed-parts tracker. It may not have been painted yet.
        let mut first = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        let opening: halterio_doc::TranscriptUpdate =
            serde_json::from_value(first.next().await.unwrap()).unwrap();
        assert_eq!(
            opening.replay_baseline.unwrap().entries["reply"]["body"],
            "café histórico".len()
        );

        let live = text("body", "café histórico y nuevo");
        writer.sync(&[live.clone()]).unwrap();
        sink.apply_row(&source.export_snapshot().unwrap(), 1);
        let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), first.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(update.replay_baseline.is_none());
        // A later subscriber sees a longer historical prefix, but must not
        // change the first subscriber's ongoing live animation.
        let mut second = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        let opening: halterio_doc::TranscriptUpdate =
            serde_json::from_value(second.next().await.unwrap()).unwrap();
        assert_eq!(
            opening.replay_baseline.unwrap().entries["reply"]["body"],
            "café histórico y nuevo".len()
        );

        let mut parts = vec![live];
        for ix in 0..2 {
            let id = format!("recovered-{ix}");
            parts.push(text(&id, "otro bloque histórico"));
            writer.sync(&parts).unwrap();
            sink.apply_replay_row(&source.export_snapshot().unwrap(), 2 + ix);
            for (stream, expected) in [
                (&mut first, "café histórico".len()),
                (&mut second, "café histórico y nuevo".len()),
            ] {
                let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
                    tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                        .await
                        .unwrap()
                        .unwrap(),
                )
                .unwrap();
                let baseline = update.replay_baseline.unwrap();
                assert_eq!(
                    baseline.entries["reply"].get("body"),
                    Some(&expected),
                    "replay must retain this watcher's opening cutoff, excluding later live bytes"
                );
                assert_eq!(
                    baseline.entries["reply"][&id],
                    "otro bloque histórico".len()
                );
                assert_eq!(baseline.entries["reply"].len(), 2 + ix as usize);
            }
        }
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn reopening_rearms_history_for_previously_live_text() {
        use crate::doc_host::{DocHost, DocHostConfig};
        use halterio_sync::chat_client::ChatDocSink;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(halterio_sync::DocsStore::open(dir.path()).unwrap());
        let host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: "viewer".into(),
                default_harness: halterio_proto::HarnessId::Mock,
                edge: None,
            },
        );
        let handle = host.open("reopen").unwrap();
        let sink = crate::chat2_host::EngineChatSink::new(&handle.doc_arc(), store, "reopen")
            .with_handle(Arc::downgrade(&handle));
        let source = halterio_doc::SessionDoc::init("reopen").unwrap();
        let mut writer = halterio_doc::SegmentWriter::begin(&source, "reply", "host", 0).unwrap();
        let part = |text: &str| halterio_doc::MessagePart::Text {
            id: "body".into(),
            text: text.into(),
        };
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        stream.next().await.unwrap();
        writer.sync(&[part("live")]).unwrap();
        sink.apply_row(&source.export_snapshot().unwrap(), 1);
        let _: serde_json::Value =
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap();
        drop(stream);
        // No unwatched commit clears provenance before the new attach.
        let mut stream = doc_messages_stream(handle.watch_messages(), handle.doc_arc());
        stream.next().await.unwrap();
        writer.sync(&[part("live plus recovered")]).unwrap();
        sink.apply_replay_row(&source.export_snapshot().unwrap(), 2);
        let update: halterio_doc::TranscriptUpdate = serde_json::from_value(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            update.replay_baseline.unwrap().entries["reply"]["body"],
            "live plus recovered".len()
        );
        host.shutdown_workers().await;
    }

    #[tokio::test]
    async fn context_only_commits_reach_remote_watch_and_reconnect() {
        let host = halterio_doc::SessionDoc::init("context-chat").unwrap();
        host.update_context_usage(Some(42000), Some(200000))
            .unwrap();
        // The viewing engine reads a replicated document, with no harness process.
        let remote = Arc::new(halterio_doc::SessionDoc::from_doc(loro::LoroDoc::new()));
        remote
            .doc()
            .import(&host.export_snapshot().unwrap())
            .unwrap();
        let (tx, rx) = watch::channel(crate::doc_host::TranscriptSnapshot::default());
        let mut stream = doc_messages_stream(rx, remote.clone());
        let first = stream.next().await.unwrap();
        assert_eq!(first["contextUsage"]["tokens"], 42000);
        assert!(first.get("reset").is_some());
        let version = host.doc().oplog_vv();
        host.update_context_usage(Some(0), None).unwrap();
        remote
            .doc()
            .import(
                &host
                    .doc()
                    .export(loro::ExportMode::updates(&version))
                    .unwrap(),
            )
            .unwrap();
        tx.send_replace(crate::doc_host::TranscriptSnapshot::default());
        let update = tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(update["contextUsage"]["tokens"], 0);
        assert_eq!(update["contextUsage"]["window"], 200000);
        let mut reconnect = doc_messages_stream(tx.subscribe(), remote.clone());
        assert_eq!(
            reconnect.next().await.unwrap()["contextUsage"],
            update["contextUsage"]
        );
        remote.clear_context_usage().unwrap();
        tx.send_replace(crate::doc_host::TranscriptSnapshot::default());
        assert!(stream.next().await.unwrap()["contextUsage"].is_null());
    }
}
