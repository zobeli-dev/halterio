//! halterio-engine — the headless backend: sessions engine, doc host + command executor,
//! run journal + crash recovery, and the IPC RPC server.
//!
//! Spec: ARCHITECTURE.md §5 and docs/research/feature-inventory.md §3. M2 surface:
//! sessions + docs + commands + minimal IPC. Terminals, repos/diffs, uploads, auth,
//! agent accounts, and the device-room host land in later milestones.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
pub use halterio_proto::{EngineInfo, HarnessId, WorkspaceScope};
use halterio_rpc::{RpcError, RpcReply, RpcService, methods};

use halterio_sync::DocsStore;

pub mod agent_accounts;
pub(crate) mod agent_gate;
pub mod auth;
pub mod auth_relay;
pub mod automations;
pub mod boot_hold;
/// The Halterio bot's tasks (docs/design/halterio-bot.md §11).
pub mod bot_tasks;
mod change_request_store;
pub mod change_requests;
pub mod chat2_host;
mod chat_persistence;
pub mod chat_continuation;
pub mod chat_fork;
pub mod chat_handoff;
mod cloud_accounts;
pub mod cloud_client;
// Halterio: Cloud sandboxes (docs/design/cloud-sandboxes.md).
pub mod cloud_sandbox;
pub mod commit_checkout;
pub mod commit_credit;
pub mod computer_github;
pub mod computer_use;
pub mod computer_vault;
pub mod credentials;
// Halterio: customizations an agent writes (docs/customizations.md).
pub mod customizations;
pub mod deferred;
pub mod design;
pub mod desktop_notify;
pub mod notify_hold;
pub mod notify_level;
pub mod diff_sync;
pub mod doc_host;
mod fs_watch;
pub mod handoff_brief;
pub mod harness_updates;
pub(crate) mod home_index;
mod http_error;
mod idle_hold;
pub mod installation;
pub mod instance_lock;
pub mod local_import;
pub mod managed;
pub mod managed_tray;
/// IM5: search message text across sessions.
pub mod message_index;
mod model_catalogs;
mod model_discovery;
pub mod process_usage;
pub mod machine_usage;
mod other_workspaces;
pub mod profile;
pub mod project_actions;
pub mod project_copy;
pub(crate) mod project_trust;
pub mod workspace_choice;
pub mod worktree_env;
pub mod registry;
pub mod remote_host;
pub mod remote_update;
// The account device directory, mirrored into Direct Link (one-connection-model P1).
pub mod account_devices;
// A Cloud computer on the one connection model: the directory, read only, and
// Direct Link through the relay.
pub mod cloud_computer_link;
pub mod preview_links;
pub mod remote_peers;
// Signed command and queue rows: sealed here, checked before the host acts
// (docs/design/one-connection-model.md §5.2, P4).
pub mod signed_rows;
// What a Direct Link device reaches of the account's rows (D-01).
mod direct_link_rows;
pub mod repo_create;
pub mod repos;
pub mod rpc;
pub mod run_journal;
pub mod runner;
pub(crate) mod run_trust;
pub mod secret_requests;
/// Dialogs agents ask the person with (docs/design/agent-dialogs.md).
pub mod agent_dialogs;
mod git_command;
pub mod goals;
pub mod hive;
/// A bug's rules edited by hand in its Overview (`WriteHiveFile`).
mod hive_edit;
mod hive_notify;
pub mod hive_wake;
pub mod hive_outcome;
pub mod hive_pause;
pub mod hive_threads;
pub mod hive_fresh;
pub mod hive_journal;
pub mod hive_template;
pub mod hive_upkeep;
pub mod limit_resume;
pub mod send_later;
pub mod turn_retry;
/// IM2: keep this computer awake while agents work.
pub mod keep_awake;
// IM9: MCP servers every new session gets (docs/design/connectors.md).
pub mod connectors;
/// IM37: Settings → Skills, global skills every agent reads.
pub mod skills_manager;
pub mod notify_hook;
pub mod older_apps;
pub mod delegation;
pub mod parent_wake;
mod pkce;
pub mod auto_fix_ci;
pub mod shell_logins;
pub mod side_result;
pub mod chat_waiting;
// A bug proposes another bug (docs/design/hive.md §7).
pub mod hive_proposal;
pub mod chat_checkout;
pub mod session_idle;
pub mod session_trash;
pub mod storage_usage;
pub mod session_pull_requests;
pub mod session_import;
pub mod sessions;
pub mod simulators;
pub mod source_control;
mod sync_http;
pub mod spaces;
pub mod terminal_shell;
pub mod terminals;
pub mod titles;
pub mod transcribe;
mod transcript_history;
pub mod uploads;
pub mod voice;
pub mod workspace_files;
pub mod workspace_host;
pub mod workspace_search;
mod worktree_settings;
pub mod wsl;

pub use agent_accounts::{AgentAccounts, AgentAccountsConfig};
pub use auth::{Auth, AuthConfig, AuthState, AuthUser, OrgMembership};
pub use automations::{Automations, WatchSpec};
pub use change_requests::{ChangeRequestCacheKey, CheckoutChangeRequests};
pub use diff_sync::{
    CheckoutDiffSync, DiffFileTextPair, DiffSidecar, DiffSnapshot, TreeSnapshot, TurnSnapshot,
    capture_commit_diff, capture_diff, capture_diff_against, capture_turn_diff,
    discard_working_tree, merge_base, read_diff_file_text, snapshot_tree, working_diff_base,
};
pub use doc_host::{ChatDocHandle, DocHost, DocHostConfig, EdgeConfig};
pub use instance_lock::InstanceLock;
pub use profile::EngineProfile;
pub use project_actions::ProjectActionsStore;
pub use registry::{HarnessDescriptor, HarnessRegistry, default_registry};
pub use repos::{CheckoutIdentity, Repos, worktree_branch_from_title};
pub use rpc::EngineRpc;
pub use run_journal::{JournalError, RunJournal};
pub use sessions::{JournaledEvent, SessionsEngine, SteerOutcome};
pub use source_control::{
    BranchHeadContext, ChangeRequestError, ChangeRequestProvider, ChangeRequestResolution,
    ChangeRequestResolver, CheckoutChangeRequestLookup, CheckoutSourceContext, GitHubCli,
    GitRemote, parse_git_remote,
};
pub use spaces::SpacesSync;
pub use terminals::Terminals;
pub use titles::{RegeneratedTitle, TITLE_ALREADY_RUNNING, TitleGenerator};
pub use uploads::{AttachmentChunk, Uploads};
pub use workspace_files::WorkspaceFiles;
pub use workspace_host::{
    DEFAULT_ORG_ID, DEFAULT_USER_ID, WORKSPACE_DOC_ID, WorkspaceHost, WorkspaceHostConfig,
};
pub use workspace_search::WorkspaceSearch;

