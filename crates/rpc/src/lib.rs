//! halterio-rpc — the typed control plane (UiRpc / ControlRpc) over WebSocket + in-memory
//! transports, plus the device-room relay transport ({s,k,to,from} frames — [`device_room`]).
//!
//! Framing: ndjson envelopes, one JSON object per WebSocket text message (or per line on
//! byte transports), matching the shape of halterio's Effect RPC without the Effect runtime:
//!
//! - client → server: `{id, method, params}` to invoke, `{id, cancel: true}` to stop a stream;
//! - server → client: `{id, ok}` / `{id, err}` for unary calls,
//!   `{id, item}`* then `{id, done: true}` (or `{id, err}`) for streams.
//!
//! The server dispatches into an [`RpcService`]; the [`RpcClient`] offers `call` and
//! `subscribe`. Both ends run over any pair of string channels, so the in-memory transport
//! ([`memory_client`]) exercises the exact same code path as the WebSocket one.

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};

// Halterio: who made a call (the app, an agent, another device).
pub mod agent_scope;
mod caller;
mod client;
pub mod device_room;
pub mod ipc_auth;
pub mod private_fs;
mod server;
mod ws;

pub use client::{RpcClient, RpcSubscription, connect_ipc, connect_ws};
pub use device_room::{
    BOT_TASKS_KIND, BotTasksHandler, DeviceFrameHeader, DeviceLink, DlDialer, DlFrames, DlHandler, DlSession, HostRelay,
    HostRelayConfig, LinkCache, LinkCacheConfig, NudgeHandler, PeerLiveness, PeerLivenessProbe,
    StaticToken, TokenError, TokenSource, decode_device_frame, device_room_ws_url,
    encode_device_frame, is_liveness_probe,
};
pub use caller::{Caller, Origin, as_caller, caller, narrowed_to, with_caller};
pub use server::{serve_connection, serve_connection_as, serve_ws_listener, serve_ws_listener_scoped};

/// RPC method names — single source of truth for both ends.
/// Full surface: docs/research/feature-inventory.md §2.
pub mod methods {
    mod all;
    pub use all::ALL;