pub(crate) const LEGACY_UNKNOWN_DEVICE_NAME: &str = "unknown-device";

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Token(#[from] halterio_rpc::TokenError),
    #[error("doc: {0}")]
    Doc(#[from] halterio_doc::DocError),
    #[error("journal: {0}")]
    Journal(#[from] run_journal::JournalError),
    #[error("store: {0}")]
    Store(#[from] halterio_sync::StoreError),
    #[error("harness: {0}")]
    Harness(#[from] halterio_harness::HarnessError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

/// Epoch millis now — the doc/journal timestamp base.
pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Data directory (default `~/.halterio`, dev `~/.halterio-dev`).
    pub data_dir: PathBuf,
    /// Edge base URL.
    pub edge_url: String,
    /// Explicit development bearer for edge room joins. Synced WorkOS runtimes
    /// obtain their bearer from [`Auth`]; development stays offline when this is absent.
    pub edge_token: Option<String>,
    /// Localhost IPC port for the UI.
    pub ipc_port: u16,
    /// Harness for doc-command runs on chats without a workspace `config` row.
    pub default_harness: HarnessId,
    /// Workspace-doc org (`ws/{orgId}` room). `None` = `$HALTERIO_ORG_ID` or the dev default.
    /// In WorkOS mode the signed-in session's org wins.
    pub org_id: Option<String>,
    /// WorkOS client id — enables real auth; `None` = dev mode (bearer = `edge_token`).
    pub workos_client_id: Option<String>,
}

/// The assembled engine core — also constructible without the IPC server for tests
/// and the in-process (headed) mode.
pub struct EngineCore {
    pub sessions: SessionsEngine,
    pub doc_host: DocHost,
    pub workspace: WorkspaceHost,
    pub registry: Arc<HarnessRegistry>,
    pub repos: Repos,
    pub workspace_files: WorkspaceFiles,
    pub terminals: Terminals,
    pub project_actions: ProjectActionsStore,
    /// `.worktreeinclude`, project variables, the teardown Action (IM17).
    pub worktree_env: worktree_env::WorktreeEnv,
    /// Device-local automations (docs/design/automations.md).
    pub automations: Automations,
    /// Agents' requests for a secret only the person can give
    /// (docs/design/secret-requests.md).
    pub secret_requests: secret_requests::SecretRequests,
    /// Tasks from Linear and GitHub through the Halterio bot
    /// (docs/design/halterio-bot.md §11).
    pub bot_tasks: bot_tasks::BotTasks,
    /// Sessions of other computers that go on here (DAN-130).
    pub continuation_target: chat_continuation::target::ContinuationTarget,
    /// Sessions this engine is sending on to other computers.
    continuation_attempts: Arc<chat_continuation::attempts::Attempts>,
    /// Customizations an agent wrote for this computer (Halterio).
    pub customizations: customizations::Customizations,
    pub previews: halterio_preview::PreviewService,
    pub change_requests: CheckoutChangeRequests,
    pub session_pull_requests: session_pull_requests::SessionPullRequests,
    pub session_idle: session_idle::SessionIdle,
    /// Recently deleted sessions (docs/design/inbox.md).
    pub session_trash: session_trash::SessionTrash,
    journal_trim: tokio_util::sync::CancellationToken,
    pub limit_resume: limit_resume::LimitResume,
    /// Whether this boot starts anything by itself.
    pub boot_hold: boot_hold::BootHold,
    /// IM20: retries after transient provider errors.
    pub turn_retries: turn_retry::TurnRetries,
    /// IM2: the keep-awake setting and the sleep hold it drives.
    pub keep_awake: keep_awake::KeepAwake,
    /// Cloud sandboxes this engine's sessions run things on, and the
    /// sandbox side it serves when it is one (docs/design/cloud-sandboxes.md).
    pub cloud_sandboxes: cloud_sandbox::CloudSandboxes,
    pub sandbox_side: cloud_sandbox::side::SandboxSide,
    /// Phone voice mode: recordings a phone sends, transcribed here.
    pub transcriber: transcribe::Transcriber,
    /// IM9: connectors, this computer's MCP servers for every session.
    pub connectors: connectors::Connectors,
    /// Side chats report back to their parent agent (Phase 7, O3).
    pub parent_wake: parent_wake::ParentWake,
    /// Persistent goals: the loop that keeps a session going (IM3).
    pub goals: goals::Goals,
    /// What waits for a paused bug goes to it once resumed (H11).
    pub hive_pause: hive_pause::HivePause,
    /// Tidying bugs' notes at night, for the bugs that have it on (H14).
    /// Started with automations ([`Engine::run`]).
    pub hive_upkeep: hive_upkeep::HiveUpkeep,
    /// What each bug tries to move, measured here (H20). Answers from the
    /// start; measures and sends work where automations run.
    pub hive_outcomes: hive_outcome::HiveOutcomes,
    /// What agents ask the person in dialogs.
    pub agent_dialogs: agent_dialogs::AgentDialogs,
    pub diff_sync: CheckoutDiffSync,
    pub spaces_sync: SpacesSync,
    pub uploads: Uploads,
    pub agent_accounts: AgentAccounts,
    pub harness_updates: harness_updates::HarnessUpdateCoordinator,
    pub device_id: String,
    /// Which app windows are focused (desktop banners hold back while one is).
    pub viewport_focus: desktop_notify::ViewportFocus,
    /// Local→synced profile import (account-scoped runtimes only).
    pub local_import: Option<local_import::LocalImporter>,
    /// Direct Link host (off unless enabled; see [`Self::start_remote_access`]).
    pub remote: Arc<remote_host::RemoteAccess>,
    /// Direct Link hosts this engine paired with (RC3; connected by
    /// [`Self::start_remote_access`]).
    pub peers: Arc<remote_peers::RemotePeers>,
    /// WSL distros' engines, paired as hosts of [`Self::peers`]
    /// (docs/design/wsl.md); started with remote access, Windows only.
    pub wsl: Arc<wsl::WslHosts>,
    workspace_scope: WorkspaceScope,
    /// Auth service (attached by [`Engine::run`]; a lazy dev-mode instance otherwise).
    auth: std::sync::Mutex<Option<Auth>>,
    /// Peer link cache for `targetDeviceId` routing (attached when edge+auth are ready).
    links: std::sync::Mutex<Option<Arc<halterio_rpc::LinkCache>>>,
    /// Release checker (attached by [`Engine::assemble_runtime`]) — the
    /// UpdateStatus stream + ApplyUpdate.
    updater: std::sync::Mutex<Option<halterio_update::Updater>>,
    /// The updater's token-change wake forwarder — owned so shutdown can end it.
    updater_wake: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Cloud runner only: credential broker + heartbeat (dropped on shutdown).
    cloud: std::sync::Mutex<Option<runner::CloudRunner>>,
    /// Exclusive data-dir lock — held for the engine's lifetime (single-instance).
    /// The account device directory, while signed in (started with remote
    /// access, [`Self::start_remote_access`]).
    account_devices: std::sync::Mutex<
        Option<(Arc<account_devices::AccountDevices>, tokio::task::JoinHandle<()>)>,
    >,
    /// The account directory's live keys, for Direct Link through the relay
    /// ([`Self::relay_dialer`]).
    directory_keys: account_devices::DirectoryKeys,
    /// A Cloud computer's directory mirror and relay room
    /// (`cloud_computer_link.rs`), started once it has a vault identity.
    pub cloud_link: cloud_computer_link::CloudLink,
    _instance_lock: InstanceLock,
}

impl EngineCore {
    /// Open stores under `data_dir`, wire sessions ⇄ doc host ⇄ workspace host, and
    /// recover stale journals from a previous crash. Identity comes from
    /// `$HALTERIO_ORG_ID` / `$HALTERIO_USER_ID` (dev defaults `dev-org` / `dev-user`);
    /// use [`Self::assemble_with_identity`] to pass one explicitly.
    pub fn assemble(
        data_dir: &Path,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
    ) -> Result<Self, EngineError> {
        let org_id = env_or("HALTERIO_ORG_ID", DEFAULT_ORG_ID);
        let user_id = env_or("HALTERIO_USER_ID", DEFAULT_USER_ID);
        let profile = EngineProfile::development(data_dir, &org_id, &user_id);
        Self::assemble_with_profile(profile, registry, default_harness, edge)
    }

    pub fn assemble_with_identity(
        data_dir: &Path,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
        org_id: &str,
        user_id: &str,
    ) -> Result<Self, EngineError> {
        let profile = EngineProfile::synced(data_dir, org_id, user_id);
        Self::assemble_with_profile(profile, registry, default_harness, edge)
    }

    /// Assemble the engine against one resolved, immutable workspace profile.
    pub fn assemble_with_profile(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
    ) -> Result<Self, EngineError> {
        let data_dir = profile.device_root();
        // Owner-only, and tightened if an older release left it 0755 (LO-4).
        halterio_rpc::private_fs::secure_data_dir(data_dir)?;
        // Single-instance guard: two engines on one data dir would race the
        // SQLite snapshots + journals. Taken before any store opens or the IPC
        // port binds; held (and kernel-released on crash) for the engine's life.
        let lock = InstanceLock::acquire(data_dir)?;
        Self::assemble_with_profile_locked(profile, registry, default_harness, edge, lock)
    }

    /// Assemble against a pre-acquired [`InstanceLock`]. The headed app takes
    /// the lock before binding the IPC port so the listener owner and the
    /// data-dir owner cannot diverge when several viewports bootstrap at once.
    pub fn assemble_with_profile_locked(
        profile: EngineProfile,
        registry: Arc<HarnessRegistry>,
        default_harness: HarnessId,
        edge: Option<EdgeConfig>,
        lock: InstanceLock,
    ) -> Result<Self, EngineError> {
        let data_dir = profile.device_root();
        halterio_rpc::private_fs::secure_data_dir(data_dir)?;
        let legacy_uploads_root = profile.claim_legacy_uploads_root()?;
        let device_id = load_or_create_device_id(data_dir)?;
        // This device's harness enablement (Settings → Providers) rides the
        // engine data dir — per-device, like the CLI installs it gates.
        registry.load_prefs(data_dir);
        halterio_rpc::private_fs::create_private_dir_all(profile.store_root())?;
        let store = Arc::new(DocsStore::open(profile.store_root())?);
        // Transcripts: owner-only, also when an older release made them 0644
        // (LO-4). The profile folders on the way are 0700 too.
        halterio_rpc::private_fs::restrict_sqlite_files(&profile.store_root().join("docs.sqlite3"));
        let store_for_import = store.clone();
        let store_for_index = store.clone();
        let store_for_files = store.clone();
        let journal = Arc::new(RunJournal::open(profile.store_root().join("journals"))?);
        let sessions = SessionsEngine::new(device_id.clone(), journal, registry.clone());
        let doc_host = DocHost::new(
            store.clone(),
            DocHostConfig {
                device_id: device_id.clone(),
                default_harness,
                edge: edge.clone(),
            },
        );
        let workspace = WorkspaceHost::open(
            store,
            WorkspaceHostConfig {
                device_id: device_id.clone(),
                device_name: local_device_name(&device_id),
                // `HALTERIO_DEVICE_PLATFORM` (a Cloud device stamps `cloud`).
                platform: runner::device_platform(),
                org_id: profile.org_id().to_string(),
                user_id: profile.user_id().to_string(),
                edge: edge.clone(),
                local_only: matches!(profile.scope(), WorkspaceScope::Local),
            },
        )?;
        // A copied folder, or a boot asked to resume nothing: decided once,
        // before anything below can start work.
        let boot_hold = boot_hold::BootHold::at_boot(data_dir, profile.scope());
        workspace.set_boot_hold(boot_hold.clone());
        workspace.adopt_rows();
        doc_host.set_workspace(workspace.clone());
        doc_host.set_sessions(sessions.clone());
        sessions.set_doc_host(doc_host.clone());
        let limit_book =
            limit_resume::Book::open(data_dir, workspace.watch_sidebar_preferences());
        sessions.set_limit_book(limit_book.clone());
        let retry_book = turn_retry::Book::open(data_dir, workspace.watch_sidebar_preferences());
        sessions.set_retry_book(retry_book.clone());
        match sessions.recover_stale() {
            Ok(0) => {}
            Ok(recovered) => tracing::info!(recovered, "stale sessions recovered on boot"),
            Err(err) => tracing::error!(error = %err, "stale-session recovery failed"),
        }
        doc_host.spawn_transcript_salvage(profile.store_root().join("journals"));
        let repos = Repos::new(data_dir, &device_id);
        sessions.set_scratch_root(repos.scratch_root());
        doc_host.set_repos(repos.clone());
        let change_requests = CheckoutChangeRequests::start(repos.clone(), &device_id);
        let workspace_files = WorkspaceFiles::with_cloud_checkout(
            repos.clone(),
            workspace.clone(),
            device_id.clone(),
            runner::session()
                .and_then(|session| session.path.clone())
                .map(std::path::PathBuf::from),
        );
        // A remote caller's absolute-path reads: the files the chat's own
        // transcript names (A-01, `workspace_files::remote_fence`).
        let transcripts_host = doc_host.clone();
        workspace_files.set_transcript_source(Arc::new(move |chat_id: &str| {
            if let Some(doc) = transcripts_host.live_doc(chat_id) {
                return doc.read_entries().ok();
            }
            let stored = store_for_files.load_stored(chat_id).ok()??;
            let raw = stored.open().ok()?.doc;
            halterio_doc::SessionDoc::from_doc(raw).read_entries().ok()
        }));
        let terminals = Terminals::new();
        terminals.set_shell_preferences(Arc::new(terminal_shell::TerminalShellPreferences::open(
            data_dir,
        )));
        let agent_dialogs = agent_dialogs::AgentDialogs::open(
            profile.store_root(),
            workspace.clone(),
            doc_host.clone(),
        );
        sessions.set_open_dialogs(agent_dialogs.watch());
        sessions.track_terminal_activity(terminals.clone(), workspace.clone());
        let project_actions = ProjectActionsStore::open(profile.store_root())?;
        doc_host.set_project_action_runtime(project_actions.clone(), terminals.clone());
        let connectors = connectors::Connectors::open(profile.store_root())?;
        let worktree_env = worktree_env::WorktreeEnv::new(
            worktree_env::ProjectVariables::open(profile.store_root())?,
            project_actions.clone(),
        );
        repos.set_worktree_hooks(Arc::new(worktree_env.clone()));
        terminals.set_project_environment(worktree_env.environment_source());
        registry.set_project_environment(worktree_env.environment_source());
        // A Cloud session's machine is that one project's own.
        if runner::session().is_none() {
            let projects = workspace.read_spaces().unwrap_or_default().into_iter();
            registry.set_project_trust(project_trust::ProjectTrust::open(
                data_dir,
                projects
                    .filter(|space| space.device_id == device_id)
                    .map(|space| space.path.into())
                    .collect(),
            ));
        }
        let previews = halterio_preview::PreviewService::new(
            profile.store_root().join("previews.json"),
            device_id.clone(),
            local_device_name(&device_id),
        )
        .map_err(|e| EngineError::Other(e.to_string()))?;
        let uploads = Uploads::from_root_with_fallback(
            profile.uploads_root(),
            legacy_uploads_root.as_deref(),
        );
        // A recorded local→synced import grants this account the local
        // profile's uploads root read-only — transcripts imported earlier
        // embed absolute paths under it (same shape as the legacy adoption).
        if profile.scope() != WorkspaceScope::Local
            && let Some(root) =
                local_import::marker_grants_read_root(data_dir, profile.org_id(), profile.user_id())
        {
            uploads.add_read_only_root(&root);
        }
        // Queued-attachment support: the doc host resolves `pending://` refs
        // against this store and pushes staged bytes to remote hosts.
        doc_host.set_uploads(uploads.clone());
        let agent_accounts_config = AgentAccountsConfig::detect(data_dir);
        // A Cloud device's Codex runs in the broker's managed CODEX_HOME.
        let codex_home = if runner::is_cloud_platform() {
            credentials::managed_codex_home(data_dir)
        } else {
            agent_accounts_config.codex_home.clone()
        };
        sessions.set_generated_images(uploads.clone(), codex_home.join("generated_images"));
        let local_import = (profile.scope() == WorkspaceScope::Synced).then(|| {
            local_import::LocalImporter::new(
                data_dir,
                &device_id,
                profile.org_id(),
                profile.user_id(),
                store_for_import.clone(),
                profile.store_root().join("journals"),
                workspace.clone(),
                uploads.clone(),
            )
        });
        // Logins started from another device publish their callback port to
        // the P2P service, which serves it to that device alone.
        let agent_accounts =
            AgentAccounts::with_callback_routes(agent_accounts_config, previews.callback_routes());
        // Claude Code and Codex runs use the config home of their account.
        registry.set_account_homes(Arc::new(agent_accounts.clone()));
        let harness_updates =
            harness_updates::HarnessUpdateCoordinator::new(data_dir, registry.clone());
        harness_updates.start();
        simulators::init(data_dir);
        computer_use::restore(data_dir);
        let remote = remote_host::RemoteAccess::new(data_dir, &device_id);
        // A Cloud session's machine mirrors no account directory
        // ([`Self::start_account_devices`]), so it can check nobody's key.
        if edge.is_some() && runner::is_cloud_platform() {
            remote.serve_unverified();
        }
        let directory_keys = account_devices::DirectoryKeys::default();
        // Signed rows (P4): seal what this engine writes, check the rows of
        // the chats it hosts against the directory and the paired devices.
        doc_host.set_row_gate(Arc::new(signed_rows::RowGate::from_data_dir(
            &device_id,
            data_dir,
            Arc::new(signed_rows::EngineSigners {
                directory: directory_keys.signers().clone(),
                remote: Arc::downgrade(&remote),
            }),
        )));
        let peers = remote_peers::RemotePeers::new(data_dir, &device_id);
        let wsl = wsl::WslHosts::new(data_dir, peers.clone());
        sessions.set_titles(TitleGenerator::new(
            workspace.clone(),
            registry.clone(),
            repos.clone(),
        ));
        let diff_sync = CheckoutDiffSync::start(repos.clone(), workspace.clone(), &device_id, edge);
        // Turn starts snapshot the checkout tree — the "Latest turn" diff base.
        let turn_diff = diff_sync.clone();
        sessions.set_turn_listener(Arc::new(move |chat_id, cwd| {
            turn_diff.note_turn_start(chat_id, cwd);
        }));
        let session_pull_requests = session_pull_requests::SessionPullRequests::start(
            workspace.clone(),
            GitHubCli::new(),
            sessions.watch_sessions(),
            &device_id,
            Some(auto_fix_ci::AutoFixCi::new(
                workspace.clone(),
                Arc::new(auto_fix_ci::DocHostRequests {
                    doc_host: doc_host.clone(),
                    workspace: workspace.clone(),
                }),
            )),
            Some(hive_wake::HiveWake::new(
                workspace.clone(),
                Arc::new(hive_wake::DocHostMail::new(doc_host.clone(), workspace.clone())),
                profile.store_root(),
            )),
        );
        let session_idle = session_idle::SessionIdle::start(
            workspace.clone(),
            sessions.watch_sessions(),
            &device_id,
        );
        // Cloud machines don't offer it: their idle stop stays as it is.
        let keep_awake = keep_awake::KeepAwake::start(
            data_dir,
            sessions.watch_sessions(),
            &device_id,
            !runner::is_cloud_platform(),
        );
        let journal_trim = tokio_util::sync::CancellationToken::new();
        let session_trash = session_trash::SessionTrash::start(
            workspace.clone(),
            doc_host.clone(),
            sessions.clone(),
            &device_id,
        );
        run_journal::trim::spawn(sessions.run_journal(), journal_trim.clone());
        let cloud_sandboxes = cloud_sandbox::CloudSandboxes::new(
            data_dir,
            &device_id,
            Arc::new(cloud_sandbox::wiring::WorkspaceSessions {
                workspace: workspace.clone(),
                device_id: device_id.clone(),
                scratch_root: repos.scratch_root(),
                enforcement: sessions.enforcement().clone(),
            }),
            Arc::new(cloud_sandbox::wiring::EngineEdge {
                scope: profile.scope(),
                workspace: workspace.clone(),
                auth: None,
                data_dir: data_dir.to_path_buf(),
            }),
            Arc::new(cloud_sandbox::link::DirectLinks::new(
                data_dir.to_path_buf(),
                cloud_sandbox::CloudSandboxes::links_file(data_dir),
                device_id.clone(),
            )),
        );
        let sandbox_side = cloud_sandbox::side::SandboxSide::new(data_dir);
        // IM5: the message index; a purged chat's rows go through the doc host.
        let message_index =
            message_index::MessageIndex::new(profile.store_root(), store_for_index);
        doc_host.set_message_index(message_index.clone());
        message_index.start(message_index::Sources {
            workspace: workspace.clone(),
            doc_host: doc_host.clone(),
            sessions: sessions.watch_sessions(),
        });
        let limit_accounts = agent_accounts.clone();
        let limit_resume = limit_resume::LimitResume::start(
            limit_book,
            sessions.clone(),
            workspace.clone(),
            Arc::new(move |harness| {
                let accounts = limit_accounts.clone();
                Box::pin(async move {
                    let snapshot = accounts.list(true).await.ok()?;
                    halterio_proto::limit_resume::exhausted_reset(
                        &snapshot.accounts,
                        harness,
                        chrono::Utc::now(),
                    )
                })
            }),
        );
        let turn_retries =
            turn_retry::TurnRetries::start(retry_book, sessions.clone(), workspace.clone());
        let finished_commands = session_pull_requests.clone();
        sessions.set_command_listener(Arc::new(move |chat_id, cwd, command, output, failed| {
            if failed {
                finished_commands.note_failed_command(chat_id, command, output);
            } else {
                finished_commands.note_command(chat_id, cwd, command, output);
            }
        }));
        let spaces_sync = SpacesSync::start(repos.clone(), workspace.clone(), &device_id);
        let parent_wake = parent_wake::ParentWake::start(
            workspace.clone(),
            doc_host.clone(),
            workspace.merged_sessions_watch(sessions.watch_sessions()),
            &device_id,
            profile.store_root(),
            data_dir,
        );
        let goals = goals::Goals::start(
            workspace.clone(),
            doc_host.clone(),
            sessions.clone(),
            profile.store_root(),
        );
        let hive_pause = hive_pause::HivePause::start(
            workspace.clone(),
            Arc::new(hive_pause::DocHostResumeMail::new(
                doc_host.clone(),
                workspace.clone(),
            )),
            sessions.watch_sessions(),
            profile.store_root(),
        );
        // H14: built here, started where automations start.
        let hive_upkeep = hive_upkeep::HiveUpkeep::local(
            workspace.clone(),
            sessions.watch_sessions(),
            Arc::new(hive_wake::DocHostMail::new(doc_host.clone(), workspace.clone())),
            Arc::new(hive_upkeep::SessionsTidyModel::new(
                sessions.clone(),
                default_harness,
            )),
            data_dir.to_path_buf(),
        );
        let hive_outcomes = hive_outcome::HiveOutcomes::new(
            workspace.clone(),
            doc_host.clone(),
            sessions.clone(),
            profile.store_root(),
            data_dir,
        );
        let viewport_focus = desktop_notify::ViewportFocus::default();
        // Held chats (AG-1, AG-9) are kept beside the profile's other state,
        // before automations record theirs.
        sessions
            .enforcement()
            .persist_at(profile.store_root().join(agent_gate::HELD_CHATS_FILE));
        sessions.set_data_dir(data_dir);
        let automations = Automations::open(
            profile.store_root(),
            automations::EngineHost::new(
                workspace.clone(),
                doc_host.clone(),
                sessions.clone(),
                repos.clone(),
                registry.clone(),
                device_id.clone(),
                data_dir.to_path_buf(),
                viewport_focus.clone(),
            ),
        )?;
        // H7: a bug made from a template proposes its timers, paused, the
        // first time its home is made.
        let proposer = automations.downgrade();
        sessions.set_hive_seeded(Arc::new(move |seed| {
            if let Some(automations) = proposer.upgrade() {
                hive_template::propose_timers(&automations, &seed);
            }
        }));
        let secret_requests =
            secret_requests::SecretRequests::open(data_dir, Arc::new(sessions.clone()));
        let bot_tasks = bot_tasks::BotTasks::open(bot_tasks::BotTasksDeps {
            data_dir: data_dir.to_path_buf(),
            store_root: profile.store_root().to_path_buf(),
            workspace: workspace.clone(),
            doc_host: doc_host.clone(),
            sessions: sessions.clone(),
            repos: repos.clone(),
            diff_sync: diff_sync.clone(),
            registry: registry.clone(),
            device_id: device_id.clone(),
            device_name: local_device_name(&device_id),
            cloud_computer: bot_tasks::BotTasks::is_cloud_computer(data_dir),
        });
        bot_tasks.set_secret_requests(secret_requests.watch());
        let continuation_target = chat_continuation::target::ContinuationTarget::new(
            chat_continuation::target::TargetDeps {
                workspace: workspace.clone(),
                doc_host: doc_host.clone(),
                sessions: sessions.clone(),
                registry: registry.clone(),
                repos: repos.clone(),
                project_actions: project_actions.clone(),
                terminals: terminals.clone(),
            },
        );
        let continuation_attempts = chat_continuation::attempts::Attempts::open(data_dir);
        let customizations = customizations::Customizations::open(data_dir);
        // Send later (IM14): come back for scheduled messages, now that
        // everything a send needs is wired.
        doc_host.start_send_later(data_dir);
        // Messages a held boot left unsent, in the chats that are open.
        if boot_hold.held() {
            let host = doc_host.clone();
            boot_hold.when_released(move || host.kick_drains());
        }
        let cloud_link = cloud_computer_link::CloudLink::new(
            &device_id,
            remote.clone(),
            peers.clone(),
            directory_keys.clone(),
        );
        Ok(Self {
            sessions,
            doc_host,
            workspace,
            registry,
            repos,
            workspace_files,
            terminals,
            project_actions,
            worktree_env,
            automations,
            secret_requests,
            bot_tasks,
            continuation_target,
            continuation_attempts,
            customizations,
            previews,
            change_requests,
            session_pull_requests,
            session_idle,
            session_trash,
            journal_trim,
            limit_resume,
            turn_retries,
            boot_hold,
            keep_awake,
            cloud_sandboxes,
            sandbox_side,
            transcriber: transcribe::Transcriber::new(data_dir),
            connectors,
            parent_wake,
            goals,
            hive_pause,
            hive_upkeep,
            hive_outcomes,
            agent_dialogs,
            diff_sync,
            spaces_sync,
            uploads,
            agent_accounts,
            harness_updates,
            device_id,
            local_import,
            remote,
            peers,
            wsl,
            workspace_scope: profile.scope(),
            auth: std::sync::Mutex::new(None),
            links: std::sync::Mutex::new(None),
            updater: std::sync::Mutex::new(None),
            updater_wake: std::sync::Mutex::new(None),
            cloud: std::sync::Mutex::new(None),
            viewport_focus,
            account_devices: std::sync::Mutex::new(None),
            directory_keys,
            cloud_link,
            _instance_lock: lock,
        })
    }

    pub fn workspace_scope(&self) -> WorkspaceScope {
        self.workspace_scope
    }

    /// Point the sandbox manager at the edge as this runtime's sign-in, and
    /// start it.
    pub fn start_cloud_sandboxes(&self) {
        self.cloud_sandboxes
            .set_edge(Arc::new(cloud_sandbox::wiring::EngineEdge {
                scope: self.workspace_scope,
                workspace: self.workspace.clone(),
                auth: Some(self.auth()),
                data_dir: self.remote.data_dir().to_path_buf(),
            }));
        // Local has no edge, and the synced workspace's sessions, whose
        // sandboxes these are, are unknown there, not deleted.
        if self.workspace_scope == WorkspaceScope::Local
            && computer_vault::load(self.remote.data_dir()).is_none()
        {
            return;
        }
        let (sandboxes, workspace) = (self.cloud_sandboxes.clone(), self.workspace.clone());
        self.boot_hold
            .when_released(move || sandboxes.start(workspace));
    }

    /// Start taking Halterio bot tasks: session links name this engine's
    /// workspace, and tasks an earlier run took are picked up again.
    pub fn start_bot_tasks(&self) {
        let auth = self.auth();
        self.bot_tasks.set_session_links(
            self.workspace_scope,
            Arc::new(move || auth.state().to_proto()),
        );
        let bot_tasks = self.bot_tasks.clone();
        self.boot_hold.when_released(move || bot_tasks.start());
    }

    /// Attach the auth service (before building the RPC service / relays).
    pub fn set_auth(&self, auth: Auth) {
        *self
            .auth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(auth);
    }

    /// The attached auth service, or a lazily-created dev-mode one (in-process embeds
    /// that never wired WorkOS still answer AuthStatus honestly).
    pub fn auth(&self) -> Auth {
        let mut slot = self
            .auth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.get_or_insert_with(|| {
            let dev_user = std::env::var("HALTERIO_EDGE_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "dev-user".into());
            let mut config = AuthConfig::new("http://localhost:27640", std::env::temp_dir());
            config.dev_user_id = dev_user;
            Auth::new(config)
        })
        .clone()
    }

    /// Attach the peer link cache — enables `targetDeviceId` routing,
    /// [`Self::dial_device`], and the doc host's queued-attachment transfers.
    pub fn set_links(&self, links: Arc<halterio_rpc::LinkCache>) {
        self.doc_host.set_links(links.clone());
        *self
            .links
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(links);
    }

    pub fn links(&self) -> Option<Arc<halterio_rpc::LinkCache>> {
        self.links
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Attach the release checker (before building the RPC service).
    pub fn set_updater_wake(&self, handle: tokio::task::JoinHandle<()>) {
        *self
            .updater_wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
    }

    pub fn set_updater(&self, updater: halterio_update::Updater) {
        *self
            .updater
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(updater);
    }

    pub fn updater(&self) -> Option<halterio_update::Updater> {
        self.updater
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// A live RPC client to another device's engine through its relay DO (the router's
    /// dial seam). Cached per device; invalidated + re-dialed on failure.
    pub async fn dial_device(
        &self,
        device_id: &str,
    ) -> Result<Arc<halterio_rpc::RpcClient>, EngineError> {
        let links = self
            .links()
            .ok_or_else(|| EngineError::Other("peer links unavailable (offline)".into()))?;
        links
            .client(device_id)
            .await
            .map_err(|e| EngineError::Other(e.to_string()))
    }

    /// Start hosting our device room: serve Direct Link to relay clients (and, while
    /// "Allow older Halterio apps" is on, the RPC surface in plaintext) and warm-open
    /// chat docs on nudges (§7 cold-chat command delivery). The token source
    /// re-reads auth on every (re)dial, so token refreshes take effect at reconnect.
    pub fn start_host_relay(&self, edge_url: &str) -> halterio_rpc::HostRelay {
        let auth = self.auth();
        let config =
            halterio_rpc::HostRelayConfig::new(edge_url, self.device_id.clone(), Arc::new(auth));
        let doc_host = self.doc_host.clone();
        let on_nudge: halterio_rpc::NudgeHandler = Arc::new(move |chat_id: String| {
            match doc_host.enqueue_wakeup(&chat_id) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(chat = %chat_id, %err, "nudge: durable admission failed; withholding ACK");
                    false
                }
            }
        });
        let mut service = older_apps::refuse_plaintext(self.relay_service(), self.remote.clone());
        // Cloud runner: requests served to remote devices are the heartbeat's
        // `clients` activity (idle sleep), counted at the relay boundary.
        if let Some(activity) = self.relay_activity() {
            service = activity.wrap(service);
        }
        let mut config = config;
        config.dl = Some(self.relay_dl_handler());
        // Halterio bot (§11.3): the edge says when tasks wait for this
        // computer, and the engine asks on every connect.
        self.bot_tasks.set_edge(
            edge_url,
            Arc::new(self.auth()) as Arc<dyn halterio_rpc::TokenSource>,
        );
        let bot_tasks = self.bot_tasks.clone();
        config.bot_tasks = Some(Arc::new(move || bot_tasks.check_pending_soon()));
        halterio_rpc::HostRelay::spawn(config, service, on_nudge)
    }

    /// What serves the relay's `dl` conns: Direct Link through the relay
    /// (docs/design/one-connection-model.md §5.1), the same host, scopes and
    /// checks as the listener's, whether or not remote access is on.
    pub fn relay_dl_handler(&self) -> halterio_rpc::DlHandler {
        let remote = self.remote.clone();
        Arc::new(move |_conn: String, frames: halterio_rpc::DlFrames| {
            let remote = remote.clone();
            tokio::spawn(async move { remote.serve_relayed(frames).await });
        })
    }

    /// How this engine reaches other computers through the relay
    /// ([`halterio_rpc::LinkCacheConfig::dl`], `older_apps`).
    pub fn relay_dialer(&self) -> Arc<dyn halterio_rpc::DlDialer> {
        older_apps::relay_dialer(
            &self.remote,
            self.directory_keys.clone(),
            self.workspace.clone(),
        )
    }

    /// The account directory's live keys (what [`Self::relay_dialer`] dials
    /// with). Filled while signed in; tests fill it themselves.
    pub fn directory_keys(&self) -> &account_devices::DirectoryKeys {
        &self.directory_keys
    }

    /// What the device room serves plaintext callers while "Allow older
    /// Halterio apps" is on ([`Self::start_host_relay`]): the full surface,
    /// less what only this computer may manage (its Halterio account
    /// included) or what must never cross the relay.
    pub fn relay_service(&self) -> Arc<dyn RpcService> {
        // IM38: the notification hook runs a command here.
        let service = notify_hook::refuse_over_relay(
        source_control::refuse_merge_over_relay(remote_host::refuse_over_relay(
            simulators::refuse_over_relay(design::refuse_over_relay(
                computer_use::refuse_over_relay(secret_requests::refuse_over_relay(
                    auth_relay::refuse_over_relay(self.rpc_service()),
                )),
            )),
        )));
        // No GitHub repository is made through the relay (T17), and no
        // customization is reached through it (A-05).
        let service = customizations::refuse_over_relay(repo_create::refuse_over_relay(service));
        // Whatever transport serves it, every call is a relay peer's (A-09).
        halterio_rpc::as_caller(halterio_rpc::Caller::Peer, service)
    }

    /// The sessions the sandbox manager serves, as this engine wires them
    /// (for a manager with another edge or link, in tests).
    pub fn cloud_sandbox_sessions(&self) -> Arc<dyn cloud_sandbox::Sessions> {
        Arc::new(cloud_sandbox::wiring::WorkspaceSessions {
            workspace: self.workspace.clone(),
            device_id: self.device_id.clone(),
            scratch_root: self.repos.scratch_root(),
            enforcement: self.sessions.enforcement().clone(),
        })
    }

    pub fn rpc_service(&self) -> Arc<EngineRpc> {
        Arc::new(
            self.build_rpc()
                .with_remote(self.remote.clone())
                .with_peers(self.peers.clone())
                .with_wsl(self.wsl.clone()),
        )
    }

    /// Serve paired devices over Direct Link when the settings say so. The
    /// service they get can't manage remote access itself, and refuses the
    /// local-only surfaces the relay refuses (the scope policy denies them
    /// first).
    pub async fn start_remote_access(&self) {
        // This computer's WSL distros are paired over loopback, so paired
        // devices reach them through it (docs/design/wsl.md §2.9). Devices
        // holding `cloud` also reach its Cloud computers, through a build of
        // the service whose views include them (remote-control.md §5.3a).
        let wrap = |service: Arc<dyn RpcService>| {
            notify_hook::refuse_over_relay(
            source_control::refuse_merge_over_relay(remote_host::refuse_over_relay(
                simulators::refuse_over_relay(design::refuse_over_relay(
                    computer_use::refuse_over_relay(service),
                )),
            )))
        };
        // Signed in, the registry is the account's: a paired device sees and
        // names only the rows of this computer and of the devices it relays
        // in that view (D-01, `direct_link_rows`).
        let fenced = |service, view| {
            direct_link_rows::fence(service, self.device_id.clone(), self.workspace.clone(), view)
        };
        let service = fenced(
            wrap(Arc::new(
                self.build_rpc()
                    .with_pairings(&self.remote)
                    .with_relayed_peers(self.peers.clone()),
            )),
            remote_peers::PeerView::relayed(self.peers.clone()),
        );
        let cloud_service = fenced(
            wrap(Arc::new(
                self.build_rpc()
                    .with_pairings(&self.remote)
                    .with_relayed_cloud_peers(self.peers.clone()),
            )),
            remote_peers::PeerView::relayed_cloud(self.peers.clone()),
        );
        let peers = self.peers.clone();
        let relay: halterio_remote::Relay = Arc::new(move |id: &str| peers.relay_kind(id));
        self.remote
            .attach_relaying(service, Some(cloud_service), Some(relay))
            .await;
        self.peers.start();
        self.follow_host_previews();
        self.start_account_devices();
    }

    /// Signed in, introduce this computer to the account's other devices and
    /// mirror theirs into Direct Link (docs/design/one-connection-model.md
    /// §3). A Cloud runner (one chat's machine) is published by the edge
    /// itself and mirrors nothing. A Cloud computer isn't signed in: with
    /// the vault identity the edge gave it, it mirrors the directory read
    /// only and serves Direct Link through the relay
    /// (`cloud_computer_link.rs`).
    fn start_account_devices(&self) {
        let Some(edge) = self.workspace.edge() else {
            if !runner::is_cloud_platform() && !self.cloud_link.is_running() {
                let link = self.cloud_link.clone();
                let data_dir = self.remote.data_dir().to_path_buf();
                tokio::spawn(async move { link.start_from_disk(&data_dir).await });
            }
            return;
        };
        if runner::is_cloud_platform() {
            return;
        }
        let me = account_devices::Me {
            device_id: self.device_id.clone(),
            name: local_device_name(&self.device_id),
            platform: runner::device_platform(),
        };
        let data_dir = self.remote.data_dir().to_path_buf();
        match account_devices::AccountDevices::with_keys(
            &edge.url,
            edge.token.clone(),
            me,
            &data_dir,
            self.remote.clone(),
            self.peers.clone(),
            self.directory_keys.clone(),
        ) {
            Ok(directory) => {
                let task = directory.spawn(self.workspace.watch_account_devices());
                self.redial_on_approvals(&directory);
                let mut slot = self
                    .account_devices
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some((_, old)) = slot.replace((directory, task)) {
                    old.abort();
                }
            }
            Err(err) => tracing::warn!(error = %err, "account devices: no identity"),
        }
    }

    /// When account lock approvals change (this computer, or another device,
    /// was just approved), forget every peer's dial cooldown, so computers
    /// that turned this one down a minute ago are dialed again now rather
    /// than after their backoff. The task ends with the directory.
    fn redial_on_approvals(&self, directory: &Arc<account_devices::AccountDevices>) {
        let Some(links) = self.links() else {
            return;
        };
        let mut status = crate::remote_host::AccountDirectory::watch_lock(directory.as_ref());
        tokio::spawn(async move {
            let key = |s: &account_devices::lock::LockStatus| {
                let mut ids: Vec<String> =
                    s.approvers.iter().map(|d| d.device_id.clone()).collect();
                ids.sort();
                (s.enabled, s.approved, s.devices, ids)
            };
            let mut last = key(&status.borrow_and_update());
            while status.changed().await.is_ok() {
                let now = key(&status.borrow_and_update());
                if now != last {
                    last = now;
                    links.reset_all_cooldowns();
                }
            }
        });
    }

    /// Open the pages paired computers run (`preview_links`), until this
    /// engine's previews stop.
    fn follow_host_previews(&self) {
        let follow = preview_links::spawn(self.peers.clone(), self.previews.clone());
        let previews = self.previews.clone();
        tokio::spawn(async move {
            previews.stopped().await;
            follow.abort();
        });
    }

    fn build_rpc(&self) -> EngineRpc {
        let mut rpc = EngineRpc::new(
            self.sessions.clone(),
            self.doc_host.clone(),
            self.workspace.clone(),
            self.registry.clone(),
            self.repos.clone(),
            self.workspace_files.clone(),
            self.terminals.clone(),
            self.project_actions.clone(),
            self.change_requests.clone(),
            self.diff_sync.clone(),
            self.uploads.clone(),
            self.agent_accounts.clone(),
            self.workspace_scope,
        )
        .with_auth(self.auth())
        .with_previews(self.previews.clone())
        .with_harness_updates(self.harness_updates.clone())
        .with_viewport_focus(self.viewport_focus.clone())
        .with_automations(self.automations.clone())
        .with_secret_requests(self.secret_requests.clone())
        .with_bot_tasks(self.bot_tasks.clone())
        .with_worktree_env(self.worktree_env.clone())
        .with_customizations(self.customizations.clone())
        .with_keep_awake(self.keep_awake.clone())
        .with_cloud_sandboxes(self.cloud_sandboxes.clone(), self.sandbox_side.clone())
        .with_transcriber(self.transcriber.clone())
        .with_connectors(self.connectors.clone())
        .with_parent_wake(self.parent_wake.clone())
        .with_hive_outcomes(self.hive_outcomes.clone())
        .with_agent_dialogs(self.agent_dialogs.clone())
        .with_continuations(
            self.continuation_target.clone(),
            self.continuation_attempts.clone(),
        )
        .with_ui_settings(self.parent_wake.settings_path().to_path_buf());
        if let Some(links) = self.links() {
            rpc = rpc.with_links(links);
        }
        if let Some(updater) = self.updater() {
            rpc = rpc.with_updater(updater);
        }
        if let Some(importer) = self.local_import.clone() {
            rpc = rpc.with_local_import(importer);
        }
        if let Some(broker) = self.credentials() {
            rpc = rpc.with_credentials(broker);
        }
        rpc
    }

    /// Revoke every account-scoped transport before any slower graceful
    /// draining. Connected sockets remain authorized by their handshake, so
    /// clearing credentials alone is not a security boundary.
    pub fn disconnect_edge(&self) {
        self.previews.stop();
        if let Some(links) = self.links() {
            links.disconnect_all();
        }
        // Direct Link sessions through the relay end with the sign-in too.
        if tokio::runtime::Handle::try_current().is_ok() {
            let remote = self.remote.clone();
            tokio::spawn(async move { remote.disconnect_relayed().await });
        }
        self.doc_host.disconnect_edge();
        self.workspace.disconnect_edge();
    }

    /// Graceful teardown: settle live runs (streaming entries stamped `aborted`),
    /// kill live PTYs, stamp our workspace `lastSeenAt`, and flush every open doc
    /// snapshot.
    /// Attach the Cloud runner's background work (before building the RPC
    /// service / relays).
    pub fn set_cloud(&self, cloud: runner::CloudRunner) {
        *self
            .cloud
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cloud);
    }

    /// The Cloud runner's relay activity counter (`None` on every other device).
    pub fn relay_activity(&self) -> Option<runner::RelayActivity> {
        self.cloud
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|cloud| cloud.activity().clone())
    }

    /// The Cloud runner's credential broker (`None` on every other device).
    pub fn credentials(&self) -> Option<credentials::CredentialBroker> {
        self.cloud
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|cloud| cloud.broker().clone())
    }

    pub async fn shutdown(&self) {
        // Nor what a held boot left waiting.
        self.boot_hold.close();
        // No paired device may start anything while the engine winds down.
        self.remote.stop().await;
        // The account directory's watcher holds the remote host and peers.
        if let Some((_, task)) = self
            .account_devices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
        self.remote.clear_directory();
        self.cloud_link.stop();
        // The distros' engines keep running (and their agents with them).
        self.wsl.stop();
        self.peers.stop();
        self.automations.stop();
        // Stop the runner heartbeat + credential refresher first.
        self.cloud
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        self.previews.shutdown().await;
        self.harness_updates.shutdown().await;
        // A run interruption transitions its chat to Idle, and Idle normally
        // releases the next queued row. Freeze first so quitting never starts
        // recovered work while the engine is being torn down.
        self.doc_host.pause_all_queues();
        // Decided here, from the auth state at the stop, so every way an
        // engine goes down (headless, background, in-process) agrees.
        let auth = self
            .auth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        self.limit_resume.shutdown();
        self.turn_retries.shutdown();
        // Before the sessions go down: a turn the shutdown interrupts is the
        // next boot's to call cut off, not this loop's to call timed out.
        self.goals.shutdown();
        self.hive_outcomes.shutdown().await;
        if let Some(index) = self.doc_host.message_index() {
            index.shutdown();
        }
        if auth.is_some_and(|auth| forgoes_revival(self.workspace_scope, &auth.state())) {
            self.sessions.forgo_revival();
            self.limit_resume.forget_all();
            self.turn_retries.forget_all();
        }
        self.sessions.shutdown().await;
        self.terminals.shutdown();
        self.sessions.stop_activity_projection().await;
        self.agent_accounts.shutdown();
        self.change_requests.shutdown();
        self.session_pull_requests.shutdown();
        self.session_idle.shutdown();
        self.keep_awake.shutdown();
        self.cloud_sandboxes.shutdown();
        self.session_trash.shutdown();
        self.journal_trim.cancel();
        self.parent_wake.shutdown();
        self.hive_pause.shutdown();
        self.hive_upkeep.shutdown();
        // Cancel + await every worker that can reach Edge before flushing: a
        // replaced synced runtime must not keep polling releases or draining
        // the attachment outbox under the old identity after Local boots.
        let wake = self
            .updater_wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(wake) = wake {
            wake.abort();
            let _ = wake.await;
        }
        let updater = self
            .updater
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(updater) = updater {
            updater.shutdown().await;
        }
        self.diff_sync.shutdown().await;
        self.workspace_files.shutdown().await;
        self.spaces_sync.shutdown().await;
        self.doc_host.shutdown_workers().await;
        self.doc_host.flush_all();
        self.workspace.shutdown();
        // Break the sessions ⇄ doc-host retain cycle so the replaced graph can
        // actually be freed once the last handle drops.
        self.sessions.clear_doc_host();
    }
}

pub struct Engine {
    pub config: EngineConfig,
}

/// A fully assembled identity-scoped engine plus the relay handle whose lifetime
/// keeps this device reachable. Used by both the headless server and the headed
/// in-process engine so their production authentication paths cannot diverge.
pub struct EngineRuntime {
    core: EngineCore,
    host_relay: std::sync::Mutex<Option<halterio_rpc::HostRelay>>,
    /// Desktop banners for this engine's sessions (desktop engines only).
    notifier: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// IPC-only lifecycle control owned by `halterio headless`. The regular
/// [`EngineRpc`] deliberately does not expose this method, so a viewport
/// attached to another headed process cannot shut down that process's engine.
struct HeadlessRpc {
    inner: Arc<dyn RpcService>,
    doc_host: DocHost,
    terminals: Terminals,
    idle: Arc<IdleTracker>,
    /// For `nextRunMs` in the idle report.
    automations: Automations,
    stop_tx: tokio::sync::mpsc::UnboundedSender<()>,
    /// A Cloud computer's API keys (`CloudVaultEnroll`).
    registry: Arc<HarnessRegistry>,
    data_dir: PathBuf,
    /// Started by the enrollment too: the account directory and the relay.
    cloud_link: cloud_computer_link::CloudLink,
}

/// When this headless engine was last busy (unix ms): sampled, so a turn
/// that starts and ends between two idle checks still counts.
struct IdleTracker {
    last_busy_ms: std::sync::atomic::AtomicI64,
    /// When waiting agents last held it ([`idle_hold`]): the idle time counts
    /// from the end of their work, but the hold's own limit does not.
    last_held_ms: std::sync::atomic::AtomicI64,
}

/// How often [`IdleTracker`] samples. Fine against a 30-minute idle window.
const IDLE_SAMPLE: std::time::Duration = std::time::Duration::from_secs(15);

fn unix_ms_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl IdleTracker {
    fn start(doc_host: DocHost, terminals: Terminals, automations: Automations) -> Arc<Self> {
        let tracker = Arc::new(Self {
            last_busy_ms: std::sync::atomic::AtomicI64::new(unix_ms_now()),
            last_held_ms: std::sync::atomic::AtomicI64::new(0),
        });
        let weak = Arc::downgrade(&tracker);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(IDLE_SAMPLE);
            loop {
                tick.tick().await;
                let Some(tracker) = weak.upgrade() else { return };
                if doc_host.busy_reason().is_some() {
                    tracker.mark_busy();
                } else {
                    tracker.held(&doc_host, &terminals, &automations);
                }
            }
        });
        tracker
    }

    /// The last turn or terminal activity (unix ms).
    fn last_used(&self, terminals: &Terminals) -> i64 {
        let terminal = terminals
            .last_activity()
            .map(|at| unix_ms_now() - at.elapsed().as_millis() as i64);
        self.last_busy_ms
            .load(std::sync::atomic::Ordering::SeqCst)
            .max(terminal.unwrap_or(0))
    }

    /// Whether an agent between turns still waits for something here.
    fn held(
        &self,
        doc_host: &DocHost,
        terminals: &Terminals,
        automations: &Automations,
    ) -> Option<String> {
        let now = unix_ms_now();
        let why = idle_hold::reason(
            doc_host.background_count(),
            automations.watching(),
            self.last_used(terminals),
            now,
        );
        if why.is_some() {
            self.last_held_ms
                .fetch_max(now, std::sync::atomic::Ordering::SeqCst);
        }
        why
    }

    fn mark_busy(&self) {
        self.last_busy_ms
            .fetch_max(unix_ms_now(), std::sync::atomic::Ordering::SeqCst);
    }

    /// `{"busy":true,"why"}` now, or since when it has been idle: the later
    /// of the last busy sample and the last terminal activity. Either way
    /// with `nextRunMs` when an automation is scheduled here
    /// ([`idle_reply`]).
    fn report(
        &self,
        doc_host: &DocHost,
        terminals: &Terminals,
        automations: &Automations,
    ) -> serde_json::Value {
        let next_run = automations
            .next_scheduled_run()
            .map(|at| at.timestamp_millis());
        if let Some(why) = doc_host.busy_reason() {
            self.mark_busy();
            return idle_reply(Some(why), 0, next_run);
        }
        // A sandbox's engine is busy while a run its host started is alive
        // (docs/design/cloud-sandboxes.md).
        if let Some(why) = cloud_sandbox::busy_reason() {
            self.mark_busy();
            return idle_reply(Some(why), 0, next_run);
        }
        if let Some(why) = self.held(doc_host, terminals, automations) {
            return idle_reply(Some(why), 0, next_run);
        }
        let since = self
            .last_used(terminals)
            .max(self.last_held_ms.load(std::sync::atomic::Ordering::SeqCst))
            .max(cloud_sandbox::last_run_end_ms());
        idle_reply(None, since, next_run)
    }
}

/// `halterio idle --json`'s reply: `{"busy":true,"why"}` or
/// `{"busy":false,"idleSinceMs"}`, plus `nextRunMs` (unix ms) when an
/// automation is scheduled on this engine, so the edge wakes a stopped Cloud
/// computer in time for it (cloud-computer.md, "Automations").
fn idle_reply(
    busy: Option<String>,
    idle_since_ms: i64,
    next_run_ms: Option<i64>,
) -> serde_json::Value {
    let mut reply = match busy {
        Some(why) => serde_json::json!({ "busy": true, "why": why }),
        None => serde_json::json!({ "busy": false, "idleSinceMs": idle_since_ms }),
    };
    if let Some(at) = next_run_ms {
        reply["nextRunMs"] = at.into();
    }
    reply
}

#[async_trait]
impl RpcService for HeadlessRpc {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method == methods::QUIESCE_FOR_SLEEP {
            // Local IPC only (never relayed): a Cloud sleep's last check.
            return RpcReply::value(&match self.doc_host.quiesce_for_sleep().await {
                Ok(()) => serde_json::json!({ "quiesced": true }),
                Err(busy) => serde_json::json!({ "quiesced": false, "busy": busy }),
            });
        }
        if method == methods::IDLE_STATUS {
            // Local IPC only, read-only: the Cloud computer idle check.
            return RpcReply::value(&self.idle.report(
                &self.doc_host,
                &self.terminals,
                &self.automations,
            ));
        }
        if method == methods::CLOUD_VAULT_ENROLL {
            // Local IPC only: the edge giving this Cloud computer API keys.
            let params: computer_vault::EnrollParams = halterio_rpc::parse_params(params)?;
            let device = computer_vault::enroll(&self.registry, &self.data_dir, params)
                .await
                .map_err(|error| RpcError::Failed(error.to_string()))?;
            // From now on a Cloud computer as far as automations go.
            self.automations.set_stops_are_sleeps(true);
            // And on the one connection model: the account's devices reach
            // it with their own keys (a new enrollment replaces the link).
            self.cloud_link.start_from_disk(&self.data_dir).await;
            return RpcReply::value(&serde_json::json!({ "deviceId": device }));
        }
        if method != methods::STOP_ENGINE {
            return self.inner.handle(method, params).await;
        }

        let stop_tx = self.stop_tx.clone();
        // Let the unary success frame reach the client before `Engine::run`
        // aborts the IPC server and drains the runtime.
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let _ = stop_tx.send(());
        });
        RpcReply::value(&serde_json::json!({ "ok": true }))
    }
}