    pub const VOICE_CAPABILITIES_V2: &str = "VoiceCapabilitiesV2";
    pub const PREPARE_VOICE_V2: &str = "PrepareVoiceV2";
    pub const OWN_VOICE_V2: &str = "OwnVoiceV2";
    pub const NEGOTIATE_VOICE_V2: &str = "NegotiateVoiceV2";
    pub const CONFIRM_VOICE_MEDIA_V2: &str = "ConfirmVoiceMediaV2";
    pub const REPORT_VOICE_MEDIA_V2: &str = "ReportVoiceMediaV2";
    pub const STOP_VOICE_V2: &str = "StopVoiceV2";
    pub const CANCEL_VOICE_ATTEMPT_V2: &str = "CancelVoiceAttemptV2";
    pub const WATCH_PREVIEWS: &str = "WatchPreviews";
    // Pages a paired computer runs, opened on this one (engine
    // `preview_links`). Only over Direct Link.
    /// `{}` → stream of `{services: PreviewService[]}`: the dev servers the
    /// answering computer discovered in its own projects.
    pub const WATCH_HOST_PREVIEWS: &str = "WatchHostPreviews";
    /// `{tunnelId}` → stream of `{data}` (base64 preview frames; the first is
    /// empty and says the tunnel is open). Closing the stream closes it.
    pub const OPEN_PREVIEW_TUNNEL: &str = "OpenPreviewTunnel";
    /// `{tunnelId, data}` → `{ok}`: frames the other way.
    pub const SEND_PREVIEW_TUNNEL: &str = "SendPreviewTunnel";
    /// `{deviceId}` → one `{port, username, password}`: the HTTP proxy on
    /// this computer's loopback through which a browser sees that paired
    /// computer's `localhost` as its own. It is open for as long as a stream
    /// is. The app only.
    pub const OPEN_COMPUTER_PROXY: &str = "OpenComputerProxy";
    pub const LIST_HARNESSES: &str = "ListHarnesses";
    pub const CANCEL_INSTALL: &str = "CancelInstall";
    pub const INSTALL_HARNESS: &str = "InstallHarness";
    /// Flip a harness's enablement on the target device (Settings → Providers);
    /// replies with the device's fresh `ListHarnesses` catalog.
    pub const GET_TITLE_SETTINGS: &str = "GetTitleSettings";
    pub const SET_TITLE_SETTINGS: &str = "SetTitleSettings";
    /// Write `chatId` a new title with the title model, replacing the one it
    /// has (`{title, previous}`). Sent to the chat's host, where its doc is.
    pub const REGENERATE_CHAT_TITLE: &str = "RegenerateChatTitle";
    /// Whether agents' commits on this device credit Halterio
    /// (`{enabled, cloud}`; set with `{enabled}`).
    pub const GET_COMMIT_CREDIT: &str = "GetCommitCredit";
    pub const SET_COMMIT_CREDIT: &str = "SetCommitCredit";
    /// The shell new terminals run on a Windows device (`{shell, supported,
    /// options}`; set with `{shell: commandPrompt|powerShell|wsl}`).
    pub const GET_TERMINAL_SHELL: &str = "GetTerminalShell";
    pub const SET_TERMINAL_SHELL: &str = "SetTerminalShell";
    /// IM2: this computer's keep-awake setting (`halterio_engine::keep_awake`).
    pub const GET_KEEP_AWAKE: &str = "GetKeepAwake";
    pub const SET_KEEP_AWAKE: &str = "SetKeepAwake";
    /// IM38: this computer's notification hook (`halterio_engine::notify_hook`):
    /// `{command, url, supported}`; set with `{command, url}`; `TestNotifyHook`
    /// runs the saved one. Local only: never relayed, forwarded or paired.
    pub const GET_NOTIFY_HOOK: &str = "GetNotifyHook";
    pub const SET_NOTIFY_HOOK: &str = "SetNotifyHook";
    pub const TEST_NOTIFY_HOOK: &str = "TestNotifyHook";
    /// Phone voice mode (docs/design/mobile-app.md §4.11): whether this
    /// computer can transcribe a recording a phone sends (`{ready, model,
    /// worker, busy, message}`), and the recording itself, in chunks of
    /// 16 kHz mono PCM16 (`{uploadId, index, final, sampleRate, audio}`,
    /// `{received}` until the final chunk answers `{text}`). The audio is
    /// held in memory only, never written or synced (`halterio_engine::transcribe`).
    pub const TRANSCRIBE_STATUS: &str = "TranscribeStatus";
    pub const TRANSCRIBE_AUDIO: &str = "TranscribeAudio";
    pub const SET_HARNESS_ENABLED: &str = "SetHarnessEnabled";
    pub const LIST_MODELS: &str = "ListModels";
    pub const LIST_SKILLS: &str = "ListSkills";
    pub const LIST_COMMANDS: &str = "ListCommands";
    pub const QUEUE_COMMAND: &str = "QueueCommand";
    pub const TAKE_PROJECT_ACTION_SETUP: &str = "TakeProjectActionSetup";
    /// Peer-to-peer delivery fallback: the SENDER's engine forwards a queued
    /// command entry (client-minted id and all) straight over the device-room
    /// link when its chat2 rows can't reach the edge but the host's peer link
    /// is alive. The host claims the id in its processed ledger before
    /// executing, so the doc row arriving later dedupes to a no-op —
    /// exactly-once by construction. Params `{chatId, entry}`.
    pub const RELAY_COMMAND: &str = "RelayCommand";
    /// User-driven delivery retry for a chat with unadopted queued sends:
    /// fresh chat2 socket, host nudge, drain pass, and a new delivery escort
    /// per pending command. Params `{chatId}`; IPC-only.
    pub const RETRY_DELIVERY: &str = "RetryDelivery";
    pub const FORK_SIDE_CHAT: &str = "ForkSideChat";
    /// Plan Q12: fork from any user message (`chat_fork::ForkChatAtRequest`).
    pub const FORK_CHAT_AT: &str = "ForkChatAt";
    /// Plan Q12: edit and resend (`chat_fork::EditChatMessageRequest`).
    pub const EDIT_CHAT_MESSAGE: &str = "EditChatMessage";
    // Hand a session off to another computer (`halterio_proto::chat_handoff`).
    /// On the session's computer: stop it, send it and settle it.
    pub const HAND_OFF_CHAT: &str = "HandOffChat";
    /// On the other computer: check that it can take the session.
    pub const PREPARE_CHAT_HANDOFF: &str = "PrepareChatHandoff";
    /// One piece of the conversation or of the checkout's state.
    pub const PUT_CHAT_HANDOFF_CHUNK: &str = "PutChatHandoffChunk";
    /// Make the session from the pieces, and go on working in it.
    pub const RECEIVE_CHAT_HANDOFF: &str = "ReceiveChatHandoff";
    pub const START_HANDED_OFF_CHAT: &str = "StartHandedOffChat";
    /// DAN-118: run a chat's message that was refused for its access level
    /// again at another level, `{chatId, sandbox}`. The person's pick on the
    /// error card; not an agent method.
    pub const RERUN_AT_LEVEL: &str = "RerunAtLevel";
    /// `{chatId, targetDeviceId?, openingTail?, knownParts?}`. A part kind
    /// older desktops can't decode (`hiveProposal`) is sent only to a watcher
    /// that names it in `knownParts`; the others get an empty text part.
    pub const WATCH_DOC_MESSAGES: &str = "WatchDocMessages";
    /// Explicit user navigation, `{chatId}`. Prioritizes this device's sync
    /// connection; automatic subscriptions and retries must not call it.
    pub const FOCUS_CHAT: &str = "FocusChat";
    /// `{viewportId, focused}`: an app window gained or lost focus (desktop
    /// banners hold back while one is focused). Focused viewports repeat it;
    /// a report goes stale after 45 s.
    pub const SET_VIEWPORT_FOCUS: &str = "SetViewportFocus";
    /// Messages typed while the agent was busy, held on the chat doc so every
    /// device sees the same queue. `{ chatId }` → `{ items: QueuedMessage[] }`.
    pub const WATCH_QUEUE: &str = "WatchQueue";
    /// Append to the queue. `{ chatId, text, attachments?, holdForTurnEnd?, sendAt? }`
    /// → `{ id }`. `sendAt` (epoch ms, Send later) holds it until then.
    pub const QUEUE_MESSAGE: &str = "QueueMessage";
    /// Send later: change when a queued message goes, or clear its time.
    /// `{ chatId, id, sendAt: number | null }` → `{ changed }`.
    pub const SET_QUEUED_MESSAGE_TIME: &str = "SetQueuedMessageTime";
    /// Retype a queued message; empty text deletes it.
    /// `{ chatId, id, text }` → `{ changed }`.
    pub const UPDATE_QUEUED_MESSAGE: &str = "UpdateQueuedMessage";
    /// Acquire a host-authoritative edit lease for one queued row.
    pub const BEGIN_QUEUED_MESSAGE_EDIT: &str = "BeginQueuedMessageEdit";
    /// Renew an acquired queue edit lease.
    pub const RENEW_QUEUED_MESSAGE_EDIT: &str = "RenewQueuedMessageEdit";
    /// Commit, cancel, discard, or explicitly release an acquired edit.
    pub const FINISH_QUEUED_MESSAGE_EDIT: &str = "FinishQueuedMessageEdit";
    /// Reorder. `{ chatId, id, toIndex }` → `{ changed }`.
    pub const MOVE_QUEUED_MESSAGE: &str = "MoveQueuedMessage";
    pub const REMOVE_QUEUED_MESSAGE: &str = "RemoveQueuedMessage";
    /// Interrupt whatever is running and send this one. `{ chatId, id }` → `{ sent }`.
    pub const SEND_QUEUED_MESSAGE_NOW: &str = "SendQueuedMessageNow";
    /// Steer this row into the live turn without interrupting it.
    /// `{ chatId, id }` → `{ sent }`.
    pub const STEER_QUEUED_MESSAGE_NOW: &str = "SteerQueuedMessageNow";
    /// Nudge every open room client to verify liveness NOW (window focus,
    /// app foregrounded). No params; IPC-only. Each room ignores the hint
    /// unless it has been broadcast-quiet ≥30s, so this is cheap to spam.
    pub const PROBE_SYNC: &str = "ProbeSync";
    /// Live sync introspection (`halterio sync` / debug surfaces): per-room
    /// connection state, last pushed-frame/ack ages, rejoin/probe/resync
    /// counters for the workspace room and every open chat doc. No params;
    /// IPC-only.
    pub const SYNC_STATUS: &str = "SyncStatus";
    /// Pushed edge-connectivity posture (`halterio_proto::Connectivity`):
    /// current value first, then every change — the connection pill /
    /// composer-honesty / queued-badge feed. No params; IPC-only.
    pub const WATCH_CONNECTIVITY: &str = "WatchConnectivity";
    /// In-flight queued-attachment transfers (`halterio_proto::TransferProgress`
    /// list): current set first, then a fresh snapshot per landed chunk —
    /// the sending thumbnail's percent-ring feed. No params; IPC-only.
    pub const WATCH_TRANSFERS: &str = "WatchTransfers";
    pub const WATCH_CHATS: &str = "WatchChats";
    pub const WATCH_SIDEBAR_PREFERENCES: &str = "WatchSidebarPreferences";
    /// Mesh switches (docs/design/mesh.md, M3) → `{agents, refusing: [deviceId]}`.
    pub const GET_MESH_SETTINGS: &str = "GetMeshSettings";
    /// Stream of `GetMeshSettings` replies.
    pub const WATCH_MESH_SETTINGS: &str = "WatchMeshSettings";
    pub const WATCH_DEVICES: &str = "WatchDevices";
    pub const WATCH_SESSIONS: &str = "WatchSessions";
    /// Act on a turn waiting on a plan limit, at the chat's host (Q8):
    /// `{chatId, action: cancel|resumeNow}` → `{applied}`. The wait itself
    /// rides `WatchSessions`, on `lastTurnOutcome.limit`.
    pub const LIMIT_RESUME: &str = "LimitResume";
    /// IM20: Cancel or Retry now on a session's retry after a provider error.
    pub const TURN_RETRY: &str = "TurnRetry";
    /// Stop ONE of the agent's own subagents (Claude Code, Codex), at the
    /// chat's host: `{chatId, docId}` (the subagent's transcript doc) →
    /// `{stopped}`. The parent turn and the other subagents run on.
    pub const STOP_SUBAGENT: &str = "StopSubagent";
    /// A session's persistent goal (IM3, docs/design/goals.md), at the chat's
    /// host: `{chatId, action: {kind: set|pause|resume|achieve|clear|report,
    /// …}}` → `{goal}`. Goals ride `WatchSidebarPreferences`.
    pub const GOAL: &str = "Goal";
    /// Side chats reporting back (Phase 7, O3), on the parent's engine:
    /// `{op: "seen", chatId, finishedAt?, rejected?}` (the completed outcome's
    /// time, in epoch millis, or the id of a Run the host rejected) after a
    /// wait showed the parent the child's state, or `{op: "report", chatId, report}` for
    /// `create_chat { report }` → `{ok}`.
    pub const PARENT_WAKE: &str = "ParentWake";
    /// A bug in the Hive asks another bug (H22, `ask_bug`): `{chatId, bug,
    /// message, agentOrigin?}` → `{bug, chatId}` of the bug asked, `bug` in
    /// the params being its name or its session's id. On the asker's engine,
    /// never forwarded: it sends the message, and the answer comes back to
    /// `chatId` as a report. An agent's token may only name its own session.
    pub const ASK_HIVE_BUG: &str = "AskHiveBug";
    /// How the host resolved a queued command, read from this device's copy
    /// of the chat doc: `{chatId, commandId}` → `{status: pending | applied |
    /// rejected | expired | superseded | cancelled | null (not here yet),
    /// resolution}`. The MCP server's waits poll it, so a Run the host
    /// rejected before its turn started (a worktree it couldn't make) settles
    /// the wait instead of running out its timeout.
    pub const GET_COMMAND_STATUS: &str = "GetCommandStatus";
    /// This device's delegation limits (Phase 7, O7), from its
    /// `ui-settings.json`: `{}` → `{maxDepth, maxLiveChildren}`. The MCP
    /// server reads them before `create_chat`; the engine enforces the depth
    /// on `createChat` either way.
    pub const GET_ORCHESTRATION_SETTINGS: &str = "GetOrchestrationSettings";
    /// A side chat's `report_result` (Phase 7, O5), on the chat's host:
    /// `{chatId, status: done|blocked|failed, summary, artifacts?: {branch?,
    /// files?, prUrl?, notes?}}` → `{entryId, parentChatId}`. Appends a
    /// `result` part to the chat's doc; refused for chats without a parent.
    pub const REPORT_SIDE_CHAT_RESULT: &str = "ReportSideChatResult";
    /// What a chat's agent waits on (docs/design/waiting.md), on the chat's
    /// host: `{chatId, on, needsYou?, link?}` starts a wait, `{chatId,
    /// ended: true}` ends the one that is on → `{entryId, waiting}`. Appends
    /// a `waiting` part to the chat's doc; clients read it from there.
    pub const SET_CHAT_WAITING: &str = "SetChatWaiting";
    /// An agent asks the person in a dialog (docs/design/agent-dialogs.md),
    /// on its chat's host, from its own MCP server: `{chatId, dialog,
    /// images?: [{name, data}]}` (base64), where each picture's `path` in
    /// the dialog is an index into `images` → `{dialogId}`. Appends a
    /// `dialog` part to the chat's doc and lists it on the session's row.
    pub const OPEN_DIALOG: &str = "OpenDialog";
    /// The agent takes back a dialog it opened, or all of them: `{chatId,
    /// dialogId?}` → `{closed}`.
    pub const CLOSE_DIALOG: &str = "CloseDialog";
    /// The person answers or skips a dialog, on the chat's host: `{chatId,
    /// dialogId, response | skip: true}`. The answer becomes their next
    /// message. Refused once it ended, and from an agent.
    pub const RESOLVE_DIALOG: &str = "ResolveDialog";
    /// A bug proposes another bug (docs/design/hive.md §7), on the bug's
    /// host, from its own MCP server: `{chatId, name, purpose?, species?,
    /// spaceIds?, githubRepos?}` → `{entryId}`. Appends a `hiveProposal`
    /// part to the bug's doc, a card that opens the New bug dialog; nothing
    /// is made. Refused (a sentence) for a chat that isn't a bug here, a
    /// name a bug already has, or a fourth proposal the person hasn't
    /// answered.
    pub const PROPOSE_HIVE_BUG: &str = "ProposeHiveBug";
    /// A chat's checkout (Phase 7, O6), on the chat's host: `{chatId}` →
    /// `{kind: project|worktree, path, branch, base?: {ref, sha}, ahead?,
    /// unmerged?, dirty, diffStat: {files, insertions, deletions}}`.
    pub const GET_CHAT_CHECKOUT: &str = "GetChatCheckout";
    /// A bug's home (docs/design/hive.md §5), on the bug's host: `{chatId}` →
    /// `{home, files: [{name, bytes, modifiedMs, preview}]}`; with `file`,
    /// that one whole → `{name, content}`.
    pub const HIVE_FILES: &str = "HiveFiles";
    /// A bug's `RULES.md` or `CREW.md` edited by hand, on the bug's host:
    /// `{chatId, file, content, base}` → the file's listing entry
    /// `{name, bytes, modifiedMs, preview}`. Refused when the file no longer
    /// reads `base` (the text the edit started from).
    pub const WRITE_HIVE_FILE: &str = "WriteHiveFile";
    /// A bug's outcome (H20, docs/design/hive.md §10), on the bug's host:
    /// `{chatId, action: {kind: get|propose|suggestGoal|setGoal|addTurns|
    /// measureNow|end, …}}` (`halterio_proto::hive::OutcomeAction`) →
    /// `{outcome}`, null for none. Outcomes ride `WatchSidebarPreferences`.
    pub const HIVE_OUTCOME: &str = "HiveOutcome";
    /// The person approves the command that measures a bug's outcome, on the
    /// bug's host: `{chatId, id, command, every?, timeoutSecs?}`
    /// (`halterio_proto::hive::ApproveOutcome`) → `{outcome}`. The host runs
    /// exactly this `command` from then on. Never an agent's to call.
    pub const APPROVE_HIVE_OUTCOME: &str = "ApproveHiveOutcome";
    /// Remove a chat's own worktree (O6), on the chat's host: `{chatId,
    /// force?}` → `{path, branch, branchDeleted, checkout}`. Refused for the
    /// project checkout, and without `force` while the worktree has
    /// uncommitted changes, commits on no other branch, or other chats in it.
    pub const REMOVE_CHAT_WORKTREE: &str = "RemoveChatWorktree";
    /// Settings → Storage (IM25), on the computer measured: `{}` →
    /// `halterio_proto::storage::StorageUsage`. Measured on demand.
    pub const GET_STORAGE_USAGE: &str = "GetStorageUsage";
    /// Remove what `GetStorageUsage` offered: `CleanupRequest` →
    /// `CleanupResult`. Each worktree is re-checked with
    /// `RemoveChatWorktree`'s guards, never forced.
    pub const CLEAN_UP_STORAGE: &str = "CleanUpStorage";
    /// Spaces registry (device+folder pairs) from the workspace doc.
    pub const WATCH_SPACES: &str = "WatchSpaces";
    /// Entity mutations against the workspace doc (feature-inventory §2 DataRpc).
    /// Params are tagged `{op: createChat|createSpace|renameSpace|deleteSpace|
    /// renameChat|setChatArchived|deleteChat|trashChat|restoreChat|purgeChat|renameDevice|removeDevice|markChatSeen|setChatSnooze|setChatNotifyLevel|
    /// setHiveBug|removeHiveBug|setHivePullRequestNews|setHivePaused|setHivePurpose|snoozeHiveNeed|saveHiveTemplate|removeHiveTemplate|adoptIntoCrew|releaseFromCrew|
    /// setSettleOnMerge|setChatSettleOnMerge|setSettleIdleDays|setAutoFixCi|
    /// setChatAutoFixCi|setLimitResume|
    /// setChatLimitResume|linkChatPullRequest|unlinkChatPullRequest|setChatContinuedTo|setMesh, …}`.
    /// A call an agent makes through the MCP server carries
    /// `agentOrigin: {deviceId?, chatId?}`; the engine refuses one that would
    /// start work on another device when the Mesh switches say so.
    pub const MUTATE: &str = "Mutate";
    /// This engine's identity → `{deviceId}` (IPC-only; never relay-forwarded —
    /// the answer is about whichever engine you are directly connected to).
    pub const LOCAL_DEVICE: &str = "LocalDevice";
    /// This engine runtime's fixed device and workspace identity.
    pub const ENGINE_INFO: &str = "EngineInfo";
    /// Readiness barrier for the engine runtime. The call completes once stores
    /// and journals are assembled, or fails with the assembly error.
    pub const ENGINE_READY: &str = "EngineReady";
    /// Ask a headless IPC owner to drain its runtime and exit successfully.
    /// Headed IPC owners do not implement this method: closing another app's
    /// engine behind its windows would leave that process unusable.
    pub const STOP_ENGINE: &str = "StopEngine";
    /// IPC-only, the app's background engine: resolves `{"quit":true}` once
    /// "Quit Halterio" is chosen from the engine's menu bar / tray icon, just
    /// before the engine stops, so the app quits too instead of starting it
    /// again. Engines without the icon answer unknown-method.
    pub const WAIT_ENGINE_QUIT: &str = "WaitEngineQuit";
    /// Headless IPC only: stop starting work ahead of a Cloud sleep (the
    /// edge runs `halterio quiesce` before stopping the machine). Replies
    /// `{"quiesced":true}` or `{"quiesced":false,"busy":"<why>"}`.
    pub const QUIESCE_FOR_SLEEP: &str = "QuiesceForSleep";
    /// Headless IPC only, read-only: is the engine busy, and since when has
    /// it been idle (no turn, no waiting message, no terminal activity)? The
    /// edge's Cloud computer idle check (`halterio idle --json`). Replies
    /// `{"busy":true,"why":…}` or `{"busy":false,"idleSinceMs":…}`.
    pub const IDLE_STATUS: &str = "IdleStatus";
    /// Headless IPC only: give this Cloud computer its vault identity, for
    /// API keys (`halterio vault-enroll`, run by the edge). `{enroll,
    /// edgeUrl}` → `{deviceId}` (the vault device, not this engine's).
    pub const CLOUD_VAULT_ENROLL: &str = "CloudVaultEnroll";
    /// IPC-only, read-only: memory and CPU counters of this engine and,
    /// with `{"children":true}`, of every process tree it started
    /// (Settings → About → Performance). Cumulative counters; the caller
    /// turns two replies into rates (`halterio_engine::process_usage`).
    pub const PROCESS_USAGE: &str = "ProcessUsage";
    /// Read-only, device-addressable: the whole computer's cores, CPU time
    /// and load, memory, free disk on the data dir and Halterio's own
    /// process-tree totals (Settings → Devices). Cumulative counters, no
    /// parameters (`halterio_engine::machine_usage`).
    pub const MACHINE_USAGE: &str = "MachineUsage";
    pub const AUTH_STATUS: &str = "AuthStatus";
    // AuthRpc mutations (feature-inventory §2 AuthRpc; IPC-only).
    pub const SIGN_IN: &str = "SignIn";
    pub const SIGN_IN_HEADLESS: &str = "SignInHeadless";
    pub const COMPLETE_SIGN_IN: &str = "CompleteSignIn";
    pub const SIGN_OUT: &str = "SignOut";
    pub const LIST_ORGS: &str = "ListOrgs";
    pub const CREATE_ORG: &str = "CreateOrg";
    pub const SELECT_ORG: &str = "SelectOrg";
    /// One-time local→synced profile import: what's importable (unary).
    pub const LOCAL_IMPORT_STATUS: &str = "LocalImportStatus";
    /// One-time local→synced profile import: run it (stream of progress items).
    /// `chatIds` picks sessions; without it, everything missing. An engine
    /// from before `chatIds` imports everything missing.
    pub const IMPORT_LOCAL_WORKSPACE: &str = "ImportLocalWorkspace";
    /// Say nothing more about Local work until there is newer (unary).
    pub const DISMISS_LOCAL_WORK: &str = "DismissLocalWork";
    /// What this boot did about unfinished work: the sessions it picked back
    /// up, or why it starts nothing (`halterio_engine::boot_hold`; unary).
    pub const BOOT_STATUS: &str = "BootStatus";
    /// Start waiting work, or note that the resumed sessions were seen.
    pub const BOOT_ACT: &str = "BootAct";
    // Repos / worktrees / folders (ControlRpc, relay-forwardable).
    pub const LIST_REPOS: &str = "ListRepos";
    pub const ADD_REPO: &str = "AddRepo";
    pub const CLONE_REPO: &str = "CloneRepo";
    pub const CREATE_REPO: &str = "CreateRepo";
    /// `{}` → `GithubCliStatus` (`halterio_proto::new_project`): whether
    /// this computer's `gh` can create a repository for New project → New
    /// project here (T17). Refused over the account relay.
    pub const GITHUB_CLI_STATUS: &str = "GithubCliStatus";
    pub const LIST_BRANCHES: &str = "ListBranches";
    pub const LIST_REFS: &str = "ListRefs";
    pub const LIST_GIT_HISTORY: &str = "ListGitHistory";
    /// Fuzzy commit-subject / SHA search over the complete public history.
    pub const SEARCH_GIT_HISTORY: &str = "SearchGitHistory";
    /// Resolve hosted profile images for a page of Git commit authors.
    pub const RESOLVE_GIT_AVATARS: &str = "ResolveGitAvatars";
    /// Update remote-tracking refs without changing HEAD, the index, or files.
    pub const FETCH_ALL: &str = "FetchAll";
    pub const SWITCH_REF: &str = "SwitchRef";
    pub const LIST_FOLDERS: &str = "ListFolders";
    pub const GET_WORKTREE_SETTINGS: &str = "GetWorktreeSettings";
    pub const SET_WORKTREE_SETTINGS: &str = "SetWorktreeSettings";
    /// The device's browse roots: home plus mounted drives/volumes.
    pub const LIST_DRIVES: &str = "ListDrives";
    /// Folders under the host's home by name (new-project picker).
    pub const SEARCH_HOME_FOLDERS: &str = "SearchHomeFolders";
    /// The new-project picker closed: drop the host's home index if unpinned.
    pub const RELEASE_HOME_FOLDER_SEARCH: &str = "ReleaseHomeFolderSearch";
    /// Fuzzy relative-path search rooted in a known chat or space checkout.
    pub const SEARCH_FILES: &str = "SearchFiles";
    // Device-local workspace filesystem operations. All are relay-forwardable;
    // WatchWorkspaceFiles is the only streaming method in this group.
    pub const LIST_WORKSPACE_DIRECTORY: &str = "ListWorkspaceDirectory";
    pub const SEARCH_WORKSPACE_FILES: &str = "SearchWorkspaceFiles";
    /// Start or keep alive a workspace's search index (fire-and-forget warm).
    pub const WARM_WORKSPACE_SEARCH: &str = "WarmWorkspaceSearch";
    /// Plain-text search over a workspace's file contents.
    pub const SEARCH_WORKSPACE_CONTENT: &str = "SearchWorkspaceContent";
    /// IM5: sessions whose saved message text matches a query, from this
    /// engine's message index (`halterio_proto::message_search`).
    pub const SEARCH_MESSAGES: &str = "SearchMessages";
    pub const READ_WORKSPACE_IMAGE: &str = "ReadWorkspaceImage";
    pub const READ_WORKSPACE_FILE: &str = "ReadWorkspaceFile";
    pub const MOVE_WORKSPACE_ENTRY: &str = "MoveWorkspaceEntry";
    pub const DELETE_WORKSPACE_ENTRY: &str = "DeleteWorkspaceEntry";
    pub const WRITE_WORKSPACE_FILE: &str = "WriteWorkspaceFile";
    pub const WATCH_WORKSPACE_FILES: &str = "WatchWorkspaceFiles";
    pub const CREATE_WORKTREE: &str = "CreateWorktree";
    pub const DELETE_WORKTREE: &str = "DeleteWorktree";
    // Project Actions are private state on the device that owns the project.
    pub const LIST_PROJECT_ACTIONS: &str = "ListProjectActions";
    pub const UPSERT_PROJECT_ACTION: &str = "UpsertProjectAction";
    pub const DELETE_PROJECT_ACTION: &str = "DeleteProjectAction";
    pub const RUN_PROJECT_ACTION: &str = "RunProjectAction";
    // Worktree environment (IM17; docs/design/worktree-environment.md):
    // variables per project and `.worktreeinclude`, on the device that owns
    // the project. Values go to the engine and never come back to a paired
    // device.
    /// `{spaceId}` → `ProjectEnvironmentSnapshot`: variable names (never
    /// values) and whether the checkout has a `.worktreeinclude`.
    pub const GET_PROJECT_ENVIRONMENT: &str = "GetProjectEnvironment";
    /// `{spaceId, set?: [{name, value}], remove?: [name]}` →
    /// `ProjectEnvironmentSnapshot`. Never through the account relay.
    pub const SET_PROJECT_VARIABLES: &str = "SetProjectVariables";
    /// `{spaceId, name}` → `{value}`. This device's own app only.
    pub const REVEAL_PROJECT_VARIABLE: &str = "RevealProjectVariable";
    /// `{spaceId}` → `ProjectEnvironmentSnapshot`: writes a
    /// `.worktreeinclude` holding `.env*` when the checkout has none.
    pub const CREATE_WORKTREE_INCLUDE: &str = "CreateWorktreeInclude";
    // Copy a project to another computer (T14, `halterio_proto::project_copy`).
    /// `{spaceId}` → `ProjectCopyPlan`, on the project's computer.
    pub const GET_PROJECT_COPY_PLAN: &str = "GetProjectCopyPlan";
    /// `{spaceId, file}` → `{contentBase64}`: one ignored file the plan
    /// lists. Never over the account relay.
    pub const READ_PROJECT_COPY_FILE: &str = "ReadProjectCopyFile";
    /// `{url, parent, branch?}` → `Repo`: clone into a new folder and check
    /// out the branch, on the target computer.
    pub const CLONE_PROJECT_COPY: &str = "CloneProjectCopy";
    /// `{repoPath, file, contentBase64}`: write one ignored file into that
    /// fresh clone. Never over the account relay.
    pub const WRITE_PROJECT_COPY_FILE: &str = "WriteProjectCopyFile";
    /// `{spaceId, sourceDeviceId?, targetDeviceId, parent, files}` →
    /// `ProjectCopyResult`: the whole copy, run by this device's engine.
    pub const COPY_PROJECT: &str = "CopyProject";
    // Continue on another computer (DAN-130,
    // `halterio_proto::chat_continuation`). Each answers its result or
    // `{refusal}`.
    /// `{chatId, toDeviceId?, toComputerId?, startOver?}` → `{chat, linked}`:
    /// the whole continuation, run by this device's engine.
    pub const CONTINUE_CHAT: &str = "ContinueChat";
    /// `{chatId, expectedCommit?, history}` → `{plan, entries?, omitted}`,
    /// on the session's computer.
    pub const PREPARE_CHAT_CONTINUATION: &str = "PrepareChatContinuation";
    /// `{originUrl, githubRepo?, subfolder?, commit}` → `{spaceId,
    /// repoPath}`: the project with that commit, cloned when it isn't there,
    /// on the target computer.
    pub const PREPARE_CONTINUATION_TARGET: &str = "PrepareContinuationTarget";
    /// `StartChatContinuationRequest` → `{chat?}`: the new session, on the
    /// target computer. The same id again answers with the same session.
    pub const START_CHAT_CONTINUATION: &str = "StartChatContinuation";
    // Terminals (ControlRpc, relay-forwardable; SubscribeTerminal streams).
    pub const OPEN_TERMINAL: &str = "OpenTerminal";
    pub const SUBSCRIBE_TERMINAL: &str = "SubscribeTerminal";
    pub const WRITE_TERMINAL: &str = "WriteTerminal";
    pub const RESIZE_TERMINAL: &str = "ResizeTerminal";
    pub const CLOSE_TERMINAL: &str = "CloseTerminal";
    // Programs an agent runs in managed terminals of its chat (DAN-113;
    // docs/design/agent-terminals.md). On the chat's host; forwardable.
    /// `{chatId, command, name?, cwd?, shell?, env?, cols?, rows?}` → `ChatProgram`.
    pub const RUN_CHAT_PROGRAM: &str = "RunChatProgram";
    /// Stream: `{chatId}` → `ChatProgramsSnapshot`, at once and on every change.
    pub const WATCH_CHAT_PROGRAMS: &str = "WatchChatPrograms";
    /// `{terminalId, chatId?, offset?, waitFor?, timeoutMs?}` → `ChatProgramOutput`.
    /// `chatId`, when given, must be the program's chat (an agent's always is).
    pub const READ_CHAT_PROGRAM_OUTPUT: &str = "ReadChatProgramOutput";
    /// `{terminalId, chatId?}` → `ChatProgram`: end it (and everything it started), keeping its output.
    pub const STOP_CHAT_PROGRAM: &str = "StopChatProgram";
    /// `{chatId, agentOrigin?}` → `{available, reason?}`: whether the chat's
    /// agent gets the `terminal_*` tools. The agent's MCP server, over IPC;
    /// not forwardable.
    pub const CHAT_PROGRAM_TOOLS: &str = "ChatProgramTools";
    /// Checkout-diff stream for the target device's chats (DataRpc,
    /// relay-forwardable — diffs are produced where the checkout lives).
    pub const WATCH_CHECKOUT_DIFFS: &str = "WatchCheckoutDiffs";
    /// `WatchCheckoutDiffs` without patches: `CheckoutDiffStat[]`, re-sent only
    /// when a count changes. Feeds the sidebar's `+adds -dels`.
    pub const WATCH_CHECKOUT_DIFF_STATS: &str = "WatchCheckoutDiffStats";
    pub const WATCH_WORKSPACE_GIT_STATUS: &str = "WatchWorkspaceGitStatus";
    /// Current pull request for one checkout, resolved on the checkout's host device.
    pub const WATCH_CHECKOUT_CHANGE_REQUEST: &str = "WatchCheckoutChangeRequest";
    /// One page of a repository's pull requests (`filter`, `after` cursor,
    /// and `state`: `open` by default, `closed` or `all`), with the total
    /// count.
    pub const LIST_CHANGE_REQUEST_PAGE: &str = "ListChangeRequestPage";
    /// Resolve a selected checkout through local Git metadata only.
    pub const GET_CHANGE_REQUEST_REPOSITORY: &str = "GetChangeRequestRepository";
    pub const GET_CHANGE_REQUEST: &str = "GetChangeRequest";
    pub const POST_CHANGE_REQUEST_COMMENT: &str = "PostChangeRequestComment";
    /// Halterio's pull request tools for an agent's run (review F2-2,
    /// `halterio_proto::run_pull_requests`): read, list and review only the
    /// pull requests the engine ties to the calling session
    /// (`agentOrigin.chatId`). Local only.
    pub const PULL_REQUEST_TOOL: &str = "PullRequestTool";
    /// Merge a pull request with one of its repository's methods, pinned to
    /// the head commit the caller saw (`gh pr merge --match-head-commit`).
    pub const MERGE_CHANGE_REQUEST: &str = "MergeChangeRequest";
    pub const GET_CHANGE_REQUEST_DIFF: &str = "GetChangeRequestDiff";
    pub const GET_CHECKOUT_DIFF: &str = "GetCheckoutDiff";
    /// Permanently restore one chat-owned checkout to its current HEAD and
    /// remove only its untracked, non-ignored paths.
    pub const DISCARD_WORKING_TREE: &str = "DiscardWorkingTree";
    /// Write a commit message for a chat's working tree with the chat's
    /// harness (Q9). Text only: the model gets the diff, never the files.
    pub const DRAFT_COMMIT_MESSAGE: &str = "DraftCommitMessage";
    /// Commit a chat's working tree, then optionally push and open a pull
    /// request (Q9, C3).
    pub const COMMIT_CHECKOUT: &str = "CommitCheckout";
    /// How a checkout's branch stands against its remote (behind / ahead),
    /// fetching first when asked: the session card's Pull and Push.
    pub const GET_CHECKOUT_UPSTREAM: &str = "GetCheckoutUpstream";
    /// Fast-forward a checkout's branch to its upstream (`git pull
    /// --ff-only`); refused while an agent works there.
    pub const PULL_CHECKOUT: &str = "PullCheckout";
    /// Sessions the agents' own CLIs keep on this device (Claude Code,
    /// Codex, opencode), newest first (Q10).
    pub const LIST_CLI_SESSIONS: &str = "ListCliSessions";
    /// Copy one CLI session into a new chat that resumes it natively (Q10).
    pub const IMPORT_CLI_SESSION: &str = "ImportCliSession";
    /// Settings → General → Commit and PR writing (per device).
    pub const GET_WRITING_SETTINGS: &str = "GetWritingSettings";
    pub const SET_WRITING_SETTINGS: &str = "SetWritingSettings";
    pub const GET_CHECKOUT_FILE_DIFF_TEXT: &str = "GetCheckoutFileDiffText";
    // Agent accounts (ControlRpc, relay-forwardable — CLI logins are per-device).
    pub const LIST_AGENT_ACCOUNTS: &str = "ListAgentAccounts";
    pub const ACTIVATE_AGENT_ACCOUNT: &str = "ActivateAgentAccount";
    pub const FORGET_AGENT_ACCOUNT: &str = "ForgetAgentAccount";
    /// `{project, harness, accountId?}`: pin a project's sessions on this
    /// device to one account of a side-by-side agent (Q11); no `accountId`
    /// unpins. Answers the accounts snapshot.
    pub const SET_PROJECT_ACCOUNT: &str = "SetProjectAccount";
    pub const START_AGENT_LOGIN: &str = "StartAgentLogin";
    /// `{loginId, requesterDeviceId, path}`: replay a sign-in's browser
    /// callback the requesting device caught on its own loopback (a phone
    /// signing a computer's agent in). Answers `{status, location?}`.
    pub const RELAY_AGENT_LOGIN_CALLBACK: &str = "RelayAgentLoginCallback";
    pub const COMPLETE_AGENT_LOGIN: &str = "CompleteAgentLogin";
    pub const POLL_AGENT_LOGIN: &str = "PollAgentLogin";
    pub const CANCEL_AGENT_LOGIN: &str = "CancelAgentLogin";
    // Uploads / attachments (ControlRpc, relay-forwardable — target the chat's host device).
    pub const UPLOAD_CHUNK: &str = "UploadChunk";
    pub const UPLOAD_COMMIT: &str = "UploadCommit";
    pub const READ_ATTACHMENT_CHUNK: &str = "ReadAttachmentChunk";
    /// Store an agent's HTML page and show it inline in that chat's live
    /// turn (`show_visual`). Local only: the calling agent runs on this device.
    pub const PUBLISH_VISUAL: &str = "PublishVisual";
    /// Store an image an agent shows and add it to that chat's live turn
    /// (`show_image`): `{chatId, name, data}` (base64) → `{id, name, mimeType,
    /// width, height}`. Local only, like `PublishVisual`.
    pub const PUBLISH_IMAGE: &str = "PublishImage";
    /// Store an agent's page and show it inline in that chat's live turn
    /// (`show_html`): `{chatId, title, html}` → `{id, title, bytes}`. Local
    /// only, like `PublishVisual`.
    pub const PUBLISH_HTML: &str = "PublishHtml";
    /// Render an agent's page without showing it (`html_preview`), through the
    /// UI on this device: `{chatId, html, width?, appearance?}` → `{mime,
    /// base64, width, height, contentHeight, console}`. Local only.
    pub const PREVIEW_HTML: &str = "PreviewHtml";
    // Computer Use (engine `computer_use`). Local only: never forwarded by
    // `targetDeviceId` and refused on the device-room relay, so only this
    // device's viewport and agents can reach its screen and input.
    /// `{}` → `ComputerUseView` without the frame.
    pub const COMPUTER_USE_STATUS: &str = "ComputerUseStatus";
    /// The user's switch: `{enabled}` → status.
    pub const SET_COMPUTER_USE_ENABLED: &str = "SetComputerUseEnabled";
    /// `{enabled}` → `ComputerUseView` without the frame. Lets agents use the
    /// clipboard and notifications; turning Computer Use off clears it.
    pub const SET_COMPUTER_USE_PERSONAL_DATA: &str = "SetComputerUsePersonalData";
    /// `{enabled}` → `ComputerUseView` without the frame. Lets agents read a
    /// clipboard marked as a password. Needs `SET_COMPUTER_USE_PERSONAL_DATA`
    /// on, and goes off with it. For the user's own UI, never for agents.
    pub const SET_COMPUTER_USE_CLIPBOARD_SECRETS: &str = "SetComputerUseClipboardSecrets";
    /// `{enabled}` → `ComputerUseView` without the frame. Agents open apps on
    /// a desktop of their own, out of sight (Windows, experimental); off
    /// closes what is open there. For the user's own UI, never for agents.
    pub const SET_COMPUTER_USE_HIDDEN_DESKTOP: &str = "SetComputerUseHiddenDesktop";
    /// Stream: the current `ComputerUseView` (latest frame included), then every change.
    pub const WATCH_COMPUTER_USE: &str = "WatchComputerUse";
    /// `{caller?}` → observation (frame, base64 PNG image, note).
    pub const COMPUTER_USE_SCREENSHOT: &str = "ComputerUseScreenshot";
    /// `{caller?, frame?, action: {action, ..}}` → observation after one action.
    pub const COMPUTER_USE_ACTION: &str = "ComputerUseAction";
    /// `{caller?}` → `{text}`: apps an agent can use in app mode (macOS).
    pub const COMPUTER_USE_APPS: &str = "ComputerUseApps";
    /// `{caller?, app}` → one app's accessibility tree and window image.
    pub const COMPUTER_USE_APP_STATE: &str = "ComputerUseAppState";
    /// `{caller?, app, action: {action, ..}}` → the app's state after one action.
    pub const COMPUTER_USE_APP_ACTION: &str = "ComputerUseAppAction";
    /// `{caller?, request: {command, ..}}` → one agent-desktop command's result,
    /// in the shape of an app state (`tree` holds it, as JSON text).
    pub const COMPUTER_USE_DESKTOP: &str = "ComputerUseDesktop";
    // Design canvas (engine `design`, docs/design/design-canvas.md).
    /// `{chatId, path}` → `{mime, base64}`: a file from the chat's checkout for
    /// the Design surface. Relay-forwardable, like the workspace file reads.
    pub const READ_DESIGN_ASSET: &str = "ReadDesignAsset";
    /// `{chatId, path, base64}` → `{path}`: write a PNG or PDF export of a
    /// design to `designs/exports/` in the chat's checkout. Relay-forwardable,
    /// like `ReadDesignAsset`.
    pub const WRITE_DESIGN_EXPORT: &str = "WriteDesignExport";
    /// `{chatId, text, expectedHash}` → `{written, hash}`: write the project
    /// canvas, `designs/canvas.json`, if it still has the content hash the
    /// caller read (`null`: it doesn't exist yet). Relay-forwardable.
    pub const WRITE_DESIGN_CANVAS: &str = "WriteDesignCanvas";
    // The design broker. Local only: the MCP server and the UI hosting the
    // Design surface both talk to this device's engine.
    /// `{chatId, path, viewport?, canvas?}` → `{}`: show a design in the chat's
    /// pane; `canvas: true` shows the project canvas (`path` optional).
    pub const DESIGN_OPEN: &str = "DesignOpen";
    /// `{chatId, path?, viewport?, fullPage?}` → `{mime, base64, width, height}`.
    pub const DESIGN_SCREENSHOT: &str = "DesignScreenshot";
    /// `{chatId, clear?}` → `{entries}`: console messages since the last load.
    pub const DESIGN_CONSOLE: &str = "DesignConsole";
    /// `{chatId}` → `{selection?}`: the element the user last picked.
    pub const DESIGN_SELECTION: &str = "DesignSelection";
    /// Stream: open/screenshot requests for the UI hosting Design surfaces.
    pub const WATCH_DESIGN_REQUESTS: &str = "WatchDesignRequests";
    /// `{requestId, ok, mime?, base64?, width?, height?, error?}` → `{}`.
    pub const DESIGN_RESPOND: &str = "DesignRespond";
    /// `{chatId, kind, ..}` → `{}`: console, error, loaded and selection reports.
    pub const DESIGN_REPORT: &str = "DesignReport";
    // Simulators (engine `simulators`): iOS Simulators and Android Emulators
    // through Expo Device Hub. Local only like Computer Use: never forwarded
    // by `targetDeviceId` and refused on the device-room relay. `agent: true`
    // marks a call from an agent's MCP tools, refused without agent access.
    /// `{}` → `SimulatorsView` after re-checking the platforms (never starts the hub).
    pub const SIMULATORS_STATUS: &str = "SimulatorsStatus";
    /// Stream: the current `SimulatorsView`, then every change.
    pub const WATCH_SIMULATORS: &str = "WatchSimulators";
    /// `{enabled?, agentAccess?, onboardingCompleted?}` → `SimulatorsView`.
    pub const CONFIGURE_SIMULATORS: &str = "ConfigureSimulators";
    /// `{agent?}` → `{simulators}`: list them, starting the hub when it is on.
    pub const REFRESH_SIMULATORS: &str = "RefreshSimulators";
    /// `{platform, id, agent?, caller?}` → `Simulator`: boot if needed and
    /// attach its stream. `id` may be a name for agents.
    pub const OPEN_SIMULATOR: &str = "OpenSimulator";
    /// `{platform, id, agent?}` → `{}`: power it off.
    pub const SHUTDOWN_SIMULATOR: &str = "ShutdownSimulator";
    /// `{platform, id, agent?}` → `{image: {data, mimeType}}`, base64 PNG.
    pub const SIMULATOR_SCREENSHOT: &str = "SimulatorScreenshot";
    // Automations (engine `automations`, docs/design/automations.md): device
    // owned, never synced. Device-addressable by `targetDeviceId`.
    /// Stream: the current `AutomationsSnapshot`, then every change.
    pub const WATCH_AUTOMATIONS: &str = "WatchAutomations";
    /// `{}` → `AutomationsSnapshot`.
    pub const LIST_AUTOMATIONS: &str = "ListAutomations";
    /// `{automation, confirmFullAccess?, knowsWebhooks?}` → `Automation` (an
    /// empty id creates). Without `knowsWebhooks` (a client from before H15)
    /// the stored webhook trigger is kept.
    pub const SAVE_AUTOMATION: &str = "SaveAutomation";
    /// `{id}` → `{}`.
    pub const DELETE_AUTOMATION: &str = "DeleteAutomation";
    /// `{id, enabled}` → `Automation`; enabling clears the Error state.
    pub const SET_AUTOMATION_ENABLED: &str = "SetAutomationEnabled";
    /// `{id, text?}` → `{runs}`: "Run now" (skips preflight).
    pub const RUN_AUTOMATION: &str = "RunAutomation";
    /// `{id?, status?, limit?}` → `{runs}`, newest first.
    pub const LIST_AUTOMATION_RUNS: &str = "ListAutomationRuns";
    /// `{runId?, read?, archived?, allRead?}` → `{}`: the inbox.
    pub const UPDATE_AUTOMATION_RUN: &str = "UpdateAutomationRun";
    /// `{runId}` → `AutomationRun`: cancel a queued run or stop a live one.
    pub const CANCEL_AUTOMATION_RUN: &str = "CancelAutomationRun";
    /// `{id}` → `{content}`.
    pub const GET_AUTOMATION_MEMORY: &str = "GetAutomationMemory";
    /// `{id?, chatId?, content}` → `{}` (an agent passes its own chat).
    pub const SET_AUTOMATION_MEMORY: &str = "SetAutomationMemory";
    /// `{automationId?, automation | patch, chatId?, note?}` → `PendingChange`:
    /// an agent's change, applied only once approved.
    pub const PROPOSE_AUTOMATION_CHANGE: &str = "ProposeAutomationChange";
    /// `{chatId, on, link?, triggers, note?, expiresInHours?}` →
    /// `{automation}`: an agent's watcher (DAN-111), started at once with
    /// no approval. It messages `chatId` once, when a trigger fires.
    pub const START_WATCHER: &str = "StartWatcher";
    /// `{changeId, approve}` → `{automation?}`.
    pub const RESOLVE_AUTOMATION_CHANGE: &str = "ResolveAutomationChange";
    /// `{automation}` → `PreflightReport`, without starting a run.
    pub const TEST_AUTOMATION_PREFLIGHT: &str = "TestAutomationPreflight";
    /// `{projectId}` → `{files}`: `.halterio/automations/*.md`.
    pub const LIST_AUTOMATION_PROMPT_FILES: &str = "ListAutomationPromptFiles";
    /// `{maxConcurrentRuns?}` → `AutomationsSnapshot`.
    pub const CONFIGURE_AUTOMATIONS: &str = "ConfigureAutomations";
    /// `{chatId, status, summary}` → `AutomationRun`: an automation run's
    /// `report_result`.
    pub const REPORT_AUTOMATION_RESULT: &str = "ReportAutomationResult";
    /// `{chatId, at}` → `AutomationRun`: a run moves its automation's next run.
    pub const RESCHEDULE_AUTOMATION: &str = "RescheduleAutomation";
    /// `{chatId}` → `{servers}`: the MCP servers (secrets included) a live
    /// automation run's Halterio MCP server starts for its agent.
    pub const GET_AUTOMATION_RUN_TOOLS: &str = "GetAutomationRunTools";
    /// `{name: "linear", apiKey}` → `{user}`: check the key and keep it for
    /// the device's Linear triggers.
    pub const CONNECT_AUTOMATION_INTEGRATION: &str = "ConnectAutomationIntegration";
    /// `{name}` → `{}`.
    pub const DISCONNECT_AUTOMATION_INTEGRATION: &str = "DisconnectAutomationIntegration";
    /// `{}` → `{teams: [{key, name}], projects: [name]}` from Linear.
    pub const LIST_LINEAR_TEAMS: &str = "ListLinearTeams";
    /// `{name}` → `{url}`: start a browser sign-in (OAuth with PKCE); the
    /// engine waits for the redirect on a loopback port. Local only.
    pub const START_AUTOMATION_INTEGRATION_LOGIN: &str = "StartAutomationIntegrationLogin";
    /// `{name, cancel?}` → `{state: pending|done|failed|idle, user?, message?}`.
    pub const POLL_AUTOMATION_INTEGRATION_LOGIN: &str = "PollAutomationIntegrationLogin";
    /// H15: `{automation | hookId, body: base64, headers: [[name, value]]}` →
    /// `WebhookCall`: an outside call, handed over on this computer
    /// (`halterio automations deliver`). Local only: never from a paired
    /// device or over the account relay.
    pub const DELIVER_AUTOMATION_WEBHOOK: &str = "DeliverAutomationWebhook";
    /// H15: `{id, action: "set", key}` or `{id, action: "remove"}` →
    /// `Automation`: the webhook's signing key, made and shown once by the
    /// caller. The reply never carries it. Never over the account relay.
    pub const SET_AUTOMATION_WEBHOOK_KEY: &str = "SetAutomationWebhookKey";
    // The Halterio bot (docs/design/halterio-bot.md §11).
    /// `{task}` (task v1, §11.2) → `DeliverVerdict`: a task from Linear or
    /// GitHub, handed over on this computer (`halterio bot deliver`, or the
    /// engine's own pending fetch). Local only: never from a paired device,
    /// an agent, or over the account relay.
    pub const DELIVER_BOT_TASK: &str = "DeliverBotTask";
    /// `{}` → `BotTaskSettingsStatus`: this computer's Tasks settings.
    pub const GET_BOT_TASK_SETTINGS: &str = "GetBotTaskSettings";
    /// `{settings}` → `BotTaskSettingsStatus`.
    pub const SET_BOT_TASK_SETTINGS: &str = "SetBotTaskSettings";
    // The bot as the signed-in account sees it (halterio-bot.md §11.5, §11.6):
    // this engine calls the edge's `/bot/*` routes with the account bearer.
    // IPC-only, like Billing: never from a paired device or the relay.
    /// `{}` → `BotAccountSettings` (`intake: false` when the edge has the
    /// bot off, or signed out).
    pub const BOT_ACCOUNT_SETTINGS: &str = "BotAccountSettings";
    /// `{target: "cloud" | <account device id>}` → `BotAccountSettings`.
    pub const BOT_SET_TARGET: &str = "BotSetTarget";
    /// `{}` → `BotTaskList`: the account's last 50 tasks.
    pub const BOT_TASKS: &str = "BotTasks";
    /// `{}` → `BotInstallLink`: Linear's consent page, to open in a browser.
    pub const BOT_LINEAR_INSTALL: &str = "BotLinearInstall";
    /// `{}` → `BotGithubLinked`: link the GitHub user of Halterio's GitHub
    /// sign-in.
    pub const BOT_LINK_GITHUB: &str = "BotLinkGithub";
    /// `{source: "linear" | "github"}` → `{removed}`.
    pub const BOT_UNLINK: &str = "BotUnlink";
    // Connectors (IM9, docs/design/connectors.md): MCP servers this computer
    // starts for every new session. Tokens are write-only.
    /// `{}` → `ConnectorsSnapshot` (tokens empty, `ready` set).
    pub const LIST_CONNECTORS: &str = "ListConnectors";
    /// `{connector}` → `ConnectorsSnapshot`; an empty token keeps the stored
    /// one. Never over the account relay.
    pub const SAVE_CONNECTOR: &str = "SaveConnector";
    /// `{name}` → `ConnectorsSnapshot`, its token deleted.
    pub const REMOVE_CONNECTOR: &str = "RemoveConnector";
    /// `{chatId}` → `{servers}`: the connectors (tokens included) a session's
    /// own Halterio MCP server starts. Local IPC only, never forwarded.
    pub const GET_SESSION_CONNECTORS: &str = "GetSessionConnectors";
    // Secret requests (docs/design/secret-requests.md). The value goes from
    // the person's card to the engine hosting the agent and nowhere else.
    /// An agent's own MCP server, for its chat: `{chatId, label, reason,
    /// placeholder?, delivery?: secretRef|file, timeoutMs?}` → `{status:
    /// saved|declined|cancelled|timedOut, secretRef? | file?, note?}`. Waits
    /// for the person. Local only, never forwarded.
    pub const REQUEST_SECRET: &str = "RequestSecret";
    /// `{chatId?}` → stream of `SecretRequestsSnapshot`: the open cards (of
    /// one chat, or all on this engine). Labels and reasons only.
    pub const WATCH_SECRET_REQUESTS: &str = "WatchSecretRequests";
    /// `{chatId, requestId, value?, decline?}` → `{}`. Forwarded to a chat's
    /// host only over an end-to-end encrypted link, never the account relay.
    pub const ANSWER_SECRET_REQUEST: &str = "AnswerSecretRequest";
    // ── Customizations (Halterio; docs/customizations.md) ──────────────────
    // What an agent adds to this computer's window. Local only: never
    // forwarded, and Direct Link refuses them all.
    /// `{}` → `{dir, customizations: CustomizationItem[]}`, by id.
    pub const LIST_CUSTOMIZATIONS: &str = "ListCustomizations";
    /// `{}` → stream of `ListCustomizations`' reply: now, then each change.
    pub const WATCH_CUSTOMIZATIONS: &str = "WatchCustomizations";
    /// `{id}` → `{id, hash, entry, source}`: the window code to run.
    pub const READ_CUSTOMIZATION: &str = "ReadCustomization";
    /// `{id, name, description?, capabilities?, commands?, hosts?}` →
    /// `{item, dir, files, guide}`: a new customization's folder, started.
    pub const NEW_CUSTOMIZATION: &str = "NewCustomization";
    /// `{id, digest, allow}` → item. Allowing is the person's alone: this
    /// device's app (full-token IPC), never an agent or another device.
    /// `digest` is the capabilities as shown; a changed one is refused.
    pub const DECIDE_CUSTOMIZATION: &str = "DecideCustomization";
    /// `{id, off, reason?}` → item. Turning one back on is the app's alone.
    pub const SET_CUSTOMIZATION_OFF: &str = "SetCustomizationOff";
    /// `{id}` → `{}`: its folder moves to `customizations/.removed/`. The
    /// app's alone.
    pub const REMOVE_CUSTOMIZATION: &str = "RemoveCustomization";
    /// `{id, method, args?, timeoutMs?}` → `{ok: true, value}` | `{ok:
    /// false, reason, message}`: its service on this device.
    pub const CALL_CUSTOMIZATION_SERVICE: &str = "CallCustomizationService";
    /// The app: `{id, hash, placements, error?, perf, logs}` → `{}`: how
    /// its window runs it, for `CustomizationStatus`.
    pub const REPORT_CUSTOMIZATION_RUNTIME: &str = "ReportCustomizationRuntime";
    /// `{id, snapshot?}` → item + `{runtime?, serviceStatus, snapshot?}`.
    pub const CUSTOMIZATION_STATUS: &str = "CustomizationStatus";
    /// The app: `{}` → stream of `{requestId, kind: "snapshot", id}`.
    pub const WATCH_CUSTOMIZATION_REQUESTS: &str = "WatchCustomizationRequests";
    /// The app: `{requestId, path?, error?}` → `{}`.
    pub const ANSWER_CUSTOMIZATION_REQUEST: &str = "AnswerCustomizationRequest";
    /// Lazy full-tool-output fetch from the R2 sidecar by doc-resident ref
    /// (chat2-sync A3). Edge-direct from any device — never relay-forwarded.
    pub const FETCH_TOOL_BLOB: &str = "FetchToolBlob";
    // Updates (ControlRpc, relay-forwardable — a device reports/applies its own
    // binary's update). Stream: current UpdateStatus, then every change.
    pub const UPDATE_STATUS: &str = "UpdateStatus";
    /// `{onlyIfIdle?}` → `{ok, version, how}`: put the target device on the
    /// newest release. Symlink-managed services install and restart (after the
    /// reply flushes); the desktop app's engine hands the install to its open
    /// app, or installs the app itself; a newer version already installed only
    /// restarts. `onlyIfIdle` refuses with `busy:` while sessions run.
    pub const APPLY_UPDATE: &str = "ApplyUpdate";
    /// The app, from its own background engine: `{}` → stream of
    /// `{requestId, kind: "install", version}`, an `ApplyUpdate` from
    /// another device for the open app to install and relaunch into.
    pub const WATCH_APP_UPDATE_REQUESTS: &str = "WatchAppUpdateRequests";
    /// The app: `{requestId, version?, error?}` → `{}`.
    pub const ANSWER_APP_UPDATE_REQUEST: &str = "AnswerAppUpdateRequest";
    /// Device-local agent CLI update lifecycle. The stream emits the complete
    /// ordered status list initially and after every transition.
    pub const WATCH_HARNESS_UPDATES: &str = "WatchHarnessUpdates";
    pub const CHECK_HARNESS_UPDATES: &str = "CheckHarnessUpdates";
    pub const APPLY_HARNESS_UPDATE: &str = "ApplyHarnessUpdate";
    pub const CANCEL_HARNESS_UPDATE: &str = "CancelHarnessUpdate";
    pub const DISMISS_HARNESS_UPDATE: &str = "DismissHarnessUpdate";
    pub const SET_HARNESS_UPDATE_POLICY: &str = "SetHarnessUpdatePolicy";
    // Cloud (docs/design/cloud-device.md). IPC-only: the engine calls the
    // edge's CloudAccount DO with the user's bearer; never routed by
    // targetDeviceId.
    /// The account: `{}` → `CloudStatus`.
    pub const CLOUD_STATUS: &str = "CloudStatus";
    /// Turn Cloud on (instant: mints the logical Cloud device; sandboxes are
    /// per session). `{}` → `CloudStatus`.
    pub const CLOUD_ENABLE: &str = "CloudEnable";
    /// Turn Cloud off: deletes every session sandbox (final usage captured
    /// first), revokes their vault enrollments, and removes the logical
    /// device. `{}` → `CloudStatus` (`Deleting`, then `Off`).
    pub const CLOUD_DELETE: &str = "CloudDelete";
    /// `{}` → `CloudSessions`.
    pub const CLOUD_SESSIONS: &str = "CloudSessions";
    /// `{chatId}` → `CloudSession`. Wake/sleep one session's sandbox; sending
    /// to a sleeping session wakes it on its own (the host nudge).
    pub const CLOUD_SESSION_WAKE: &str = "CloudSessionWake";
    pub const CLOUD_SESSION_SLEEP: &str = "CloudSessionSleep";
    /// `{chatId}` → `CloudSession` (`Deleting`). Deletes the sandbox and
    /// anything uncommitted in it; the transcript stays.
    pub const CLOUD_SESSION_DELETE: &str = "CloudSessionDelete";
    // The person's own cloud provider accounts
    // (docs/design/cloud-providers.md §6). IPC-only, and never an agent's:
    // they decide who pays for Cloud. Provider ids are strings the edge
    // names. An API key goes to the edge's vault and is never kept here.
    /// `{}` → `CloudProviders`.
    pub const CLOUD_PROVIDERS: &str = "CloudProviders";
    /// Sign in at a provider: `{provider}` → `CloudProviderFlow`. Open its
    /// `url`, then poll.
    pub const CLOUD_PROVIDER_CONNECT_START: &str = "CloudProviderConnectStart";
    /// `{flowId}` → `CloudProviderProgress`.
    pub const CLOUD_PROVIDER_CONNECT_POLL: &str = "CloudProviderConnectPoll";
    /// Connect with an API key: `{provider, key}` → `CloudProviders`.
    pub const CLOUD_PROVIDER_PUT_KEY: &str = "CloudProviderPutKey";
    /// Where new machines are made: `{use: "computers" | "sandboxes",
    /// connectionId}` → `CloudProviders`.
    pub const CLOUD_PROVIDER_DEFAULT: &str = "CloudProviderDefault";
    /// `{provider, forget?}` → `CloudProviders`. Refused while Halterio has
    /// machines in the account, unless `forget`: they then stay there,
    /// unknown to Halterio.
    pub const CLOUD_PROVIDER_DISCONNECT: &str = "CloudProviderDisconnect";
    /// How agents use Cloud: any fields of `CloudUse` but `running` and
    /// `warning` → the whole `CloudUse`. Read it from `use` in
    /// `CloudStatus`, `CloudComputers` and `CloudSandboxes`.
    pub const SET_CLOUD_USE: &str = "SetCloudUse";
    /// Cloud computers (docs/design/cloud-computer.md), IPC-only, for the
    /// signed-in user: `{}` → `CloudComputers`.
    pub const CLOUD_COMPUTERS: &str = "CloudComputers";
    /// Add one: `{machine?, provider?}` (a `MachineSize` id, a
    /// `CloudProviderInfo` id; the default of each without) →
    /// `CloudComputer` (`provisioning`).
    pub const CLOUD_COMPUTER_ADD: &str = "CloudComputerAdd";
    /// `{id}` → `CloudComputer`.
    pub const CLOUD_COMPUTER_START: &str = "CloudComputerStart";
    pub const CLOUD_COMPUTER_STOP: &str = "CloudComputerStop";
    /// Move a running one to the latest Halterio release (HC13): `{id}` →
    /// `CloudComputer` (`updating`). Its engine restarts if the release
    /// changed; this engine redials it once it reads `ready` again.
    pub const CLOUD_COMPUTER_UPDATE: &str = "CloudComputerUpdate";
    /// `{id}` → `CloudComputer` (`deleting`): deletes the machine and
    /// everything on it.
    pub const CLOUD_COMPUTER_DELETE: &str = "CloudComputerDelete";
    /// Pair this engine with a running Cloud computer (the edge opens a
    /// one-time offer on it): `{id}` → `{hostId}`.
    pub const CLOUD_COMPUTER_CONNECT: &str = "CloudComputerConnect";
    /// A page that plays a running Cloud computer's screen, for the side
    /// pane: `{id, view: "desktop" | "browser", theme?: "light" | "dark"}` →
    /// `CloudComputerScreen`. Never starts a machine. The URL in the reply
    /// carries a short-lived secret.
    pub const CLOUD_COMPUTER_SCREEN: &str = "CloudComputerScreen";
    /// Open an address in the browser that `view: "browser"` streams:
    /// `{id, url}` → `{ok}`. The stream takes no paste, so this is how a link
    /// gets there. The address is opened on the computer, so `localhost` is
    /// the computer's own.
    pub const CLOUD_COMPUTER_OPEN_LINK: &str = "CloudComputerOpenLink";
    /// Where a "Cloud" chat runs (HC11, docs/design/cloud-computer.md §2):
    /// one of the user's Cloud computers, never a new machine. `{deviceId?,
    /// harness?, wake?}` → `CloudComputerTarget`: the named computer (device
    /// id or name), else the least busy one, woken unless `wake: false`.
    pub const RESOLVE_CLOUD_COMPUTER: &str = "ResolveCloudComputer";
    // Credential vault (IPC-only; the edge forwards to the vault Worker).
    /// `{}` → `VaultStatus`.
    pub const VAULT_STATUS: &str = "VaultStatus";
    /// `{provider: "anthropic-key"|"openai-key", key, authorizedDevices}` →
    /// `VaultStatus`.
    pub const VAULT_PUT_API_KEY: &str = "VaultPutApiKey";
    /// `{provider, authorizedDevices}` → `VaultStatus`.
    pub const VAULT_AUTHORIZE: &str = "VaultAuthorize";
    /// `{provider}` → `VaultStatus`.
    pub const VAULT_DISCONNECT: &str = "VaultDisconnect";
    /// `{deviceId}` → `VaultStatus`.
    pub const VAULT_REVOKE_DEVICE: &str = "VaultRevokeDevice";
    /// `{authorizedDevices}` → `GithubDeviceFlow`.
    pub const GITHUB_CONNECT_START: &str = "GithubConnectStart";
    /// `{flowId}` → `GithubConnectProgress`.
    pub const GITHUB_CONNECT_POLL: &str = "GithubConnectPoll";
    /// Repositories the account's vault-held GitHub connection can see,
    /// newest push first: `{query?}` → `{repos: GithubRepo[]}`. Answered via
    /// the edge (the vault calls GitHub; the token never leaves it), so any
    /// signed-in device can list them; a Cloud session device answers with
    /// its own grant. Fails with a `github_not_connected:`-prefixed message
    /// when GitHub isn't connected.
    pub const LIST_GITHUB_REPOS: &str = "ListGithubRepos";
    /// `{repo, defaultBranch?}` → `RepoRef[]`: the branches a Cloud session
    /// of `repo` (`owner/name`) can start from, through the user's GitHub
    /// connection (the vault calls GitHub), the default first.
    pub const LIST_CLOUD_BRANCHES: &str = "ListCloudBranches";