impl EngineRuntime {
    pub fn core(&self) -> &EngineCore {
        &self.core
    }

    pub fn workspace_scope(&self) -> WorkspaceScope {
        self.core.workspace_scope()
    }

    pub fn disconnect_edge(&self) {
        // Revoke remote reachability before graceful draining. Sessions may
        // need time to settle; no authenticated relay RPC may enter during
        // that window after sign-out.
        self.host_relay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        self.core.disconnect_edge();
    }

    pub async fn shutdown(&self) {
        self.stop_notifier();
        self.disconnect_edge();
        self.core.shutdown().await;
    }

    fn stop_notifier(&self) {
        if let Some(task) = self
            .notifier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }
}

impl Drop for EngineRuntime {
    fn drop(&mut self) {
        self.stop_notifier();
        self.host_relay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self { config }
    }

    /// Resolve the shared dev/WorkOS auth configuration for headed and headless
    /// modes. A clean WorkOS boot deliberately avoids probing Edge: signed-out
    /// installations must be able to start locally without network access.
    pub async fn build_auth(config: &EngineConfig) -> Auth {
        // A Cloud runner authenticates with its enrolled key; runner.json
        // wins over every other mode (and never touches session.json).
        match runner::RunnerIdentity::load(&config.data_dir) {
            Ok(Some(identity)) => {
                let auth_config = AuthConfig::new(identity.edge_url(), config.data_dir.clone());
                return Auth::new_runner(auth_config, Arc::new(identity));
            }
            Ok(None) => {}
            Err(err) => tracing::error!(error = %err, "runner identity unusable; ignoring it"),
        }
        let mut auth_config = AuthConfig::new(config.edge_url.clone(), config.data_dir.clone());
        auth_config.workos_client_id = config.workos_client_id.clone();
        if let Ok(base) = std::env::var("HALTERIO_WORKOS_API_BASE")
            && !base.trim().is_empty()
        {
            auth_config.workos_api_base = base;
        }
        auth_config.callback_port = Some(
            std::env::var("HALTERIO_CALLBACK_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(27641),
        );
        if let Some(token) = &config.edge_token {
            auth_config.dev_user_id = token.clone();
        }
        Auth::new(auth_config)
    }

    /// Capture the workspace boundary once, before refresh or sign-in can mutate auth.
    pub fn initial_workspace_scope(auth: &Auth) -> WorkspaceScope {
        if auth.is_runner() {
            // A Cloud runner is always synced for its enrolled {org, user}.
            WorkspaceScope::Synced
        } else if !auth.workos_enabled() {
            WorkspaceScope::Development
        } else if auth.loaded_workos_session()
            && !workspace_choice::stays_local(auth.data_dir())
        {
            WorkspaceScope::Synced
        } else {
            WorkspaceScope::Local
        }
    }

    /// Resolve a profile for the captured scope. A synced session without an
    /// organization returns `None` until onboarding selects one; it never falls
    /// through to the local or development profile.
    pub fn resolve_profile(
        config: &EngineConfig,
        auth: &Auth,
        scope: WorkspaceScope,
    ) -> Result<Option<EngineProfile>, EngineError> {
        match scope {
            WorkspaceScope::Local => EngineProfile::local(&config.data_dir).map(Some),
            WorkspaceScope::Development => {
                let dev_token_org = config
                    .edge_token
                    .as_deref()
                    .and_then(|token| token.split_once('@'))
                    .map(|(_, org)| org.to_string())
                    .filter(|org| !org.is_empty());
                let org_id = dev_token_org
                    .or(config.org_id.clone())
                    .unwrap_or_else(|| env_or("HALTERIO_ORG_ID", DEFAULT_ORG_ID));
                let user_id = auth
                    .user_id()
                    .unwrap_or_else(|| env_or("HALTERIO_USER_ID", DEFAULT_USER_ID));
                Ok(Some(EngineProfile::development(
                    &config.data_dir,
                    &org_id,
                    &user_id,
                )))
            }
            WorkspaceScope::Synced => {
                let state = auth.state();
                let Some(user) = state.user() else {
                    return Err(EngineError::Other(
                        "captured synced session no longer exposes its user identity".into(),
                    ));
                };
                let Some(org_id) = state.org_id() else {
                    return Ok(None);
                };
                Ok(Some(EngineProfile::synced(
                    &config.data_dir,
                    org_id,
                    &user.id,
                )))
            }
        }
    }

    /// Resolve the one-shot identity served before profile stores are available.
    pub fn engine_info(
        config: &EngineConfig,
        workspace_scope: WorkspaceScope,
    ) -> Result<EngineInfo, EngineError> {
        halterio_rpc::private_fs::secure_data_dir(&config.data_dir)?;
        Ok(EngineInfo {
            device_id: load_or_create_device_id(&config.data_dir)?,
            workspace_scope,
            version: Some(env!("CARGO_PKG_VERSION").into()),
            cursor_sdk_version: Some(halterio_harness::CursorHarness::sdk_version().into()),
            capabilities: {
                let mut capabilities = halterio_proto::capabilities::current();
                if desktop_notify::enabled() {
                    capabilities
                        .push(halterio_proto::capabilities::DESKTOP_NOTIFICATIONS_V1.to_string());
                }
                // Every assembled engine has a remote-access host.
                capabilities.push(halterio_proto::capabilities::REMOTE_LINK_V1.to_string());
                // And account lock, which goes through the same host.
                capabilities.push(halterio_proto::capabilities::ACCOUNT_LOCK_V1.to_string());
                // Halterio: and customizations (docs/customizations.md).
                capabilities.push(halterio_proto::capabilities::CUSTOMIZATIONS_V1.to_string());
                capabilities
            },
        })
    }

    /// Open one already-resolved profile. Synced profiles always keep their
    /// Edge supervisors alive; temporary token or network failures are runtime
    /// states, not a reason to permanently assemble an offline engine.
    pub async fn assemble_runtime(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
    ) -> anyhow::Result<EngineRuntime> {
        Self::assemble_runtime_inner(config, auth, profile, None).await
    }

    /// Like [`Self::assemble_runtime`], but against an [`InstanceLock`] the
    /// caller already holds on the profile's device root (headed bootstrap
    /// acquires it before binding IPC).
    pub async fn assemble_runtime_with_lock(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
        lock: InstanceLock,
    ) -> anyhow::Result<EngineRuntime> {
        Self::assemble_runtime_inner(config, auth, profile, Some(lock)).await
    }

    async fn assemble_runtime_inner(
        config: &EngineConfig,
        auth: Auth,
        profile: EngineProfile,
        lock: Option<InstanceLock>,
    ) -> anyhow::Result<EngineRuntime> {
        let edge_enabled = match profile.scope() {
            WorkspaceScope::Local => false,
            WorkspaceScope::Synced => {
                // Validate the persisted session in the BACKGROUND: the probe
                // still transitions auth to SignedOut on definitive revocation
                // (and warms the single-flight refresh every first dial waits
                // on), but assembly — and the viewport blocked on it — no
                // longer stalls on a WorkOS round trip that can take seconds
                // on a bad link. Everything shown at boot is local anyway.
                let auth_probe = auth.clone();
                tokio::spawn(async move {
                    let _ = auth_probe.access_token().await;
                });
                true
            }
            // Dev Auth always exposes `dev_user_id` as its synthetic access
            // token, including when WorkOS was merely disabled with
            // HALTERIO_WORKOS_CLIENT_ID="". Only an explicitly configured,
            // non-empty bearer opts this runtime into Edge rooms and relays.
            WorkspaceScope::Development => config
                .edge_token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty()),
        };
        if edge_enabled {
            // OS network-path events (macOS NWPathMonitor): the instant the
            // path returns every parked reconnect backoff redials, and while
            // the OS says there is no path the dial loops park instead of
            // burning attempts. No-op on platforms without a monitor.
            halterio_sync::net_path::spawn_path_monitor();
        }
        let device_id = load_or_create_device_id(profile.device_root())?;
        let edge = edge_enabled.then(|| {
            EdgeConfig::new(config.edge_url.clone(), Arc::new(auth.clone())).with_device(device_id)
        });

        let preview_org = profile.org_id().to_string();
        let device_root = profile.device_root().to_path_buf();
        let core = match lock {
            Some(lock) => EngineCore::assemble_with_profile_locked(
                profile,
                Arc::new(default_registry()),
                config.default_harness,
                edge.clone(),
                lock,
            )?,
            None => EngineCore::assemble_with_profile(
                profile,
                Arc::new(default_registry()),
                config.default_harness,
                edge.clone(),
            )?,
        };
        core.set_auth(auth.clone());
        // Agents' commits credit Halterio (always on Cloud, else per the
        // device's setting).
        core.registry
            .set_commit_credit(Arc::new(commit_credit::CommitCredit::open(
                &config.data_dir,
                runner::is_cloud_platform(),
            )));
        // Cloud runner: the credential broker fills agent spawns' env (and
        // backs ListGithubRepos / CloneRepo); the heartbeat feeds idle sleep.
        // Attached before the host relay so relayed RPCs see the broker.
        if let Some(identity) = auth.runner_identity() {
            let tokens: Arc<dyn halterio_rpc::TokenSource> = Arc::new(auth.clone());
            let broker = credentials::CredentialBroker::new(
                credentials::BrokerConfig::detect(&device_root),
                identity.clone(),
                tokens.clone(),
            );
            core.registry.set_run_environment(Arc::new(broker.clone()));
            broker.start();
            let sessions = core.sessions.clone();
            let activity = runner::RelayActivity::default();
            let heartbeat = runner::spawn_heartbeat(
                identity.edge_url(),
                tokens,
                Arc::new(move || sessions.active_count()),
                activity.clone(),
                runner::HEARTBEAT_INTERVAL,
            );
            // A session machine can stop without warning (a provider
            // auto-stop, a crash) after accepting a send: the message is in
            // its chat's room, but the nudge that said so is spent. Look at
            // every chat it hosts once the registry has synced.
            if runner::session().is_some()
                && let Err(err) = core.doc_host.enqueue_wakeup("*")
            {
                tracing::warn!(error = %err, "runner: couldn't schedule the hosted chats' reconcile");
            }
            // Check the session's project out. Runs dispatched meanwhile
            // show the setup steps live and start once it is done
            // (`runner::setup_pending`).
            if let Some(session) = runner::session()
                && session.repo.is_some()
            {
                runner::begin_setup();
                let broker = broker.clone();
                tokio::spawn(async move {
                    if let Err(err) = runner::prepare_checkout(session, Some(&broker)).await {
                        // Runs still start (in the parent folder), so the
                        // agent and the user see the failure in the chat.
                        tracing::error!(error = %err, "runner: session checkout failed");
                    }
                });
            }
            core.set_cloud(runner::CloudRunner::new(broker, activity, heartbeat));
        } else if let Some(identity) = computer_vault::load(&device_root) {
            // A Cloud computer the edge gave a vault identity: API keys for
            // runs with no sign-in of the machine's own.
            computer_vault::attach(&core.registry, &device_root, identity);
            // Only the edge stops it (idle sleep): times missed meanwhile
            // were missed asleep, not with Halterio off.
            core.automations.set_stops_are_sleeps(true);
        }
        let preview_workspace = core.workspace.clone();
        let preview_device = core.device_id.clone();
        let projects = Arc::new(move || {
            preview_workspace
                .read_chats()
                .unwrap_or_default()
                .into_iter()
                .filter(|chat| chat.device_id == preview_device)
                .filter_map(|chat| chat.cwd.map(std::path::PathBuf::from))
                .collect()
        });
        let preview_signaling = edge_enabled.then(|| halterio_preview::signaling::Config {
            edge_url: config.edge_url.clone(),
            org_id: preview_org,
            tokens: Arc::new(auth.clone()),
        });
        core.previews.start(projects, preview_signaling).await;
        // Release checker: polls {edge}/releases hourly (wall clock); headless
        // installs with HALTERIO_AUTO_UPDATE=1 apply + restart themselves — gated
        // on quiescence so a restart never lands under a live run or a program
        // running in a terminal (a shell idle at its prompt doesn't count).
        // Spawned for every install: application updates must not depend on
        // workspace sync being enabled — the feed is the public release feed
        // (served without authentication), not an edge feature.
        let quiescent: halterio_update::QuiescentCheck = {
            let sessions = core.sessions.clone();
            let terminals = core.terminals.clone();
            Arc::new(move || !sessions.any_active() && !terminals.any_running_program())
        };
        let updater = halterio_update::Updater::spawn(config.edge_url.clone(), Some(quiescent));
        if let Some(mut token_changes) = edge.as_ref().and_then(EdgeConfig::token_changes) {
            let updater_for_tokens = updater.clone();
            let wake = tokio::spawn(async move {
                while token_changes.changed().await.is_ok() {
                    updater_for_tokens.check_now();
                }
            });
            core.set_updater_wake(wake);
        }
        core.set_updater(updater);
        tracing::info!(device_id = %core.device_id, "engine core assembled");
        // Managed ACP adapters install in the background at boot (agents
        // whose CLI is present but whose adapter isn't yet), so a first chat
        // never waits on — or dies inside — an npm run.
        // Not on a Cloud device: it registers only Codex + Claude Code, and
        // a sandbox's lazy CLI shims install themselves when merely probed.
        if !runner::is_cloud_platform() {
            halterio_harness::acp::prewarm_managed_adapters();
        }

        let host_relay = edge.as_ref().map(|edge| {
            let mut link_config =
                halterio_rpc::LinkCacheConfig::new(edge.url.clone(), Arc::new(auth.clone()));
            // Registry-dark dial gate: devices with no recent presence fail
            // fast with zero dials; presence returning un-parks them (the
            // peer-alive hook below clears any cooldown at the same moment).
            let workspace_for_liveness = core.workspace.clone();
            link_config.liveness = Some(Arc::new(move |device_id: &str| {
                workspace_for_liveness.peer_liveness(device_id)
            }));
            link_config.dl = Some(core.relay_dialer());
            let links = halterio_rpc::LinkCache::new(link_config);
            let links_for_presence = links.clone();
            core.workspace
                .set_peer_alive_hook(Arc::new(move |device_id: &str| {
                    links_for_presence.reset_cooldown(device_id);
                }));
            core.set_links(links);
            core.start_host_relay(&edge.url)
        });

        let notifier = desktop_notify::enabled()
            .then(|| desktop_notify::spawn(&core, config.data_dir.clone()));
        // Automations run on the device that owns them: every device,
        // the Cloud computer included, but never a per-chat Cloud runner.
        if automations::runs_on_platform(&runner::device_platform()) {
            // A held boot starts them once the person says so (`boot_hold`).
            let automations = core.automations.clone();
            core.boot_hold.when_released(move || automations.start());
            // Halterio bot tasks run where automations do.
            core.start_bot_tasks();
            // H14: a bug's notes are tidied on its host, like its timers.
            let upkeep = core.hive_upkeep.clone();
            core.boot_hold.when_released(move || upkeep.start());
            // H20: and so is its outcome measured.
            let outcomes = core.hive_outcomes.clone();
            core.boot_hold.when_released(move || outcomes.start());
        }
        // Cloud sandboxes: the person's sign-in for the edge, runs a restart
        // left live, and deletes with archived sessions.
        core.start_cloud_sandboxes();
        // Last, so paired devices see the same fully wired service IPC does.
        core.start_remote_access().await;
        // WSL distros the user turned on: their engines pair as hosts of
        // `peers`, which start_remote_access just started.
        let (wsl, edge_url) = (core.wsl.clone(), config.edge_url.clone());
        core.boot_hold.when_released(move || wsl.start(&edge_url));
        Ok(EngineRuntime {
            core,
            host_relay: std::sync::Mutex::new(host_relay),
            notifier: std::sync::Mutex::new(notifier),
        })
    }