    // Direct Link host (docs/design/remote-control.md §5.2). All local only:
    // never forwarded, refused over the relay and over Direct Link itself.
    /// → `{enabled, bind, port, listening, addresses[], fingerprint, error?}`.
    pub const REMOTE_STATUS: &str = "RemoteStatus";
    /// `{enabled, bind?, port?, confirmAll?}` → the new `RemoteStatus`.
    /// `bind: "all"` needs `confirmAll: true`.
    pub const SET_REMOTE_ACCESS: &str = "SetRemoteAccess";
    /// `{allow}` → the new `RemoteStatus`: "Allow older Halterio apps", whether
    /// unsigned command and queue rows run here
    /// (docs/design/one-connection-model.md §5.2, §8 P4/P6).
    pub const SET_ALLOW_OLDER_APPS: &str = "SetAllowOlderApps";
    /// → `{uri, code, expiresAt}`. Needs the listener running.
    pub const BEGIN_PAIRING: &str = "BeginPairing";
    pub const CANCEL_PAIRING: &str = "CancelPairing";
    /// Stream of `{pending: PendingPairing | null, hostFingerprint}`.
    pub const WATCH_PAIRING_REQUESTS: &str = "WatchPairingRequests";
    /// `{requestId, scopes}` → `{device}`.
    pub const APPROVE_PAIRING: &str = "ApprovePairing";
    /// `{requestId}`.
    pub const REJECT_PAIRING: &str = "RejectPairing";
    /// → `{devices: [PairedDevice & {fingerprint, connections}]}`, revoked
    /// ones included.
    pub const LIST_PAIRED_DEVICES: &str = "ListPairedDevices";
    /// `{deviceId, name?, scopes?}` → `{device}`.
    pub const UPDATE_PAIRED_DEVICE: &str = "UpdatePairedDevice";
    /// `{deviceId}`: deny its calls and close its connections.
    pub const REVOKE_PAIRED_DEVICE: &str = "RevokePairedDevice";
    /// Stream of `{devices: [{deviceId, name, platform, connections, lastSeenAt?}]}`.
    pub const WATCH_REMOTE_PRESENCE: &str = "WatchRemotePresence";
    /// `{deviceId?}` → `{entries}`, newest first.
    pub const LIST_REMOTE_AUDIT: &str = "ListRemoteAudit";
    /// Account lock (docs/design/one-connection-model.md §6, P5). Local only.
    /// → `{available, enabled, generation, approved, deviceId, joinCode?,
    /// hasRecoveryCode, pending: [{deviceId, name, kind, platform, joinCode,
    /// addedAt?}], refused?, devices}`.
    pub const ACCOUNT_LOCK_STATUS: &str = "AccountLockStatus";
    /// Stream of what `AccountLockStatus` answers, on every change.
    pub const WATCH_ACCOUNT_LOCK: &str = "WatchAccountLock";
    /// `{action: "approve"|"deny", deviceId}`, `{action: "enable"|"disable"|
    /// "reset"|"newRecoveryCode"}` or `{action: "recover", code}` →
    /// `{status, recoveryCode?}` (a new recovery code, shown once).
    pub const CHANGE_ACCOUNT_LOCK: &str = "ChangeAccountLock";