    /// Run until ctrl-c: auth (dev or WorkOS), sessions engine + doc host + command
    /// executor, IPC server, and — when edge+auth are ready — the device-room host
    /// relay + peer link cache (targetDeviceId routing).
    pub async fn run(self) -> anyhow::Result<()> {
        let mut config = self.config;
        tracing::info!(data_dir = %config.data_dir.display(), "engine starting");

        halterio_rpc::private_fs::secure_data_dir(&config.data_dir)?;
        // Cloud runner: runner.json wins; else HALTERIO_RUNNER_ENROLL enrolls
        // first (retrying network failures; a rejected code is fatal).
        if let Some(identity) = runner::bootstrap(&config.data_dir, &config.edge_url).await? {
            if identity.edge_url() != config.edge_url.trim_end_matches('/') {
                tracing::info!(edge = %identity.edge_url(), "runner: using the edge this device enrolled with");
                config.edge_url = identity.edge_url().to_string();
            }
            tracing::info!(device = %identity.device_id(), org = %identity.org_id(),
                platform = %runner::device_platform(), "runner: Cloud device mode");
            // A session machine: its project (from the provisioning env, or
            // persisted from a previous boot).
            let session = runner::CloudSession::resolve(&config.data_dir);
            if let Some(session) = &session {
                tracing::info!(chat = %session.chat_id, account = %session.account,
                    "runner: Cloud session machine");
            }
            runner::set_session(session);
        }
        let auth = Self::build_auth(&config).await;
        let mut auth_state = auth.watch_state();
        let workspace_scope = Self::initial_workspace_scope(&auth);
        let mut profile = Self::resolve_profile(&config, &auth, workspace_scope)?;
        let _refresh_loop = auth.spawn_refresh_loop();

        // A captured cloud session without an organization must finish onboarding
        // before its profile can open. A clean signed-out install is local and never
        // enters the terminal sign-in flow.
        if workspace_scope == WorkspaceScope::Synced && profile.is_none() {
            terminal_sign_in(&auth).await?;
            profile = Self::resolve_profile(&config, &auth, workspace_scope)?;
        }
        let profile = profile
            .ok_or_else(|| EngineError::Other("synced workspace profile is not ready".into()))?;

        let runtime = Self::assemble_runtime(&config, auth, profile).await?;
        // The desktop app or `halterio update` may install a newer binary under
        // a running service; restart into it once no run or terminal is live.
        if let Some(updater) = runtime.core().updater() {
            updater.restart_when_superseded();
        }

        // A daemon exists to serve this port, so a bind failure is fatal here —
        // unlike the headed app, which can still work over its in-process
        // transport (see `serve_ipc`).
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
        let service: Arc<dyn RpcService> = Arc::new(HeadlessRpc {
            inner: runtime.core().rpc_service(),
            doc_host: runtime.core().doc_host.clone(),
            terminals: runtime.core().terminals.clone(),
            idle: IdleTracker::start(
                runtime.core().doc_host.clone(),
                runtime.core().terminals.clone(),
                runtime.core().automations.clone(),
            ),
            automations: runtime.core().automations.clone(),
            stop_tx,
            registry: runtime.core().registry.clone(),
            data_dir: config.data_dir.clone(),
            cloud_link: runtime.core().cloud_link.clone(),
        });
        let server = serve_ipc(config.ipc_port, &config.data_dir, service).await?;
        // Only a port this process actually serves goes to agents: the
        // injected MCP server must dial back into THIS engine.
        runtime.core().sessions.set_ipc_port(config.ipc_port);
        runtime.core().previews.reserve_port(config.ipc_port);
        runtime
            .core()
            .sessions
            // Halterio: the agent-scoped token, never the full one.
            .set_ipc_token_file(halterio_rpc::ipc_auth::agent_token_path(&config.data_dir));

        tokio::select! {
            result = shutdown_signal() => result?,
            requested = stop_rx.recv() => {
                if requested.is_some() {
                    tracing::info!("headless shutdown requested over IPC");
                }
            }
            _ = wait_for_signed_out(&mut auth_state), if workspace_scope == WorkspaceScope::Synced => {
                // Edge transports observe the same auth signal and close at
                // once. Leave a brief reply window for a SignOut RPC before
                // the localhost server itself is aborted.
                runtime.disconnect_edge();
                tracing::info!("headless authentication revoked; stopping synced runtime");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
        tracing::info!("shutting down");
        server.abort();
        // No token refresh mid-exchange when the next engine takes over the
        // session file (a refresh token is single-use).
        runtime
            .core()
            .auth()
            .quiesce_refresh(std::time::Duration::from_secs(10))
            .await;
        runtime.shutdown().await;
        Ok(())
    }
}

/// Whether a stopping engine's cut-off turns stay ended rather than revive on
/// the next boot ([`EngineCore::shutdown`] asks): a synced engine whose
/// account is signed out by the time it stops, whichever stop reached it
/// first — the auth watcher, or the app's StopEngine right after its SignOut.
/// Sign-out is the user ending the session, like a Stop. A local engine is
/// signed out as a matter of course.
pub(crate) fn forgoes_revival(scope: WorkspaceScope, auth: &AuthState) -> bool {
    scope == WorkspaceScope::Synced && matches!(auth, AuthState::SignedOut)
}

async fn wait_for_signed_out(state: &mut tokio::sync::watch::Receiver<AuthState>) {
    loop {
        if matches!(&*state.borrow(), AuthState::SignedOut) {
            return;
        }
        if state.changed().await.is_err() {
            return;
        }
    }
}

/// Ctrl-C or SIGTERM. systemd/launchd stop (and the auto-updater's service
/// restart) deliver SIGTERM — without catching it the daemon dies mid-write
/// and every stop takes the crash-recovery path instead of the graceful drain.
async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = sigterm.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

/// Serve the typed RPC on the localhost IPC port.
///
/// Both engines call this: the headless daemon, and the headed app's embedded
/// engine. That second case is the point — an embedded engine that keeps the
/// port to itself forces anyone wanting a second viewport (the terminal app) to
/// stop the desktop app, start a daemon, and start it again in the right order.
/// Serving here means any viewport can just attach.
///
/// Localhost only, exactly as before: this widens *which process* can serve the
/// port, not who can reach it.
///
/// Every call mints a fresh bearer at `{data_dir}/ipc/ipc-token` (0600) that each
/// handshake must present ([`halterio_rpc::ipc_auth`]); viewports, the CLI and
/// `halterio mcp` read it at dial time. The caller owns `data_dir` (it holds the
/// [`InstanceLock`]), so rotating the file before binding cannot strand
/// another engine's clients — and a client that sees the port open always
/// finds the new token already published.
pub async fn serve_ipc(
    port: u16,
    data_dir: &Path,
    service: std::sync::Arc<dyn halterio_rpc::RpcService>,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    let token = halterio_rpc::ipc_auth::issue_token(data_dir)?;
    // Halterio: agents' MCP servers get a token of their own, so the engine
    // knows an agent's call from the app's (customizations' approvals).
    let agent = halterio_rpc::ipc_auth::issue_agent_token(data_dir)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!(port, "IPC server listening");
    Ok(tokio::spawn(halterio_rpc::serve_ws_listener_scoped(
        listener,
        service,
        token,
        Some(agent),
    )))
}

/// Block until the WorkOS session is signed in AND org-scoped. On a TTY, print the
/// headless (paste-code) sign-in URL, read the pasted `state.code` from stdin, and
/// run workspace onboarding (create / auto-join / numbered picker). Off a TTY this
/// errors immediately — a daemon under systemd/launchd must load the session that
/// `halterio login` persisted, never wait on a prompt nobody can see.
pub async fn terminal_sign_in(auth: &Auth) -> Result<(), EngineError> {
    use std::io::IsTerminal;
    let interactive = std::io::stdin().is_terminal();
    let mut state_rx = auth.watch_state();
    let mut stdin_reader: Option<tokio::task::JoinHandle<()>> = None;
    let mut org_reader: Option<tokio::task::JoinHandle<()>> = None;
    loop {
        let state = state_rx.borrow().clone();
        match state {
            AuthState::SignedIn { user, org_id } => {
                tracing::info!(email = %user.email, org = org_id.as_deref().unwrap_or("<none>"),
                    "auth: session ready");
                break;
            }
            AuthState::NeedsOrganization { user } => {
                if !interactive {
                    // No reader tasks have been spawned on this path (both spawns
                    // are TTY-gated), so an early return leaks nothing.
                    return Err(EngineError::Other(format!(
                        "signed in as {} but no workspace is selected — run `halterio login` on this machine to pick one",
                        user.email
                    )));
                }
                if org_reader.is_none() {
                    // Workspace onboarding on the TTY (old halterio's
                    // `backend login` flow): create if none, auto-join a
                    // single membership, numbered picker otherwise.
                    println!("Signed in as {}.", user.email);
                    org_reader = Some(tokio::spawn(run_org_onboarding(auth.clone())));
                }
            }
            AuthState::SignedOut => {
                if !interactive {
                    return Err(EngineError::Other(
                        "not signed in — run `halterio login` on this machine first".into(),
                    ));
                }
                if stdin_reader.is_none() {
                    let url = auth.start_headless_sign_in();
                    println!("Sign in to Halterio:\n\n  {url}\n");
                    println!("Then paste the code shown in the browser here and press enter.");
                    let auth = auth.clone();
                    stdin_reader = Some(tokio::spawn(async move {
                        loop {
                            let Some(line) = read_stdin_line().await else {
                                return;
                            };
                            let pasted = line.trim();
                            if pasted.is_empty() {
                                continue;
                            }
                            match auth.complete_sign_in(pasted).await {
                                Ok(()) => return,
                                Err(err) => println!("Sign-in failed: {err}"),
                            }
                        }
                    }));
                }
            }
        }
        if state_rx.changed().await.is_err() {
            break;
        }
    }
    if let Some(reader) = stdin_reader {
        reader.abort();
    }
    if let Some(reader) = org_reader {
        reader.abort();
    }
    Ok(())
}

/// One line from stdin (blocking read off the runtime). `None` = stdin closed.
async fn read_stdin_line() -> Option<String> {
    tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None, // EOF / error
            Ok(_) => Some(line),
        }
    })
    .await
    .ok()
    .flatten()
}