    // Direct Link controller (design §3 `remote_peers.rs`, RC3): the hosts
    // this device paired with. Local only, like the host methods above.
    /// `{link}` (a `halterio://pair?…` link) or `{code, address}` → stream of
    /// `{event: "waiting", fingerprint, address}` once the host has the
    /// request, then `{event: "paired", host}`. Dropping it cancels.
    pub const ADD_REMOTE_HOST: &str = "AddRemoteHost";
    /// → `{hosts: [RemoteHostView]}`.
    pub const LIST_REMOTE_HOSTS: &str = "ListRemoteHosts";
    /// Stream of `{hosts: [RemoteHostView]}`.
    pub const WATCH_REMOTE_HOSTS: &str = "WatchRemoteHosts";
    /// `{hostId}`: disconnect and forget the host.
    pub const REMOVE_REMOTE_HOST: &str = "RemoveRemoteHost";
    /// → `{hosts: [{id, name, fingerprint, addresses, paired}]}`: hosts
    /// advertised on the local network (mDNS, RC3b), as last seen.
    pub const LIST_NEARBY_HOSTS: &str = "ListNearbyHosts";
    /// Stream of `{hosts}` as in `ListNearbyHosts`. Browsing runs while one
    /// is open, so the first items can take a moment.
    pub const WATCH_NEARBY_HOSTS: &str = "WatchNearbyHosts";

    // WSL on Windows (docs/design/wsl.md). Local only.
    /// → `{available, distros: [WslDistroView], error?}`, where a view is
    /// `{name, isDefault, state, version, hidden, enabled, status, hostId?,
    /// error?}` and `status` is `off`, `installing`, `starting`, `pairing`,
    /// `connected` or `error`. `available` is false off Windows and without
    /// `wsl.exe`. Docker's and Rancher's own distros are left out.
    pub const LIST_WSL_DISTROS: &str = "ListWslDistros";
    /// Stream of what `ListWslDistros` answers, on every change.
    pub const WATCH_WSL_DISTROS: &str = "WatchWslDistros";
    /// `{name, enabled}` → what `ListWslDistros` answers. Turning a distro on
    /// installs, starts and pairs its engine in the background; off forgets
    /// its paired host and stops its engine.
    pub const SET_WSL_DISTRO_ENABLED: &str = "SetWslDistroEnabled";

    // IM37: Settings → Skills (`halterio_engine::skills_manager`). Skills in
    // the device's `~/.agents/skills`, which every agent reads.
    /// → `SkillsSnapshot`: every global skill, the agents that see it, where
    /// it lives and whether Halterio installed it.
    pub const LIST_GLOBAL_SKILLS: &str = "ListGlobalSkills";
    /// `{source}` → `SkillPreview`: fetches a folder or Git URL into a
    /// scratch folder and answers its `SKILL.md`; nothing is installed.
    pub const PREVIEW_SKILL: &str = "PreviewSkill";
    /// `{source, expectedCommit?}` → `SkillsSnapshot`.
    pub const INSTALL_SKILL: &str = "InstallSkill";
    /// `{name, expectedCommit?}` → `SkillsSnapshot`: fetches the recorded
    /// source again and replaces a skill this page installed.
    pub const UPDATE_SKILL: &str = "UpdateSkill";
    /// `{name}` → `SkillsSnapshot`: only a skill this page installed.
    pub const REMOVE_SKILL: &str = "RemoveSkill";