/// TTY workspace onboarding for an org-less session (ports old halterio's
/// `backend login` flow): no memberships → prompt a name and create; exactly
/// one → auto-join; several → numbered picker. Success flips the auth state to
/// `SignedIn`, which ends [`wait_for_sign_in`]'s wait (and aborts this task).
async fn run_org_onboarding(auth: Auth) {
    let orgs = match auth.list_orgs().await {
        Ok(orgs) => orgs,
        Err(err) => {
            println!(
                "Could not list workspaces ({err}) — create or select one from the Halterio UI to continue."
            );
            return;
        }
    };
    match orgs.len() {
        0 => {
            println!("No workspaces yet — name your new workspace and press enter:");
            loop {
                let Some(line) = read_stdin_line().await else {
                    return;
                };
                let name = line.trim();
                if name.is_empty() {
                    continue;
                }
                match auth.create_org(name).await {
                    Ok(()) => return,
                    Err(err) => println!("Creating workspace failed: {err}"),
                }
            }
        }
        1 => {
            let only = &orgs[0];
            println!("Joining workspace \"{}\"…", only.name);
            if let Err(err) = auth.select_org(&only.organization_id).await {
                println!("Joining workspace failed: {err}");
            }
        }
        _ => {
            println!("\nYour workspaces:");
            for (index, org) in orgs.iter().enumerate() {
                println!("  {}. {}", index + 1, org.name);
            }
            println!("Pick a workspace [1-{}]:", orgs.len());
            loop {
                let Some(line) = read_stdin_line().await else {
                    return;
                };
                let choice = line
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|index| orgs.get(index));
                let Some(org) = choice else {
                    println!("Pick a workspace [1-{}]:", orgs.len());
                    continue;
                };
                match auth.select_org(&org.organization_id).await {
                    Ok(()) => return,
                    Err(err) => println!("Joining workspace failed: {err}"),
                }
            }
        }
    }
}

/// Best-effort human name for this device's registry row.
fn local_device_name(device_id: &str) -> String {
    select_local_device_name(
        [
            std::env::var("HALTERIO_DEVICE_NAME").ok(),
            native_friendly_device_name(),
            std::env::var("HOSTNAME").ok(),
            gethostname::gethostname().into_string().ok(),
            std::fs::read_to_string("/etc/hostname").ok(),
        ],
        device_id,
        std::env::consts::OS,
    )
}

fn select_local_device_name(
    candidates: impl IntoIterator<Item = Option<String>>,
    device_id: &str,
    platform: &str,
) -> String {
    candidates
        .into_iter()
        .flatten()
        .map(|name| name.trim().to_string())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| {
            let platform = match platform {
                "macos" => "macOS",
                "windows" => "Windows",
                "linux" => "Linux",
                _ => "Local",
            };
            let short_id: String = device_id.chars().take(8).collect();
            format!("{platform} device {short_id}")
        })
}

#[cfg(target_os = "macos")]
fn native_friendly_device_name() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn native_friendly_device_name() -> Option<String> {
    #[cfg(target_os = "windows")]
    return std::env::var("COMPUTERNAME").ok();

    #[cfg(not(target_os = "windows"))]
    None
}

#[cfg(all(test, windows))]
mod identity_lock_retry_tests {
    use super::*;