    // Cloud sandboxes (docs/design/cloud-sandboxes.md, "For the apps" has
    // every params and result shape).
    //
    // On the session's host. The agent's MCP server, over IPC:
    /// `{chatId}` → `{available, reason?}`: whether the session's agent gets
    /// the sandbox tools.
    pub const CLOUD_SANDBOX_TOOLS: &str = "CloudSandboxTools";
    /// `{chatId, command, cwd?, timeoutSecs?, background?, needs?, env?}` →
    /// `SandboxRunResult`. Blocks until a blocking run ends.
    pub const CLOUD_SANDBOX_RUN: &str = "CloudSandboxRun";
    /// `{chatId, port}` → `{port, url}`: a public URL for a port.
    pub const CLOUD_SANDBOX_EXPOSE: &str = "CloudSandboxExpose";
    // On the session's host, forwardable from any controller:
    /// `{chatId}` → `{sandbox: SessionSandbox | null, runs: SandboxRun[]}`.
    pub const CLOUD_SANDBOX_RUNS: &str = "CloudSandboxRuns";
    /// `{chatId, runId, offset?, limit?}` → `{data, offset, nextOffset,
    /// total, done, exitCode?}`: a run's output by byte offset.
    pub const CLOUD_SANDBOX_OUTPUT: &str = "CloudSandboxOutput";
    /// Stream: `{chatId, runId, offset?}` → `{event: "output", data, offset}`
    /// … then `{event: "end", run: SandboxRun}`.
    pub const WATCH_CLOUD_SANDBOX_RUN: &str = "WatchCloudSandboxRun";
    /// `{chatId, runId}` → `SandboxRun`.
    pub const CLOUD_SANDBOX_STOP_RUN: &str = "CloudSandboxStopRun";
    /// `{chatId, action: "apply" | "drop"}` → `{applied, files}`.
    pub const CLOUD_SANDBOX_PATCH: &str = "CloudSandboxPatch";
    /// `{chatId, delete?}` → `{sandbox: SessionSandbox | null}`: stop it now
    /// (it wakes on the next run), or delete it.
    pub const CLOUD_SANDBOX_RELEASE: &str = "CloudSandboxRelease";
    /// `{}` → `CloudSandboxSettings`.
    pub const GET_CLOUD_SANDBOX_SETTINGS: &str = "GetCloudSandboxSettings";
    /// `{enabled?, localSessions?}` → `CloudSandboxSettings`.
    pub const SET_CLOUD_SANDBOX_SETTINGS: &str = "SetCloudSandboxSettings";
    // The account's sandboxes, IPC-only, through the edge, for the
    // signed-in user (like `CloudComputers`):
    /// `{}` → `CloudSandboxList`.
    pub const CLOUD_SANDBOXES: &str = "CloudSandboxes";
    /// `{id}` → `SandboxView`.
    pub const CLOUD_SANDBOX_START: &str = "CloudSandboxStart";
    pub const CLOUD_SANDBOX_STOP: &str = "CloudSandboxStop";
    /// `{id}` → `{}`.
    pub const CLOUD_SANDBOX_DELETE: &str = "CloudSandboxDelete";
    /// `{id, view, theme?}` → `CloudComputerScreen`.
    pub const CLOUD_SANDBOX_SCREEN: &str = "CloudSandboxScreen";
    // On the sandbox's own engine, called by the host that paired with it
    // (scope `terminal`). Every one takes `session`, the host's chat id.
    /// `{session, upload, offset, data}` → `{received}`: a chunk of a git
    /// bundle (base64).
    pub const CLOUD_SANDBOX_ENGINE_PUT: &str = "CloudSandboxEnginePut";
    /// `{session}` → `{head?}`: the snapshot commit checked out now.
    pub const CLOUD_SANDBOX_ENGINE_HEAD: &str = "CloudSandboxEngineHead";
    /// `{session, upload?, commit}` → `{head, removed}`: fetch the bundle,
    /// check `commit` out with force and remove untracked, non-ignored
    /// leftovers. Ignored files stay.
    pub const CLOUD_SANDBOX_ENGINE_CHECKOUT: &str = "CloudSandboxEngineCheckout";
    /// `{session, runId, command, cwd?, env?, timeoutSecs?}` → `{runId,
    /// pid}`: start a run in its own process group; its output goes to disk.
    pub const CLOUD_SANDBOX_ENGINE_EXEC: &str = "CloudSandboxEngineExec";
    /// Stream: `{session, runId, offset?}` → `{event: "output", data
    /// (base64), offset}` … `{event: "exit", exitCode?, timedOut, killed,
    /// durationMs, bytes}`.
    pub const CLOUD_SANDBOX_ENGINE_FOLLOW: &str = "CloudSandboxEngineFollow";
    /// `{session, runId}` → `{killed}`.
    pub const CLOUD_SANDBOX_ENGINE_KILL: &str = "CloudSandboxEngineKill";
    /// `{session, base}` → `{files, patch (base64), bytes}`: what changed in
    /// tracked and non-ignored files since the snapshot `base`.
    pub const CLOUD_SANDBOX_ENGINE_CHANGES: &str = "CloudSandboxEngineChanges";
}

/// Stable capability error codes transported without provider stderr.
pub mod capability_errors {
    pub const PULL_REQUESTS_CLI_UNAVAILABLE: &str = "pull_requests.cli_unavailable";
    pub const PULL_REQUESTS_AUTHENTICATION: &str = "pull_requests.authentication";
    pub const PULL_REQUESTS_RATE_LIMITED: &str = "pull_requests.rate_limited";
    pub const PULL_REQUESTS_TIMEOUT: &str = "pull_requests.timeout";
    pub const PULL_REQUESTS_DECODE: &str = "pull_requests.decode";
    pub const PULL_REQUESTS_COMMAND_FAILED: &str = "pull_requests.command_failed";
    /// `ApprovePairing`: the host's pinned account lock doesn't approve the
    /// device's key (EC-1); the request was rejected.
    pub const ACCOUNT_LOCK_REFUSED: &str = "account_lock.refused";
}

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("unknown method: {0}")]
    UnknownMethod(String),
    #[error("bad params: {0}")]
    BadParams(String),
    /// Stable machine-readable capability failure preserved across transports.
    #[error("capability error: {0}")]
    Capability(String),
    #[error("{0}")]
    Failed(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("connection closed")]
    Closed,
}

/// A client-originated frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientFrame {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub params: serde_json::Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel: bool,
    /// Halterio: where a call an engine forwards on started (another
    /// device), so the next hop never serves it as more than that
    /// ([`Caller::served`]). Absent on a call that starts here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

/// A server-originated frame. Exactly one of `ok` / `err` / `item` / `done` is meaningful.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerFrame {
    pub id: u64,
    /// `"ok": null` is a reply whose value is `null` (for example an absent
    /// `Option`), distinct from a frame without `ok`.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub ok: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

fn present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// What a service returns for one invocation.
pub enum RpcReply {
    /// Unary response — sent as `{id, ok}`.
    Value(serde_json::Value),
    /// Stream — each item sent as `{id, item}`, then `{id, done: true}` when it ends.
    Stream(BoxStream<'static, serde_json::Value>),
}

impl RpcReply {
    /// Serialize a value into a unary reply.
    pub fn value<T: Serialize>(value: &T) -> Result<Self, RpcError> {
        serde_json::to_value(value)
            .map(RpcReply::Value)
            .map_err(|e| RpcError::Failed(format!("serialize response: {e}")))
    }
}

/// Server-side dispatch: one implementation serves every transport.
#[async_trait]
pub trait RpcService: Send + Sync + 'static {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError>;
}

/// Deserialize typed params out of the envelope's `params` value.
pub fn parse_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))
}