    /// A concurrent holder of the lock file (share_mode(0)) fails the open
    /// with ERROR_SHARING_VIOLATION, which Rust reports as
    /// ErrorKind::Uncategorized, not PermissionDenied. acquire must retry
    /// through that error until the holder releases; before the fix the
    /// retry loop never matched it and startup failed outright.
    #[test]
    fn acquire_retries_through_sharing_violations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device-id.lock");

        // Hold the file exclusively for 50ms, then release. The retry loop
        // has a 200 x 5ms budget, so the timing is comfortable.
        {
            use std::os::windows::fs::OpenOptionsExt;
            let holder = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(&path)
                .unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                drop(holder);
            });
        }

        let lock = DeviceIdentityLock::acquire(dir.path());
        assert!(
            lock.is_ok(),
            "acquire did not retry through the sharing violation"
        );
    }
}

#[cfg(test)]
mod device_name_tests {
    use super::select_local_device_name;

    fn name(candidates: &[Option<&str>], device_id: &str, platform: &str) -> String {
        select_local_device_name(
            candidates
                .iter()
                .map(|candidate| candidate.map(str::to_string)),
            device_id,
            platform,
        )
    }

    #[test]
    fn explicit_override_wins_and_is_trimmed() {
        assert_eq!(
            name(
                &[Some("  Studio Mac  "), Some("system-host")],
                "17bc0aa2-rest",
                "macos"
            ),
            "Studio Mac"
        );
    }