/// Spawn an in-memory server for `service` and return a connected client.
/// Same envelopes, same dispatch loop as the WebSocket path — the in-process UI
/// transport (ARCHITECTURE §1 "zero serialization shortcuts").
pub fn memory_client(service: Arc<dyn RpcService>) -> RpcClient {
    let (client_out, server_in) = tokio::sync::mpsc::channel::<String>(256);
    let (server_out, client_in) = tokio::sync::mpsc::channel::<String>(256);
    tokio::spawn(serve_connection(service, server_out, server_in));
    RpcClient::new(client_out, client_in)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use std::sync::Mutex;

    struct TestService;

    struct CancelAwareService {
        dropped: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    }

    struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(dropped) = self.0.take() {
                let _ = dropped.send(());
            }
        }
    }

    #[async_trait]
    impl RpcService for CancelAwareService {
        async fn handle(
            &self,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            if !matches!(
                method,
                methods::WATCH_CHECKOUT_CHANGE_REQUEST | methods::WATCH_HARNESS_UPDATES | "Silent"
            ) {
                return Err(RpcError::UnknownMethod(method.into()));
            }
            let guard = DropSignal(self.dropped.lock().unwrap().take());
            let stream = futures::stream::unfold(guard, |guard| async move {
                let item = std::future::pending::<Option<(serde_json::Value, DropSignal)>>().await;
                drop(guard);
                item
            });
            if method == methods::WATCH_HARNESS_UPDATES {
                // Update watches send an initial status snapshot, then may stay
                // quiet indefinitely. Legacy peers do not send a readiness frame.
                return Ok(RpcReply::Stream(
                    futures::stream::once(async { serde_json::json!([]) })
                        .chain(stream)
                        .boxed(),
                ));
            }
            Ok(RpcReply::Stream(stream.boxed()))
        }
    }

    #[async_trait]
    impl RpcService for TestService {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            match method {
                "Echo" => Ok(RpcReply::Value(params)),
                "Count" => {
                    let n = params.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
                    Ok(RpcReply::Stream(
                        futures::stream::iter((0..n).map(|i| serde_json::json!(i))).boxed(),
                    ))
                }
                "Never" => Ok(RpcReply::Stream(futures::stream::pending().boxed())),
                "Boom" => Err(RpcError::Failed("boom".into())),
                "Capability" => Err(RpcError::Capability(
                    capability_errors::PULL_REQUESTS_AUTHENTICATION.into(),
                )),
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    #[tokio::test]
    async fn memory_call_stream_and_error() {
        let client = memory_client(Arc::new(TestService));

        let echoed = client
            .call("Echo", serde_json::json!({"x": 1}))
            .await
            .unwrap();
        assert_eq!(echoed, serde_json::json!({"x": 1}));

        let mut items = client
            .subscribe("Count", serde_json::json!({"n": 3}))
            .await
            .unwrap();
        let mut seen = Vec::new();
        while let Some(v) = items.recv().await {
            seen.push(v);
        }
        assert_eq!(
            seen,
            vec![
                serde_json::json!(0),
                serde_json::json!(1),
                serde_json::json!(2)
            ]
        );

        let err = client
            .call("Boom", serde_json::Value::Null)
            .await
            .unwrap_err();
        assert!(matches!(err, RpcError::Failed(m) if m == "boom"));

        let err = client
            .call("Capability", serde_json::Value::Null)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            RpcError::Capability(code)
                if code == capability_errors::PULL_REQUESTS_AUTHENTICATION
        ));
    }

    #[tokio::test]
    async fn checked_stream_acknowledges_support_and_preserves_unknown_method() {
        let client = memory_client(Arc::new(TestService));

        let mut items = client
            .subscribe_checked("Count", serde_json::json!({"n": 1}))
            .await
            .unwrap();
        assert_eq!(items.recv().await, Some(serde_json::json!(0)));
        assert_eq!(items.recv().await, None);

        let error = match client
            .subscribe_checked("FutureStream", serde_json::Value::Null)
            .await
        {
            Ok(_) => panic!("old service must reject unknown stream"),
            Err(error) => error,
        };
        assert!(matches!(error, RpcError::UnknownMethod(method) if method == "FutureStream"));
    }

    #[tokio::test]
    async fn dropping_checked_subscription_cancels_pending_server_stream() {
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let client = memory_client(Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(dropped_tx)),
        }));
        let stream = client
            .subscribe_checked(
                methods::WATCH_CHECKOUT_CHANGE_REQUEST,
                serde_json::Value::Null,
            )
            .await
            .unwrap();

        drop(stream);

        tokio::time::timeout(std::time::Duration::from_secs(1), dropped_rx)
            .await
            .expect("server stream cancelled")
            .expect("drop signal");
    }

    #[tokio::test]
    async fn scoped_subscription_returns_before_first_item_and_cancels_silence() {
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let service = Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(dropped_tx)),
        });
        let client = memory_client(service.clone());
        let stream = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client.subscribe_scoped("Silent", serde_json::Value::Null),
        )
        .await
        .unwrap()
        .unwrap();
        while service.dropped.lock().unwrap().is_some() {
            tokio::task::yield_now().await;
        }
        drop(stream);
        tokio::time::timeout(std::time::Duration::from_secs(1), dropped_rx)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn dropping_one_device_update_watch_preserves_the_other() {
        let (first_tx, first_rx) = tokio::sync::oneshot::channel();
        let (second_tx, mut second_rx) = tokio::sync::oneshot::channel();
        let first = memory_client(Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(first_tx)),
        }));
        let second = memory_client(Arc::new(CancelAwareService {
            dropped: Mutex::new(Some(second_tx)),
        }));
        let first_watch = first
            .subscribe_checked(methods::WATCH_HARNESS_UPDATES, serde_json::Value::Null)
            .await
            .unwrap();
        let second_watch = second
            .subscribe_checked(methods::WATCH_HARNESS_UPDATES, serde_json::Value::Null)
            .await
            .unwrap();

        drop(first_watch);
        tokio::time::timeout(std::time::Duration::from_secs(1), first_rx)
            .await
            .expect("first device's quiet stream cancelled")
            .expect("first drop signal");
        assert!(matches!(
            second_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        drop(second_watch);
        tokio::time::timeout(std::time::Duration::from_secs(1), second_rx)
            .await
            .expect("second device's quiet stream cancelled")
            .expect("second drop signal");
    }

    #[tokio::test]
    async fn unary_null_reply_resolves_the_call() {
        let client = memory_client(Arc::new(TestService));
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client.call("Echo", serde_json::Value::Null),
        )
        .await
        .expect("a null reply is a reply")
        .unwrap();
        assert_eq!(reply, serde_json::Value::Null);
        let frame: ServerFrame = serde_json::from_str(r#"{"id":1,"ok":null}"#).unwrap();
        assert_eq!(frame.ok, Some(serde_json::Value::Null));
        let frame: ServerFrame = serde_json::from_str(r#"{"id":1,"done":true}"#).unwrap();
        assert_eq!(frame.ok, None);
    }

    /// Answers with who called (Halterio's caller identity).
    struct WhoCalled;

    #[async_trait]
    impl RpcService for WhoCalled {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(serde_json::json!(format!("{:?}", caller()))))
        }
    }

    /// The agent-scoped token is served as an agent, the full one as this
    /// device's app, the relay as a peer, and nothing else gets in.
    #[tokio::test]
    async fn the_server_knows_an_agent_from_the_app() {
        let full = ipc_auth::generate_token().unwrap();
        let agent = ipc_auth::generate_token().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_ws_listener_scoped(
            listener,
            Arc::new(WhoCalled),
            full.clone(),
            Some(agent.clone()),
        ));
        let url = format!("ws://127.0.0.1:{port}");
        let as_app = connect_ws(&url, Some(&full)).await.unwrap();
        assert_eq!(as_app.call("Who", serde_json::Value::Null).await.unwrap(), "Local");
        let as_agent = connect_ws(&url, Some(&agent)).await.unwrap();
        assert_eq!(
            as_agent.call(methods::ENGINE_INFO, serde_json::Value::Null).await.unwrap(),
            "Agent"
        );
        // Security audit 2026-12-05, AG-3: the agent's token reaches only
        // what its MCP server calls; the app's reaches everything.
        assert!(as_agent.call(methods::SAVE_AUTOMATION, serde_json::Value::Null).await.is_err());
        assert!(as_agent.call(methods::APPROVE_PAIRING, serde_json::Value::Null).await.is_err());
        assert_eq!(
            as_app.call(methods::SAVE_AUTOMATION, serde_json::Value::Null).await.unwrap(),
            "Local"
        );
        assert!(connect_ws(&url, Some("not-a-token")).await.is_err());
        assert!(connect_ws(&url, None).await.is_err());

        let (client_out, server_in) = tokio::sync::mpsc::channel::<String>(8);
        let (server_out, client_in) = tokio::sync::mpsc::channel::<String>(8);
        tokio::spawn(serve_connection_as(Caller::Peer, Arc::new(WhoCalled), server_out, server_in));
        let peer = RpcClient::new(client_out, client_in);
        assert_eq!(peer.call("Who", serde_json::Value::Null).await.unwrap(), "Peer");
        let in_process = memory_client(Arc::new(WhoCalled));
        assert_eq!(in_process.call("Who", serde_json::Value::Null).await.unwrap(), "Local");

        // Security review 2026-11-26, A-09: a call forwarded while serving
        // another device's keeps that device as its caller on the next hop,
        // whatever that hop's transport is.
        let next_hop = memory_client(Arc::new(WhoCalled));
        let forwarded = with_caller(Caller::Peer, next_hop.call("Who", serde_json::Value::Null));
        assert_eq!(forwarded.await.unwrap(), "Peer");
        let paired = Caller::DirectLink { device_id: "phone".into() };
        let forwarded = with_caller(paired, next_hop.call("Who", serde_json::Value::Null));
        assert_eq!(forwarded.await.unwrap(), r#"DirectLink { device_id: "phone" }"#);
    }

    /// An agent's MCP server handed a token file uses it alone, never the
    /// data dir's full token.
    #[test]
    fn a_token_file_is_the_clients_only_authority() {
        let dir = tempfile::tempdir().unwrap();
        let full = ipc_auth::issue_token(dir.path()).unwrap();
        let agent = ipc_auth::issue_agent_token(dir.path()).unwrap();
        assert_ne!(full, agent);
        let handed = Some(ipc_auth::agent_token_path(dir.path()).into_os_string());
        assert_eq!(ipc_auth::client_tokens_from(None, handed, Some(dir.path())), vec![agent]);
        assert_eq!(ipc_auth::client_tokens_from(None, None, Some(dir.path())), vec![full]);
    }

    /// Serve `TestService` on an ephemeral port behind `token`.
    async fn serve_test(token: &str) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_ws_listener(
            listener,
            Arc::new(TestService),
            token.to_string(),
        ));
        port
    }

    #[tokio::test]
    async fn websocket_round_trip() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;

        let client = connect_ws(&format!("ws://127.0.0.1:{port}"), Some(&token))
            .await
            .unwrap();
        let echoed = client
            .call("Echo", serde_json::json!("hello"))
            .await
            .unwrap();
        assert_eq!(echoed, serde_json::json!("hello"));

        let mut items = client
            .subscribe("Count", serde_json::json!({"n": 2}))
            .await
            .unwrap();
        assert_eq!(items.recv().await, Some(serde_json::json!(0)));
        assert_eq!(items.recv().await, Some(serde_json::json!(1)));
        assert_eq!(items.recv().await, None);
    }

    /// A reply past tungstenite's default 16 MiB frame cap (a long chat's
    /// transcript watch) must arrive, not drop the connection.
    #[tokio::test]
    async fn websocket_carries_messages_past_the_default_frame_cap() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;
        // Multi-byte chars so fragment boundaries land mid-codepoint.
        let big = "é".repeat(9_500_000);

        let client = connect_ws(&format!("ws://127.0.0.1:{port}"), Some(&token))
            .await
            .unwrap();
        let echoed = client.call("Echo", serde_json::json!(big)).await.unwrap();
        assert_eq!(echoed.as_str().map(str::len), Some(big.len()));
        assert_eq!(client.close_reason(), None);

        // A peer still on tungstenite's default limits (an older app build)
        // reassembles the fragmented reply too.
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
        let mut req = format!("ws://127.0.0.1:{port}")
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut legacy, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let request = serde_json::to_string(&ClientFrame {
            id: 1,
            method: Some("Echo".into()),
            params: serde_json::json!(big),
            cancel: false,
            origin: None,
        })
        .unwrap();
        // It sends one unfragmented frame past 16 MiB: the raised cap takes it.
        assert!(request.len() > 16 << 20);
        legacy.send(Message::Text(request)).await.unwrap();
        let reply = loop {
            match legacy.next().await.unwrap().unwrap() {
                Message::Text(text) => break text,
                _ => continue,
            }
        };
        let frame: ServerFrame = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            frame.ok.and_then(|v| v.as_str().map(str::len)),
            Some(big.len())
        );
    }

    /// Raw handshake status for a dial with the given headers (`None` = served).
    async fn handshake_status(port: u16, headers: &[(&str, &str)]) -> Option<u16> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://127.0.0.1:{port}")
            .into_client_request()
            .unwrap();
        for (name, value) in headers {
            req.headers_mut().insert(
                tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                    .unwrap(),
                value.parse().unwrap(),
            );
        }
        match tokio_tungstenite::connect_async(req).await {
            Ok(_) => None,
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                Some(response.status().as_u16())
            }
            Err(other) => panic!("unexpected handshake failure: {other}"),
        }
    }

    #[tokio::test]
    async fn handshake_with_origin_header_is_rejected() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;
        let bearer = format!("Bearer {token}");

        // A browser page opening ws://127.0.0.1:{port} always sends Origin;
        // the server must refuse the handshake before serving any RPC — even
        // when the bearer is right.
        assert_eq!(
            handshake_status(
                port,
                &[
                    ("origin", "https://evil.example"),
                    ("authorization", &bearer)
                ]
            )
            .await,
            Some(403),
            "handshake carrying an Origin header must be rejected"
        );

        // A native viewport (no Origin) still connects and can call RPC — the
        // reject must not be a blanket denial.
        let client = connect_ws(&format!("ws://127.0.0.1:{port}"), Some(&token))
            .await
            .unwrap();
        let echoed = client.call("Echo", serde_json::json!("ok")).await.unwrap();
        assert_eq!(echoed, serde_json::json!("ok"));
    }

    #[tokio::test]
    async fn handshake_requires_the_engine_bearer() {
        let token = ipc_auth::generate_token().unwrap();
        let port = serve_test(&token).await;

        // Any local process can reach the port; without the token it gets 401.
        assert_eq!(handshake_status(port, &[]).await, Some(401));
        let wrong = format!("Bearer {}", ipc_auth::generate_token().unwrap());
        assert_eq!(
            handshake_status(port, &[("authorization", &wrong)]).await,
            Some(401)
        );
        assert_eq!(
            handshake_status(port, &[("authorization", &token)]).await,
            Some(401),
            "the Bearer scheme is required"
        );
        let url = format!("ws://127.0.0.1:{port}");
        assert!(connect_ws(&url, None).await.is_err());
        let error = match connect_ws(&url, Some("not-the-token")).await {
            Ok(_) => panic!("a wrong token must not be served"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("401"), "{error}");

        // The right token is served.
        let right = format!("Bearer {token}");
        assert_eq!(
            handshake_status(port, &[("authorization", &right)]).await,
            None
        );
        let client = connect_ws(&url, Some(&token)).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(7)).await.unwrap(),
            serde_json::json!(7)
        );
    }

    /// LO-9: a program squatting the port gets a nonce and an HMAC, never the
    /// token, and the client refuses it before sending a frame.
    #[tokio::test]
    async fn a_squatter_on_the_port_never_sees_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let token = ipc_auth::issue_token(dir.path()).unwrap();
        assert!(ipc_auth::token_proves(&token));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let seen_tx = seen_tx.clone();
                tokio::spawn(async move {
                    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
                    #[allow(clippy::result_large_err)]
                    let callback = |req: &Request, resp: Response| {
                        for value in req.headers().values() {
                            let _ = seen_tx.send(String::from_utf8_lossy(value.as_bytes()).into());
                        }
                        Ok(resp)
                    };
                    if let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await {
                        use futures::StreamExt as _;
                        while let Some(Ok(message)) = ws.next().await {
                            let _ = seen_tx.send(message.to_string());
                        }
                    }
                });
            }
        });
        let error = match connect_ipc(port, Some(dir.path())).await {
            Ok(_) => panic!("an impostor must not be attached to"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("couldn’t prove"), "{error}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let mut seen = Vec::new();
        while let Ok(value) = seen_rx.try_recv() {
            seen.push(value);
        }
        assert!(!seen.is_empty(), "the squatter saw the handshake");
        let hex = token.trim_start_matches(ipc_auth::PROOF_TOKEN_PREFIX);
        assert!(
            seen.iter().all(|value| !value.contains(hex)),
            "the token reached the squatter: {seen:?}"
        );
    }

    /// LO-9: the engine answers a proving client with its own proof, refuses
    /// a replayed nonce, and still serves an older app's bearer.
    #[tokio::test]
    async fn the_engine_proves_itself_and_refuses_replayed_nonces() {
        let dir = tempfile::tempdir().unwrap();
        let token = ipc_auth::issue_token(dir.path()).unwrap();
        let port = serve_test(&token).await;
        let client = connect_ipc(port, Some(dir.path())).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(3)).await.unwrap(),
            serde_json::json!(3)
        );

        let nonce = ipc_auth::generate_nonce().unwrap();
        let proof = format!(
            "{} {}",
            ipc_auth::PROOF_SCHEME,
            ipc_auth::client_proof(&token, &nonce)
        );
        let headers = [("authorization", proof.as_str()), (ipc_auth::NONCE_HEADER, nonce.as_str())];
        assert_eq!(handshake_status(port, &headers).await, None);
        assert_eq!(handshake_status(port, &headers).await, Some(401), "a replay is refused");
        let wrong = format!(
            "{} {}",
            ipc_auth::PROOF_SCHEME,
            ipc_auth::client_proof("hp1-not-the-token", &nonce)
        );
        let fresh = ipc_auth::generate_nonce().unwrap();
        assert_eq!(
            handshake_status(port, &[("authorization", &wrong), (ipc_auth::NONCE_HEADER, &fresh)]).await,
            Some(401)
        );
        // An older app shows the (prefixed) token as a bearer: still served.
        let bearer = format!("Bearer {token}");
        assert_eq!(handshake_status(port, &[("authorization", &bearer)]).await, None);
    }

    /// LO-9 compatibility: an engine from before the proof (0.9.2) wrote a
    /// plain token at the old `{data_dir}/ipc-token`; a new client finds it
    /// there, sends it as a bearer and is served.
    #[tokio::test]
    async fn a_legacy_engine_token_still_connects() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = ipc_auth::generate_token().unwrap();
        ipc_auth::write_token(&ipc_auth::legacy_token_path(dir.path()), &legacy).unwrap();
        let port = serve_test(&legacy).await;
        let client = connect_ipc(port, Some(dir.path())).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(4)).await.unwrap(),
            serde_json::json!(4)
        );
    }

    #[tokio::test]
    async fn connect_ipc_reads_the_published_token_at_dial_time() {
        let dir = tempfile::tempdir().unwrap();
        // Engine start #1.
        let first = ipc_auth::issue_token(dir.path()).unwrap();
        let first_port = serve_test(&first).await;
        let client = connect_ipc(first_port, Some(dir.path())).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(1)).await.unwrap(),
            serde_json::json!(1)
        );

        // Engine restart: a new token replaces the file. The next dial picks
        // it up without any client-side configuration.
        let second = ipc_auth::issue_token(dir.path()).unwrap();
        let second_port = serve_test(&second).await;
        let client = connect_ipc(second_port, Some(dir.path())).await.unwrap();
        assert_eq!(
            client.call("Echo", serde_json::json!(2)).await.unwrap(),
            serde_json::json!(2)
        );

        // A client holding only the stale file is refused with a clear reason.
        let stale = tempfile::tempdir().unwrap();
        ipc_auth::write_token(&ipc_auth::token_path(stale.path()), &first).unwrap();
        let error = match connect_ipc(second_port, Some(stale.path())).await {
            Ok(_) => panic!("a rotated token must not be served"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("rejected"), "{error}");
    }

    #[tokio::test]
    async fn dropping_stream_receiver_cancels_server_side() {
        let client = memory_client(Arc::new(TestService));
        let items = client
            .subscribe("Never", serde_json::Value::Null)
            .await
            .unwrap();
        drop(items);
        // The next unary call still works — the dead stream didn't wedge the connection.
        let echoed = client.call("Echo", serde_json::json!(2)).await.unwrap();
        assert_eq!(echoed, serde_json::json!(2));
    }
}