    #[test]
    fn native_friendly_name_wins_over_hostnames() {
        assert_eq!(
            name(
                &[
                    None,
                    Some("MacBook Pro de Jose"),
                    None,
                    Some("MacBook-Pro.local"),
                ],
                "17bc0aa2-rest",
                "macos"
            ),
            "MacBook Pro de Jose"
        );
    }

    #[test]
    fn windows_computer_name_is_used_when_present() {
        assert_eq!(
            name(
                &[None, Some("DESKTOP-123"), Some("shell-host")],
                "17bc0aa2-rest",
                "windows"
            ),
            "DESKTOP-123"
        );
    }

    #[test]
    fn blank_candidates_are_ignored() {
        assert_eq!(
            name(
                &[Some("  "), None, Some("\n"), Some("linux-box")],
                "17bc0aa2-rest",
                "linux"
            ),
            "linux-box"
        );
    }

    #[test]
    fn final_fallback_is_platform_specific_and_distinct() {
        assert_eq!(
            name(&[None, Some(" ")], "17bc0aa2-rest", "linux"),
            "Linux device 17bc0aa2"
        );
    }
}

/// Trimmed env var or the given default.
fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Stable per-installation device id, persisted at `{data_dir}/device-id`.
fn load_or_create_device_id(data_dir: &Path) -> Result<String, EngineError> {
    halterio_rpc::private_fs::create_private_dir_all(data_dir)?;
    // EngineInfo is resolved before the lifetime InstanceLock is acquired, so
    // identity creation and legacy repair need their own short critical section.
    // The OS releases this lock after a crash; unlike a create_new lockfile it
    // cannot strand an installation permanently.
    let _identity_lock = DeviceIdentityLock::acquire(data_dir)?;
    let path = data_dir.join("device-id");
    let recovering_empty = match std::fs::read_to_string(&path) {
        Ok(id) if !id.trim().is_empty() => return Ok(id.trim().to_string()),
        // Older releases used truncate+write. A crash between those operations
        // left a zero-byte file that is safe to replace with a fresh identity.
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };

    let id = new_id();
    let temp_path = data_dir.join(format!(
        ".device-id.tmp-{}-{}",
        std::process::id(),
        new_id()
    ));
    let write_result = (|| -> Result<(), EngineError> {
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp.write_all(id.as_bytes())?;
        temp.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    // Fresh installs use create-if-absent. Legacy empty files need an atomic
    // same-directory replacement on Unix; the Windows fallback runs under the
    // identity lock and remains recoverable if interrupted.
    let publish_result = if recovering_empty {
        match std::fs::read_to_string(&path) {
            Ok(id) if !id.trim().is_empty() => {
                let _ = std::fs::remove_file(&temp_path);
                return Ok(id.trim().to_string());
            }
            Ok(_) => replace_empty_device_id(&temp_path, &path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::hard_link(&temp_path, &path)
            }
            Err(err) => Err(err),
        }
    } else {
        std::fs::hard_link(&temp_path, &path)
    };
    let _ = std::fs::remove_file(&temp_path);
    match publish_result {
        Ok(()) => Ok(id),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let winner = std::fs::read_to_string(&path)?;
            if winner.trim().is_empty() {
                Err(EngineError::Other(format!(
                    "invalid device identity {}: file is empty",
                    path.display()
                )))
            } else {
                Ok(winner.trim().to_string())
            }
        }
        Err(err) => Err(err.into()),
    }
}

struct DeviceIdentityLock {
    _file: std::fs::File,
}

impl DeviceIdentityLock {
    fn acquire(data_dir: &Path) -> Result<Self, EngineError> {
        let path = data_dir.join("device-id.lock");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
            let mut retries = 200;
            let file = loop {
                match options.open(&path) {
                    Ok(file) => break file,
                    // share_mode(0) means a concurrent holder fails the open
                    // with ERROR_SHARING_VIOLATION (raw os error 32), which
                    // Rust maps to ErrorKind::Uncategorized, not
                    // PermissionDenied. Retry through both.
                    Err(err)
                        if (err.raw_os_error()
                            == Some(
                                windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32,
                            )
                            || err.kind() == std::io::ErrorKind::PermissionDenied)
                            && retries > 0 =>
                    {
                        retries -= 1;
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(err) => return Err(err.into()),
                }
            };
            return Ok(Self { _file: file });
        }

        #[cfg(not(windows))]
        let file = options.open(&path)?;

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            loop {
                if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
                    break;
                }
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EINTR) {
                    return Err(err.into());
                }
            }
        }

        #[cfg(not(windows))]
        Ok(Self { _file: file })
    }
}

fn replace_empty_device_id(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::rename(temp_path, path)
    }
    #[cfg(not(unix))]
    {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        std::fs::hard_link(temp_path, path)
    }
}

#[cfg(test)]
mod revival_tests {
    use super::*;

    #[test]
    fn only_a_signed_out_synced_engine_forgoes_revival() {
        assert!(forgoes_revival(
            WorkspaceScope::Synced,
            &AuthState::SignedOut
        ));
        let user = AuthUser {
            id: "u".into(),
            email: "u@example.com".into(),
            name: None,
        };
        assert!(!forgoes_revival(
            WorkspaceScope::Synced,
            &AuthState::SignedIn {
                user: user.clone(),
                org_id: Some("o".into()),
            }
        ));
        assert!(!forgoes_revival(
            WorkspaceScope::Synced,
            &AuthState::NeedsOrganization { user }
        ));
        for scope in [WorkspaceScope::Local, WorkspaceScope::Development] {
            assert!(!forgoes_revival(scope, &AuthState::SignedOut));
        }
    }
}

#[cfg(test)]
mod idle_report_tests {
    use super::idle_reply;

    #[test]
    fn the_idle_report_carries_the_next_automation_run() {
        assert_eq!(
            idle_reply(None, 1_000, Some(5_000)),
            serde_json::json!({ "busy": false, "idleSinceMs": 1_000, "nextRunMs": 5_000 })
        );
        assert_eq!(
            idle_reply(Some("a turn".into()), 0, Some(5_000)),
            serde_json::json!({ "busy": true, "why": "a turn", "nextRunMs": 5_000 })
        );
        // Nothing scheduled: the report an older edge already reads.
        assert_eq!(
            idle_reply(None, 1_000, None),
            serde_json::json!({ "busy": false, "idleSinceMs": 1_000 })
        );
    }
}
