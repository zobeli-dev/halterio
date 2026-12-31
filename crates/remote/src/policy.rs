//! What a paired device may call (design §5.3).
//!
//! Every RPC method has exactly one [`Rule`] in [`RULES`]: the [`Scope`] a
//! paired device needs to call it, or [`Rule::LocalOnly`]. A method missing
//! from the table is denied, and a test fails until someone classifies it, so
//! new RPCs stay out of reach of remotes by default.
//!
//! The scopes describe intent, not isolation: an agent a `drive` device starts
//! can run commands too. They keep a phone that approves prompts from also
//! reading `.env` or opening a shell by accident or theft.

use std::collections::HashMap;
use std::fmt;
use std::sync::LazyLock;

use halterio_rpc::methods;
use serde::{Deserialize, Serialize};

/// One permission a paired device can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Read sessions, transcripts, status and diff stats.
    Observe,
    /// Start and steer agents.
    Drive,
    /// Read code changes and pull requests, and comment on them.
    Review,
    /// Read and change files, refs and worktrees; run project actions.
    Workspace,
    /// Open and drive shells.
    Terminal,
    /// Configure the device: harnesses, agent logins, updates, settings.
    Admin,
    /// Start Cloud sessions and start and stop Cloud computers, which the
    /// person's cloud provider bills them for, and reach the host's own Cloud computers through it
    /// (design §5.3a). The host's other scopes still bound what a call does
    /// there.
    Cloud,
}

impl Scope {
    pub const EVERY: [Scope; 7] = [
        Scope::Observe,
        Scope::Drive,
        Scope::Review,
        Scope::Workspace,
        Scope::Terminal,
        Scope::Admin,
        Scope::Cloud,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Scope::Observe => "observe",
            Scope::Drive => "drive",
            Scope::Review => "review",
            Scope::Workspace => "workspace",
            Scope::Terminal => "terminal",
            Scope::Admin => "admin",
            Scope::Cloud => "cloud",
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A set of [`Scope`]s. Serializes as a list of names.
#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "Vec<Scope>", into = "Vec<Scope>")]
pub struct Scopes(u8);

impl Scopes {
    pub const NONE: Scopes = Scopes(0);

    /// What a phone is offered when it pairs: `observe + drive + review`.
    pub fn phone() -> Scopes {
        [Scope::Observe, Scope::Drive, Scope::Review]
            .into_iter()
            .collect()
    }

    /// What a computer is offered when it pairs: the phone's scopes plus
    /// `workspace`. `terminal`, `admin` and `cloud` are always opt-in.
    pub fn computer() -> Scopes {
        Scopes::phone().with(Scope::Workspace)
    }

    pub fn contains(self, scope: Scope) -> bool {
        self.0 & scope.bit() != 0
    }

    pub fn with(self, scope: Scope) -> Scopes {
        Scopes(self.0 | scope.bit())
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = Scope> {
        Scope::EVERY.into_iter().filter(move |s| self.contains(*s))
    }

    pub(crate) fn bits(self) -> u8 {
        self.0
    }

    pub(crate) fn from_bits(bits: u8) -> Scopes {
        Scopes(bits & Scope::EVERY.iter().fold(0, |all, s| all | s.bit()))
    }
}

impl FromIterator<Scope> for Scopes {
    fn from_iter<I: IntoIterator<Item = Scope>>(iter: I) -> Self {
        iter.into_iter().fold(Scopes::NONE, Scopes::with)
    }
}

impl From<Vec<Scope>> for Scopes {
    fn from(scopes: Vec<Scope>) -> Self {
        scopes.into_iter().collect()
    }
}

impl From<Scopes> for Vec<Scope> {
    fn from(scopes: Scopes) -> Self {
        scopes.iter().collect()
    }
}

impl fmt::Debug for Scopes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

/// How a paired device may reach one method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Callable by a paired device that holds this scope.
    Remote(Scope),
    /// Never over a Direct Link, whatever the scopes: only the local UI (IPC
    /// or in-process) and, where the engine allows it, the account relay.
    LocalOnly,
}

use Rule::{LocalOnly, Remote};
use Scope::{Admin, Cloud, Drive, Observe, Review, Terminal, Workspace};

/// The policy. Grouped like `halterio_rpc::methods`; every method appears
/// exactly once.
pub const RULES: &[(&str, Rule)] = &[
    // Voice negotiates media with the device the user talks to; not part of
    // Direct Link v1.
    (methods::VOICE_CAPABILITIES_V2, LocalOnly),
    (methods::PREPARE_VOICE_V2, LocalOnly),
    (methods::OWN_VOICE_V2, LocalOnly),
    (methods::NEGOTIATE_VOICE_V2, LocalOnly),
    (methods::CONFIRM_VOICE_MEDIA_V2, LocalOnly),
    (methods::REPORT_VOICE_MEDIA_V2, LocalOnly),
    (methods::STOP_VOICE_V2, LocalOnly),
    (methods::CANCEL_VOICE_ATTEMPT_V2, LocalOnly),
    // Previews are discovered on, and tunnelled to, the viewing device.
    (methods::WATCH_PREVIEWS, LocalOnly),
    // A paired computer opens this one's dev servers through a tunnel of its
    // own. They answer on loopback, so it takes what reaching loopback
    // already takes: a shell.
    (methods::WATCH_HOST_PREVIEWS, Remote(Terminal)),
    (methods::OPEN_PREVIEW_TUNNEL, Remote(Terminal)),
    (methods::SEND_PREVIEW_TUNNEL, Remote(Terminal)),
    // The way there of this computer's own browser, password included.
    (methods::OPEN_COMPUTER_PROXY, LocalOnly),
    // Harness catalog and device settings.
    (methods::LIST_HARNESSES, Remote(Observe)),
    (methods::CANCEL_INSTALL, Remote(Admin)),
    (methods::INSTALL_HARNESS, Remote(Admin)),
    (methods::GET_TITLE_SETTINGS, Remote(Observe)),
    (methods::SET_TITLE_SETTINGS, Remote(Admin)),
    // Same grant as the `renameChat` it amounts to.
    (methods::REGENERATE_CHAT_TITLE, Remote(Drive)),
    (methods::GET_COMMIT_CREDIT, Remote(Observe)),
    (methods::SET_COMMIT_CREDIT, Remote(Admin)),
    (methods::GET_TERMINAL_SHELL, Remote(Observe)),
    (methods::SET_TERMINAL_SHELL, Remote(Admin)),
    (methods::GET_KEEP_AWAKE, Remote(Observe)),
    // Phone voice mode: the words go into the composer, so the scope that
    // sends messages. The audio stays in the engine's memory.
    (methods::TRANSCRIBE_STATUS, Remote(Drive)),
    (methods::TRANSCRIBE_AUDIO, Remote(Drive)),
    (methods::SET_KEEP_AWAKE, Remote(Admin)),
    // IM38: the notification hook runs a command here, so only this
    // computer's own app sets or tests it (`engine::notify_hook`).
    (methods::GET_NOTIFY_HOOK, LocalOnly),
    (methods::SET_NOTIFY_HOOK, LocalOnly),
    (methods::TEST_NOTIFY_HOOK, LocalOnly),
    (methods::SET_HARNESS_ENABLED, Remote(Admin)),
    (methods::LIST_MODELS, Remote(Observe)),
    (methods::LIST_SKILLS, Remote(Observe)),
    // IM37: global skills. Fetching reads any folder or URL and installing
    // writes into the home folder, so all but the list are configuration.
    (methods::LIST_GLOBAL_SKILLS, Remote(Observe)),
    (methods::PREVIEW_SKILL, Remote(Admin)),
    (methods::INSTALL_SKILL, Remote(Admin)),
    (methods::UPDATE_SKILL, Remote(Admin)),
    (methods::REMOVE_SKILL, Remote(Admin)),
    (methods::LIST_COMMANDS, Remote(Observe)),
    // Sending to and steering agents.
    (methods::QUEUE_COMMAND, Remote(Drive)),
    (methods::TAKE_PROJECT_ACTION_SETUP, Remote(Drive)),
    // Engine-to-engine over the account relay; a paired device uses
    // QueueCommand.
    (methods::RELAY_COMMAND, LocalOnly),
    // Delivery and sync plumbing of this engine's edge connection.
    (methods::RETRY_DELIVERY, LocalOnly),
    (methods::FORK_SIDE_CHAT, Remote(Drive)),
    (methods::FORK_CHAT_AT, Remote(Drive)),
    (methods::EDIT_CHAT_MESSAGE, Remote(Drive)),
    // Handing a session off: it stops here and goes on on another of the
    // person's computers. Taking one writes a checkout (`workspace`) and
    // then starts the agent in it (`drive`).
    (methods::HAND_OFF_CHAT, Remote(Drive)),
    (methods::PREPARE_CHAT_HANDOFF, Remote(Workspace)),
    (methods::PUT_CHAT_HANDOFF_CHUNK, Remote(Workspace)),
    (methods::RECEIVE_CHAT_HANDOFF, Remote(Drive)),
    (methods::START_HANDED_OFF_CHAT, Remote(Drive)),
    (methods::RERUN_AT_LEVEL, Remote(Drive)),
    (methods::WATCH_DOC_MESSAGES, Remote(Observe)),
    // Navigation and window focus of the local UI.
    (methods::FOCUS_CHAT, LocalOnly),
    (methods::SET_VIEWPORT_FOCUS, LocalOnly),
    // The per-chat message queue.
    (methods::WATCH_QUEUE, Remote(Observe)),
    (methods::QUEUE_MESSAGE, Remote(Drive)),
    (methods::UPDATE_QUEUED_MESSAGE, Remote(Drive)),
    (methods::SET_QUEUED_MESSAGE_TIME, Remote(Drive)),
    (methods::BEGIN_QUEUED_MESSAGE_EDIT, Remote(Drive)),
    (methods::RENEW_QUEUED_MESSAGE_EDIT, Remote(Drive)),
    (methods::FINISH_QUEUED_MESSAGE_EDIT, Remote(Drive)),
    (methods::MOVE_QUEUED_MESSAGE, Remote(Drive)),
    (methods::REMOVE_QUEUED_MESSAGE, Remote(Drive)),
    (methods::SEND_QUEUED_MESSAGE_NOW, Remote(Drive)),
    (methods::STEER_QUEUED_MESSAGE_NOW, Remote(Drive)),
    (methods::PROBE_SYNC, LocalOnly),
    (methods::SYNC_STATUS, LocalOnly),
    (methods::WATCH_CONNECTIVITY, LocalOnly),
    (methods::WATCH_TRANSFERS, LocalOnly),
    // Workspace views.
    (methods::WATCH_CHATS, Remote(Observe)),
    (methods::WATCH_SIDEBAR_PREFERENCES, Remote(Observe)),
    // The account's Mesh switches are the person's, like the account.
    (methods::GET_MESH_SETTINGS, LocalOnly),
    (methods::WATCH_MESH_SETTINGS, LocalOnly),
    (methods::WATCH_DEVICES, Remote(Observe)),
    (methods::WATCH_SESSIONS, Remote(Observe)),
    // Cancel or Resume now on a turn waiting on a limit: it sends a turn, or
    // stops one from being sent.
    (methods::LIMIT_RESUME, Remote(Drive)),
    (methods::TURN_RETRY, Remote(Drive)),
    // Stopping one subagent stops agent work, like a turn's Stop.
    (methods::STOP_SUBAGENT, Remote(Drive)),
    // Setting, pausing or resuming a goal starts turns, or stops them.
    (methods::GOAL, Remote(Drive)),
    // The parent's own MCP server marks child results seen (O3), over IPC.
    (methods::PARENT_WAKE, LocalOnly),
    // An agent's tool on its own computer; its engine asks the other bug.
    (methods::ASK_HIVE_BUG, LocalOnly),
    // The MCP server's waits read a command's outcome, over IPC.
    (methods::GET_COMMAND_STATUS, LocalOnly),
    // The MCP server reads this device's delegation limits (O7), over IPC.
    (methods::GET_ORCHESTRATION_SETTINGS, LocalOnly),
    // A side chat's own MCP server stores its result (O5), over IPC.
    (methods::REPORT_SIDE_CHAT_RESULT, LocalOnly),
    // The agent's MCP server sets a wait over IPC; a controller's Dismiss
    // ends it on the chat's host, like the goal's buttons.
    (methods::SET_CHAT_WAITING, Remote(Drive)),
    // An agent's MCP server asks in a dialog, or takes it back, over IPC.
    // The person's answer is their next message, so it needs what sending
    // one does.
    (methods::OPEN_DIALOG, LocalOnly),
    (methods::CLOSE_DIALOG, LocalOnly),
    (methods::RESOLVE_DIALOG, Remote(Drive)),
    // A bug's own MCP server proposes another bug, over IPC: a card in its
    // transcript, never a bug.
    (methods::PROPOSE_HIVE_BUG, LocalOnly),
    // A side chat's checkout state and worktree removal (O6), like the
    // diff stats and DeleteWorktree.
    (methods::GET_CHAT_CHECKOUT, Remote(Observe)),
    // A bug's rules, notes and crew reports are part of its session.
    (methods::HIVE_FILES, Remote(Observe)),
    // A bug's rules steer its agents, like setHiveBug: `drive`. Only
    // RULES.md and CREW.md, checked on the host.
    (methods::WRITE_HIVE_FILE, Remote(Drive)),
    // A bug's goal and its budget start turns, or stop them, like a goal.
    (methods::HIVE_OUTCOME, Remote(Drive)),
    // Approving what measures it lets the host run a command, like saving an
    // automation with a script.
    (methods::APPROVE_HIVE_OUTCOME, Remote(Admin)),
    (methods::REMOVE_CHAT_WORKTREE, Remote(Workspace)),
    // Settings → Storage (IM25): paths and sizes on disk, and removing
    // worktrees through RemoveChatWorktree's guards.
    (methods::GET_STORAGE_USAGE, Remote(Workspace)),
    (methods::CLEAN_UP_STORAGE, Remote(Workspace)),
    (methods::WATCH_SPACES, Remote(Observe)),
    // Each op also needs its rule in MUTATE_OPS.
    (methods::MUTATE, Remote(Drive)),
    // Over a Direct Link these describe the host, which is what the client
    // dialed (capabilities ride EngineInfo, design §4.4).
    (methods::LOCAL_DEVICE, Remote(Observe)),
    (methods::ENGINE_INFO, Remote(Observe)),
    (methods::ENGINE_READY, Remote(Observe)),
    // Engine lifecycle.
    (methods::STOP_ENGINE, LocalOnly),
    (methods::WAIT_ENGINE_QUIT, LocalOnly),
    (methods::QUIESCE_FOR_SLEEP, LocalOnly),
    (methods::IDLE_STATUS, LocalOnly),
    (methods::CLOUD_VAULT_ENROLL, LocalOnly),
    // This machine's processes, for its own About page.
    (methods::PROCESS_USAGE, LocalOnly),
    // Totals only: no process names, paths or command lines.
    (methods::MACHINE_USAGE, Remote(Observe)),
    // The Halterio account stays with the person at the host.
    (methods::AUTH_STATUS, LocalOnly),
    (methods::SIGN_IN, LocalOnly),
    (methods::SIGN_IN_HEADLESS, LocalOnly),
    (methods::COMPLETE_SIGN_IN, LocalOnly),
    (methods::SIGN_OUT, LocalOnly),
    (methods::LIST_ORGS, LocalOnly),
    (methods::CREATE_ORG, LocalOnly),
    (methods::SELECT_ORG, LocalOnly),
    (methods::LOCAL_IMPORT_STATUS, LocalOnly),
    (methods::IMPORT_LOCAL_WORKSPACE, LocalOnly),
    (methods::DISMISS_LOCAL_WORK, LocalOnly),
    // Whose data directory this is, is said at the computer.
    (methods::BOOT_STATUS, LocalOnly),
    (methods::BOOT_ACT, LocalOnly),
    // Repos, refs and folders.
    (methods::LIST_REPOS, Remote(Observe)),
    (methods::ADD_REPO, Remote(Workspace)),
    (methods::CLONE_REPO, Remote(Workspace)),
    // A new GitHub repository is the person's account configuration (D-07).
    (methods::CREATE_REPO, Remote(Admin)),
    (methods::GITHUB_CLI_STATUS, Remote(Workspace)),
    (methods::LIST_BRANCHES, Remote(Observe)),
    (methods::LIST_REFS, Remote(Observe)),
    (methods::LIST_GIT_HISTORY, Remote(Review)),
    (methods::SEARCH_GIT_HISTORY, Remote(Review)),
    (methods::RESOLVE_GIT_AVATARS, Remote(Review)),
    (methods::FETCH_ALL, Remote(Workspace)),
    (methods::SWITCH_REF, Remote(Workspace)),
    (methods::LIST_FOLDERS, Remote(Workspace)),
    (methods::GET_WORKTREE_SETTINGS, Remote(Observe)),
    (methods::SET_WORKTREE_SETTINGS, Remote(Admin)),
    (methods::LIST_DRIVES, Remote(Workspace)),
    (methods::SEARCH_HOME_FOLDERS, Remote(Workspace)),
    (methods::RELEASE_HOME_FOLDER_SEARCH, Remote(Workspace)),
    (methods::SEARCH_FILES, Remote(Workspace)),
    // Files in a workspace.
    (methods::LIST_WORKSPACE_DIRECTORY, Remote(Workspace)),
    (methods::SEARCH_WORKSPACE_FILES, Remote(Workspace)),
    (methods::WARM_WORKSPACE_SEARCH, Remote(Workspace)),
    (methods::SEARCH_WORKSPACE_CONTENT, Remote(Workspace)),
    // Message text, as the transcript watch shows it.
    (methods::SEARCH_MESSAGES, Remote(Observe)),
    (methods::READ_WORKSPACE_IMAGE, Remote(Workspace)),
    (methods::READ_WORKSPACE_FILE, Remote(Workspace)),
    (methods::MOVE_WORKSPACE_ENTRY, Remote(Workspace)),
    (methods::DELETE_WORKSPACE_ENTRY, Remote(Workspace)),
    (methods::WRITE_WORKSPACE_FILE, Remote(Workspace)),
    (methods::WATCH_WORKSPACE_FILES, Remote(Workspace)),
    (methods::CREATE_WORKTREE, Remote(Workspace)),
    (methods::DELETE_WORKTREE, Remote(Workspace)),
    // Project Actions: running one is like running a script in the checkout;
    // defining one is device configuration.
    (methods::LIST_PROJECT_ACTIONS, Remote(Workspace)),
    (methods::UPSERT_PROJECT_ACTION, Remote(Admin)),
    (methods::DELETE_PROJECT_ACTION, Remote(Admin)),
    (methods::RUN_PROJECT_ACTION, Remote(Workspace)),
    // Project variables (IM17): names are workspace information, setting
    // one is device configuration, and a value never goes back to a paired
    // device.
    (methods::GET_PROJECT_ENVIRONMENT, Remote(Workspace)),
    (methods::SET_PROJECT_VARIABLES, Remote(Admin)),
    (methods::REVEAL_PROJECT_VARIABLE, LocalOnly),
    (methods::CREATE_WORKTREE_INCLUDE, Remote(Workspace)),
    // Copy a project (T14): reading and writing its ignored files is file
    // access; their contents never cross the account relay
    // (`secret_requests::refused_over_relay`). The whole copy is run by the
    // person's own app.
    (methods::GET_PROJECT_COPY_PLAN, Remote(Workspace)),
    (methods::READ_PROJECT_COPY_FILE, Remote(Workspace)),
    (methods::CLONE_PROJECT_COPY, Remote(Workspace)),
    (methods::WRITE_PROJECT_COPY_FILE, Remote(Workspace)),
    (methods::COPY_PROJECT, LocalOnly),
    // Continue on another computer (DAN-130): reading the session and making
    // the new one need a second scope each ([`ALSO_NEEDS`]). The person's own
    // app runs the whole of it.
    (methods::CONTINUE_CHAT, LocalOnly),
    (methods::PREPARE_CHAT_CONTINUATION, Remote(Workspace)),
    (methods::PREPARE_CONTINUATION_TARGET, Remote(Workspace)),
    (methods::START_CHAT_CONTINUATION, Remote(Workspace)),
    (methods::OPEN_TERMINAL, Remote(Terminal)),
    (methods::SUBSCRIBE_TERMINAL, Remote(Terminal)),
    (methods::WRITE_TERMINAL, Remote(Terminal)),
    (methods::RESIZE_TERMINAL, Remote(Terminal)),
    (methods::CLOSE_TERMINAL, Remote(Terminal)),
    // A session's programs (DAN-113) are terminals on its host. Whether its
    // agent gets the tools is asked over IPC only.
    (methods::RUN_CHAT_PROGRAM, Remote(Terminal)),
    (methods::WATCH_CHAT_PROGRAMS, Remote(Terminal)),
    (methods::READ_CHAT_PROGRAM_OUTPUT, Remote(Terminal)),
    (methods::STOP_CHAT_PROGRAM, Remote(Terminal)),
    (methods::CHAT_PROGRAM_TOOLS, LocalOnly),
    // Diffs and pull requests. The stats and the PR badge feed the sidebar;
    // patches need `review`.
    (methods::WATCH_CHECKOUT_DIFFS, Remote(Review)),
    (methods::WATCH_CHECKOUT_DIFF_STATS, Remote(Observe)),
    (methods::WATCH_WORKSPACE_GIT_STATUS, Remote(Review)),
    (methods::WATCH_CHECKOUT_CHANGE_REQUEST, Remote(Observe)),
    (methods::LIST_CHANGE_REQUEST_PAGE, Remote(Review)),
    (methods::GET_CHANGE_REQUEST_REPOSITORY, Remote(Review)),
    (methods::GET_CHANGE_REQUEST, Remote(Review)),
    (methods::POST_CHANGE_REQUEST_COMMENT, Remote(Review)),
    // Merging changes the repository on GitHub with this computer's GitHub
    // account: on the device itself only. The account relay refuses it too
    // (`refuse_merge_over_relay`).
    (methods::MERGE_CHANGE_REQUEST, LocalOnly),
    (methods::GET_CHANGE_REQUEST_DIFF, Remote(Review)),
    (methods::GET_CHECKOUT_DIFF, Remote(Review)),
    (methods::DISCARD_WORKING_TREE, Remote(Workspace)),
    // Commit, push and pull from Changes and the session card: changing
    // the checkout's refs and files, like a discard or a branch switch. A
    // push and a pull request use the host's own git and `gh` logins, and
    // the host still never pushes the default branch.
    (methods::DRAFT_COMMIT_MESSAGE, Remote(Workspace)),
    (methods::COMMIT_CHECKOUT, Remote(Workspace)),
    (methods::GET_CHECKOUT_UPSTREAM, Remote(Workspace)),
    (methods::PULL_CHECKOUT, Remote(Workspace)),
    // Writing settings are the host's configuration.
    // The CLIs' own transcripts are files on the host, outside Halterio's
    // chats: listing or copying them in is a read of the workspace (Q10).
    (methods::LIST_CLI_SESSIONS, Remote(Workspace)),
    (methods::IMPORT_CLI_SESSION, Remote(Workspace)),
    (methods::GET_WRITING_SETTINGS, LocalOnly),
    (methods::SET_WRITING_SETTINGS, LocalOnly),
    (methods::GET_CHECKOUT_FILE_DIFF_TEXT, Remote(Review)),
    // Agent CLI logins on the host.
    (methods::LIST_AGENT_ACCOUNTS, Remote(Observe)),
    (methods::ACTIVATE_AGENT_ACCOUNT, Remote(Admin)),
    (methods::FORGET_AGENT_ACCOUNT, Remote(Admin)),
    (methods::SET_PROJECT_ACCOUNT, Remote(Admin)),
    (methods::START_AGENT_LOGIN, Remote(Admin)),
    (methods::RELAY_AGENT_LOGIN_CALLBACK, Remote(Admin)),
    (methods::COMPLETE_AGENT_LOGIN, Remote(Admin)),
    (methods::POLL_AGENT_LOGIN, Remote(Admin)),
    (methods::CANCEL_AGENT_LOGIN, Remote(Admin)),
    // Attachments.
    (methods::UPLOAD_CHUNK, Remote(Drive)),
    (methods::UPLOAD_COMMIT, Remote(Drive)),
    (methods::READ_ATTACHMENT_CHUNK, Remote(Observe)),
    // Called by the host's own agents.
    (methods::PUBLISH_VISUAL, LocalOnly),
    (methods::PUBLISH_IMAGE, LocalOnly),
    (methods::PUBLISH_HTML, LocalOnly),
    (methods::PREVIEW_HTML, LocalOnly),
    // Computer Use: this screen and input only.
    (methods::COMPUTER_USE_STATUS, LocalOnly),
    (methods::SET_COMPUTER_USE_ENABLED, LocalOnly),
    (methods::SET_COMPUTER_USE_PERSONAL_DATA, LocalOnly),
    (methods::SET_COMPUTER_USE_CLIPBOARD_SECRETS, LocalOnly),
    (methods::SET_COMPUTER_USE_HIDDEN_DESKTOP, LocalOnly),
    (methods::WATCH_COMPUTER_USE, LocalOnly),
    (methods::COMPUTER_USE_SCREENSHOT, LocalOnly),
    (methods::COMPUTER_USE_ACTION, LocalOnly),
    (methods::COMPUTER_USE_APPS, LocalOnly),
    (methods::COMPUTER_USE_APP_STATE, LocalOnly),
    (methods::COMPUTER_USE_APP_ACTION, LocalOnly),
    (methods::COMPUTER_USE_DESKTOP, LocalOnly),
    // Design canvas files live in the checkout.
    (methods::READ_DESIGN_ASSET, Remote(Workspace)),
    (methods::WRITE_DESIGN_EXPORT, Remote(Workspace)),
    (methods::WRITE_DESIGN_CANVAS, Remote(Workspace)),
    // The design broker serves the host's MCP server and UI.
    (methods::DESIGN_OPEN, LocalOnly),
    (methods::DESIGN_SCREENSHOT, LocalOnly),
    (methods::DESIGN_CONSOLE, LocalOnly),
    (methods::DESIGN_SELECTION, LocalOnly),
    (methods::WATCH_DESIGN_REQUESTS, LocalOnly),
    (methods::DESIGN_RESPOND, LocalOnly),
    (methods::DESIGN_REPORT, LocalOnly),
    // Simulators: local only, like Computer Use.
    (methods::SIMULATORS_STATUS, LocalOnly),
    (methods::WATCH_SIMULATORS, LocalOnly),
    (methods::CONFIGURE_SIMULATORS, LocalOnly),
    (methods::REFRESH_SIMULATORS, LocalOnly),
    (methods::OPEN_SIMULATOR, LocalOnly),
    (methods::SHUTDOWN_SIMULATOR, LocalOnly),
    (methods::SIMULATOR_SCREENSHOT, LocalOnly),
    // Automations (automations.md §4.11): reading definitions and history
    // is `observe`, "Run now" and the inbox are `drive`, and anything that
    // creates, edits or approves (or runs a preflight script) is `admin`.
    // Agent reports and proposals come from local agents only.
    (methods::WATCH_AUTOMATIONS, Remote(Observe)),
    (methods::LIST_AUTOMATIONS, Remote(Observe)),
    (methods::LIST_AUTOMATION_RUNS, Remote(Observe)),
    (methods::GET_AUTOMATION_MEMORY, Remote(Observe)),
    (methods::RUN_AUTOMATION, Remote(Drive)),
    (methods::UPDATE_AUTOMATION_RUN, Remote(Drive)),
    (methods::CANCEL_AUTOMATION_RUN, Remote(Drive)),
    (methods::SAVE_AUTOMATION, Remote(Admin)),
    (methods::DELETE_AUTOMATION, Remote(Admin)),
    (methods::SET_AUTOMATION_ENABLED, Remote(Admin)),
    (methods::SET_AUTOMATION_MEMORY, Remote(Admin)),
    (methods::RESOLVE_AUTOMATION_CHANGE, Remote(Admin)),
    (methods::TEST_AUTOMATION_PREFLIGHT, Remote(Admin)),
    (methods::CONFIGURE_AUTOMATIONS, Remote(Admin)),
    (methods::LIST_AUTOMATION_PROMPT_FILES, Remote(Workspace)),
    (methods::PROPOSE_AUTOMATION_CHANGE, LocalOnly),
    // The agent's own MCP server starts a watcher for its chat, over IPC.
    (methods::START_WATCHER, LocalOnly),
    (methods::REPORT_AUTOMATION_RESULT, LocalOnly),
    // An agent's run reads and reviews its own pull request through the
    // engine (review F2-2); never from another device.
    (methods::PULL_REQUEST_TOOL, LocalOnly),
    (methods::RESCHEDULE_AUTOMATION, LocalOnly),
    // Carries tool secrets: only the run's own MCP server asks.
    (methods::GET_AUTOMATION_RUN_TOOLS, LocalOnly),
    // An API key is device configuration; listing teams needs it too.
    (methods::CONNECT_AUTOMATION_INTEGRATION, Remote(Admin)),
    (methods::DISCONNECT_AUTOMATION_INTEGRATION, Remote(Admin)),
    (methods::LIST_LINEAR_TEAMS, Remote(Admin)),
    // The browser and the callback port are on this machine.
    (methods::START_AUTOMATION_INTEGRATION_LOGIN, LocalOnly),
    (methods::POLL_AUTOMATION_INTEGRATION_LOGIN, LocalOnly),
    // H15: an outside call is handed over on its computer only (the CLI, or
    // later the edge running it there); a paired device can't inject one.
    (methods::DELIVER_AUTOMATION_WEBHOOK, LocalOnly),
    // A webhook's signing key: configuration, and a secret (Direct Link is
    // end-to-end encrypted; the account relay refuses it).
    (methods::SET_AUTOMATION_WEBHOOK_KEY, Remote(Admin)),
    // The Halterio bot (halterio-bot.md §11.3): a task is handed over on its
    // computer only (the CLI the edge runs there, or the engine's own pending
    // fetch); a paired device can't inject one. The Tasks settings are this
    // computer's configuration, like its other settings.
    (methods::DELIVER_BOT_TASK, LocalOnly),
    (methods::GET_BOT_TASK_SETTINGS, Remote(Observe)),
    (methods::SET_BOT_TASK_SETTINGS, Remote(Admin)),
    // The bot's account side (Settings → Integrations) acts for the person
    // with their own Halterio sign-in, as Billing does: this computer only.
    (methods::BOT_ACCOUNT_SETTINGS, LocalOnly),
    (methods::BOT_SET_TARGET, LocalOnly),
    (methods::BOT_TASKS, LocalOnly),
    (methods::BOT_LINEAR_INSTALL, LocalOnly),
    (methods::BOT_LINK_GITHUB, LocalOnly),
    (methods::BOT_UNLINK, LocalOnly),
    // Connectors (IM9) are this computer's configuration, and each one is a
    // command its sessions run. Tokens reach the session's own MCP server
    // only.
    (methods::LIST_CONNECTORS, Remote(Admin)),
    (methods::SAVE_CONNECTOR, Remote(Admin)),
    (methods::REMOVE_CONNECTOR, Remote(Admin)),
    (methods::GET_SESSION_CONNECTORS, LocalOnly),
    // Secret requests: only the agent's own MCP server asks; a paired device
    // that may drive the chat sees its cards and may answer them (Direct
    // Link is end-to-end encrypted).
    (methods::REQUEST_SECRET, LocalOnly),
    (methods::WATCH_SECRET_REQUESTS, Remote(Observe)),
    (methods::ANSWER_SECRET_REQUEST, Remote(Drive)),
    // Customizations are this computer's window and its person's to allow.
    (methods::LIST_CUSTOMIZATIONS, LocalOnly),
    (methods::WATCH_CUSTOMIZATIONS, LocalOnly),
    (methods::READ_CUSTOMIZATION, LocalOnly),
    (methods::NEW_CUSTOMIZATION, LocalOnly),
    (methods::DECIDE_CUSTOMIZATION, LocalOnly),
    (methods::SET_CUSTOMIZATION_OFF, LocalOnly),
    (methods::REMOVE_CUSTOMIZATION, LocalOnly),
    (methods::CALL_CUSTOMIZATION_SERVICE, LocalOnly),
    (methods::REPORT_CUSTOMIZATION_RUNTIME, LocalOnly),
    (methods::CUSTOMIZATION_STATUS, LocalOnly),
    (methods::WATCH_CUSTOMIZATION_REQUESTS, LocalOnly),
    (methods::ANSWER_CUSTOMIZATION_REQUEST, LocalOnly),
    // Full tool output behind a transcript row.
    (methods::FETCH_TOOL_BLOB, Remote(Observe)),
    // Updates of the host's own binary and agent CLIs.
    (methods::UPDATE_STATUS, Remote(Observe)),
    // Only ever the newest official release, checked against the feed's
    // sha256: what it can do is restart the computer's Halterio, which
    // stops its sessions, as `drive` can (remote engine updates). The web
    // app, which never holds `admin` by default, can then update a computer.
    (methods::APPLY_UPDATE, Remote(Drive)),
    (methods::WATCH_APP_UPDATE_REQUESTS, LocalOnly),
    (methods::ANSWER_APP_UPDATE_REQUEST, LocalOnly),
    (methods::WATCH_HARNESS_UPDATES, Remote(Observe)),
    (methods::CHECK_HARNESS_UPDATES, Remote(Admin)),
    (methods::APPLY_HARNESS_UPDATE, Remote(Admin)),
    (methods::CANCEL_HARNESS_UPDATE, Remote(Admin)),
    (methods::DISMISS_HARNESS_UPDATE, Remote(Admin)),
    (methods::SET_HARNESS_UPDATE_POLICY, Remote(Admin)),
    // Cloud, its providers, the credential vault and GitHub: account-wide, and
    // they spend money or hand out credentials. The `cloud` scope opens
    // four (design §5.3a): listing the Cloud computers, starting and stopping
    // them, and which one a Cloud session would go to. Adding, updating,
    // deleting, connecting and their screens stay with the person at the
    // host.
    (methods::CLOUD_STATUS, LocalOnly),
    (methods::CLOUD_ENABLE, LocalOnly),
    (methods::CLOUD_DELETE, LocalOnly),
    (methods::CLOUD_SESSIONS, LocalOnly),
    (methods::CLOUD_SESSION_WAKE, LocalOnly),
    (methods::CLOUD_SESSION_SLEEP, LocalOnly),
    (methods::CLOUD_SESSION_DELETE, LocalOnly),
    (methods::CLOUD_PROVIDERS, LocalOnly),
    (methods::CLOUD_PROVIDER_CONNECT_START, LocalOnly),
    (methods::CLOUD_PROVIDER_CONNECT_POLL, LocalOnly),
    (methods::CLOUD_PROVIDER_PUT_KEY, LocalOnly),
    (methods::CLOUD_PROVIDER_DEFAULT, LocalOnly),
    (methods::CLOUD_PROVIDER_DISCONNECT, LocalOnly),
    (methods::SET_CLOUD_USE, LocalOnly),
    (methods::CLOUD_COMPUTERS, Remote(Cloud)),
    (methods::CLOUD_COMPUTER_ADD, LocalOnly),
    (methods::CLOUD_COMPUTER_START, Remote(Cloud)),
    (methods::CLOUD_COMPUTER_STOP, Remote(Cloud)),
    (methods::CLOUD_COMPUTER_UPDATE, LocalOnly),
    (methods::CLOUD_COMPUTER_DELETE, LocalOnly),
    (methods::CLOUD_COMPUTER_CONNECT, LocalOnly),
    (methods::CLOUD_COMPUTER_SCREEN, LocalOnly),
    (methods::CLOUD_COMPUTER_OPEN_LINK, LocalOnly),
    (methods::RESOLVE_CLOUD_COMPUTER, Remote(Cloud)),
    // Cloud sandboxes (docs/design/cloud-sandboxes.md). The agent's own
    // MCP server runs and exposes, over IPC.
    (methods::CLOUD_SANDBOX_TOOLS, LocalOnly),
    (methods::CLOUD_SANDBOX_RUN, LocalOnly),
    (methods::CLOUD_SANDBOX_EXPOSE, LocalOnly),
    // A session's sandbox and its runs' output read like its transcript.
    (methods::CLOUD_SANDBOX_RUNS, Remote(Observe)),
    (methods::CLOUD_SANDBOX_OUTPUT, Remote(Observe)),
    (methods::WATCH_CLOUD_SANDBOX_RUN, Remote(Observe)),
    // Stopping a run or the sandbox stops agent work, like a turn's Stop.
    (methods::CLOUD_SANDBOX_STOP_RUN, Remote(Drive)),
    (methods::CLOUD_SANDBOX_RELEASE, Remote(Drive)),
    // Applying held changes writes the session's files.
    (methods::CLOUD_SANDBOX_PATCH, Remote(Workspace)),
    (methods::GET_CLOUD_SANDBOX_SETTINGS, Remote(Observe)),
    (methods::SET_CLOUD_SANDBOX_SETTINGS, Remote(Admin)),
    // The account's sandboxes stay with the person at the host; phones and
    // the web app ask the edge themselves.
    (methods::CLOUD_SANDBOXES, LocalOnly),
    (methods::CLOUD_SANDBOX_START, LocalOnly),
    (methods::CLOUD_SANDBOX_STOP, LocalOnly),
    (methods::CLOUD_SANDBOX_DELETE, LocalOnly),
    (methods::CLOUD_SANDBOX_SCREEN, LocalOnly),
    // A sandbox's engine runs commands for the host that paired with it.
    (methods::CLOUD_SANDBOX_ENGINE_PUT, Remote(Terminal)),
    (methods::CLOUD_SANDBOX_ENGINE_HEAD, Remote(Terminal)),
    (methods::CLOUD_SANDBOX_ENGINE_CHECKOUT, Remote(Terminal)),
    (methods::CLOUD_SANDBOX_ENGINE_EXEC, Remote(Terminal)),
    (methods::CLOUD_SANDBOX_ENGINE_FOLLOW, Remote(Terminal)),
    (methods::CLOUD_SANDBOX_ENGINE_KILL, Remote(Terminal)),
    (methods::CLOUD_SANDBOX_ENGINE_CHANGES, Remote(Terminal)),
    (methods::VAULT_STATUS, LocalOnly),
    (methods::VAULT_PUT_API_KEY, LocalOnly),
    (methods::VAULT_AUTHORIZE, LocalOnly),
    (methods::VAULT_DISCONNECT, LocalOnly),
    (methods::VAULT_REVOKE_DEVICE, LocalOnly),
    (methods::GITHUB_CONNECT_START, LocalOnly),
    (methods::GITHUB_CONNECT_POLL, LocalOnly),
    (methods::LIST_GITHUB_REPOS, LocalOnly),
    (methods::LIST_CLOUD_BRANCHES, LocalOnly),
    // Direct Link management: a paired device must never pair others,
    // rescope itself or read the audit.
    (methods::REMOTE_STATUS, LocalOnly),
    (methods::SET_REMOTE_ACCESS, LocalOnly),
    (methods::SET_ALLOW_OLDER_APPS, LocalOnly),
    (methods::BEGIN_PAIRING, LocalOnly),
    (methods::CANCEL_PAIRING, LocalOnly),
    (methods::WATCH_PAIRING_REQUESTS, LocalOnly),
    (methods::APPROVE_PAIRING, LocalOnly),
    (methods::REJECT_PAIRING, LocalOnly),
    (methods::LIST_PAIRED_DEVICES, LocalOnly),
    (methods::UPDATE_PAIRED_DEVICE, LocalOnly),
    (methods::REVOKE_PAIRED_DEVICE, LocalOnly),
    (methods::WATCH_REMOTE_PRESENCE, LocalOnly),
    (methods::LIST_REMOTE_AUDIT, LocalOnly),
    // Account lock: approving devices signs with this computer's key.
    (methods::ACCOUNT_LOCK_STATUS, LocalOnly),
    (methods::WATCH_ACCOUNT_LOCK, LocalOnly),
    (methods::CHANGE_ACCOUNT_LOCK, LocalOnly),
    // This device's own paired hosts: a paired device must not dial onward.
    (methods::ADD_REMOTE_HOST, LocalOnly),
    (methods::LIST_REMOTE_HOSTS, LocalOnly),
    (methods::WATCH_REMOTE_HOSTS, LocalOnly),
    (methods::REMOVE_REMOTE_HOST, LocalOnly),
    (methods::LIST_NEARBY_HOSTS, LocalOnly),
    // WSL distros' engines: started and paired by this computer only.
    (methods::LIST_WSL_DISTROS, LocalOnly),
    (methods::WATCH_WSL_DISTROS, LocalOnly),
    (methods::SET_WSL_DISTRO_ENABLED, LocalOnly),
    (methods::WATCH_NEARBY_HOSTS, LocalOnly),
];

/// Methods that need a second scope besides the one in [`RULES`]: they do
/// two things the scopes keep apart.
pub const ALSO_NEEDS: &[(&str, Scope)] = &[
    // The conversation goes along with the checkout's state.
    (methods::PREPARE_CHAT_CONTINUATION, Observe),
    // Sends the checkout, uncommitted files included, to another computer.
    // Which one is checked by `engine::rpc::chat_handoff`.
    (methods::HAND_OFF_CHAT, Workspace),
    // Both write a checkout here and start the session in it.
    (methods::RECEIVE_CHAT_HANDOFF, Workspace),
    (methods::START_HANDED_OFF_CHAT, Workspace),
    // Makes a session in a project, as `createChat` with a folder does.
    (methods::START_CHAT_CONTINUATION, Drive),
];

/// What each `Mutate` op needs on top of `drive` (design §5.3), keyed by its
/// `op` tag (`engine::rpc::MutateParams`). An op missing here is denied.
pub const MUTATE_OPS: &[(&str, Rule)] = &[
    // Starting, naming and tidying sessions is driving.
    ("createChat", Remote(Drive)),
    ("renameChat", Remote(Drive)),
    ("setChatArchived", Remote(Drive)),
    ("markChatSeen", Remote(Drive)),
    ("setChatSnooze", Remote(Drive)),
    ("setChatNotifyLevel", Remote(Drive)),
    ("setHiveBug", Remote(Drive)),
    ("removeHiveBug", Remote(Drive)),
    ("setHivePullRequestNews", Remote(Drive)),
    // Pausing a bug and resuming it (H11): a phone is where you'd want to.
    ("setHivePaused", Remote(Drive)),
    ("setHivePurpose", Remote(Drive)),
    // A bug's other conversation (H13): the same power as making a bug.
    ("setHiveThread", Remote(Drive)),
    // Tidying a bug's notes at night (H14): a switch on its row, like pausing.
    ("setHiveTidyNotes", Remote(Drive)),
    // Putting off a "Needs you" line (H19), like snoozing a session.
    ("snoozeHiveNeed", Remote(Drive)),
    // The person's own templates (H18): rules a new bug starts from, which
    // `setHiveBug` and `WriteHiveFile` can give one already.
    ("saveHiveTemplate", Remote(Drive)),
    ("removeHiveTemplate", Remote(Drive)),
    // Moving a session into a bug's crew and out again (H4).
    ("adoptIntoCrew", Remote(Drive)),
    ("releaseFromCrew", Remote(Drive)),
    ("setChatSettleOnMerge", Remote(Drive)),
    ("setChatLimitResume", Remote(Drive)),
    ("linkChatPullRequest", Remote(Drive)),
    ("unlinkChatPullRequest", Remote(Drive)),
    // "This work went on in …" (DAN-130), written and dismissed.
    ("setChatContinuedTo", Remote(Drive)),
    // The composer's model and reasoning picks, and the branch label.
    ("setChatConfig", Remote(Drive)),
    ("setChatBranch", Remote(Drive)),
    ("renameSpace", Remote(Drive)),
    ("changeSidebarPin", Remote(Drive)),
    // Pointing a project or a session at a folder is like adding a repo.
    ("createSpace", Remote(Workspace)),
    ("setChatCwd", Remote(Workspace)),
    // Deleting can't be undone (a phone settles sessions instead), and the
    // device rows describe the account's other machines.
    ("deleteChat", Remote(Admin)),
    // Recently deleted: a delete stops the session and hides it everywhere,
    // and removing it for good can't be undone. A restore only brings back.
    ("trashChat", Remote(Admin)),
    ("purgeChat", Remote(Admin)),
    ("restoreChat", Remote(Drive)),
    ("deleteSpace", Remote(Admin)),
    ("renameDevice", Remote(Admin)),
    ("removeDevice", Remote(Admin)),
    // Which devices agents may use is the person's call at the host.
    ("setMesh", LocalOnly),
    ("setSettleOnMerge", LocalOnly),
    ("setSettleIdleDays", LocalOnly),
    ("setLimitResume", LocalOnly),
    ("setTurnRetry", LocalOnly),
    ("setPromptSuggestions", LocalOnly),
    // Auto-fix CI makes the host send its own messages, which push code:
    // the desktop's call for now (IM4).
    ("setAutoFixCi", LocalOnly),
    ("setChatAutoFixCi", LocalOnly),
    // Tooling and seeds.
    ("setChatActivity", LocalOnly),
    ("setChatHost", LocalOnly),
    // A bug's host publishes what its digest says needs the person (the
    // Hive): its own Halterio server writes it after the agent's `hive_file`.
    ("setHiveNeeds", LocalOnly),
];

/// Parameters no paired device may send, whatever the method and its scopes:
/// each one makes the host act on the account rather than on itself or the
/// device a call names.
pub const LOCAL_ONLY_PARAMS: &[&str] = &[
    // An account call to a Cloud computer's card on Settings → Providers
    // (`engine::cloud_accounts::wants_keys`): it lists, switches and forgets
    // the account vault's Cloud API keys and Claude plan token.
    "cloudKeys",
    // A Cloud computer by its account id (`createChat {cloud}`,
    // `ResolveCloudComputer`): one that may not be paired with the host yet,
    // which the host would then start and pair with. Only the person at the
    // host (or the account's own relay) may make it pair; a paired device
    // names a Cloud computer the host already reaches, by its device id.
    "cloudComputerId",
];

static TABLE: LazyLock<HashMap<&'static str, Rule>> =
    LazyLock::new(|| RULES.iter().copied().collect());

static MUTATE_TABLE: LazyLock<HashMap<&'static str, Rule>> =
    LazyLock::new(|| MUTATE_OPS.iter().copied().collect());

/// The rule for `method`. Unknown methods are [`Rule::LocalOnly`].
pub fn rule(method: &str) -> Rule {
    TABLE.get(method).copied().unwrap_or(LocalOnly)
}

/// The rule for a `Mutate` op. Unknown ops are [`Rule::LocalOnly`].
pub fn mutate_rule(op: &str) -> Rule {
    MUTATE_TABLE.get(op).copied().unwrap_or(LocalOnly)
}

/// Methods refused to a device whose session comes through the account relay:
/// what they carry is the size of the pages somebody browses, and
/// docs/preview-networking.md promises that it never crosses Halterio's
/// servers.
pub const DIRECT_ONLY: &[&str] = &[
    methods::WATCH_HOST_PREVIEWS,
    methods::OPEN_PREVIEW_TUNNEL,
    methods::SEND_PREVIEW_TUNNEL,
];

/// Why a paired device can't make a call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    #[error("{method} is not available to paired devices")]
    LocalOnly { method: String },
    #[error("{method} needs the {scope} scope")]
    MissingScope { method: String, scope: Scope },
    /// A paired device controls the host it paired with (and the devices the
    /// host relays for it, [`Relay`]), not the devices the host's account
    /// can reach.
    #[error("paired devices can't forward calls to other devices")]
    Forward,
    /// [`DIRECT_ONLY`].
    #[error("{method} needs a direct connection to this computer")]
    DirectOnly { method: String },
}

/// What a device the host relays for is ([`Relay`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relayed {
    /// Reached with the device's own scopes: a Windows host's WSL distro
    /// (docs/design/wsl.md §2.9).
    Device,
    /// One of the host's own Cloud computers (design §5.3a): reached only
    /// by a device holding [`Scope::Cloud`], and then with its other scopes
    /// as they are.
    CloudComputer,
}

/// The devices a host passes its paired devices' calls on to, besides
/// itself: `None` for any other id. The scope check happens here, on the
/// host the device paired with; the relayed device trusts that host fully.
pub type Relay = std::sync::Arc<dyn Fn(&str) -> Option<Relayed> + Send + Sync>;

/// Decide whether a device holding `scopes` may call `method` with `params`
/// on the host whose device id is `host_device_id`, which relays for no one.
pub fn check(
    scopes: Scopes,
    host_device_id: &str,
    method: &str,
    params: &serde_json::Value,
) -> Result<(), Denied> {
    check_relayed(scopes, host_device_id, &|_| None, method, params)
}

/// [`check`], where a call may also name a device that `relays` says the
/// host passes calls on to. The same scopes apply there, and a Cloud
/// computer also needs [`Scope::Cloud`].
pub fn check_relayed(
    scopes: Scopes,
    host_device_id: &str,
    relays: &dyn Fn(&str) -> Option<Relayed>,
    method: &str,
    params: &serde_json::Value,
) -> Result<(), Denied> {
    let on_host = Target {
        host: host_device_id,
        relays,
        scopes,
    };
    match rule(method) {
        LocalOnly => {
            return Err(Denied::LocalOnly {
                method: method.to_string(),
            });
        }
        Remote(scope) if !scopes.contains(scope) => {
            return Err(Denied::MissingScope {
                method: method.to_string(),
                scope,
            });
        }
        Remote(_) => {}
    }
    if let Some((_, scope)) = ALSO_NEEDS
        .iter()
        .find(|(also, scope)| *also == method && !scopes.contains(*scope))
    {
        return Err(Denied::MissingScope {
            method: method.to_string(),
            scope: *scope,
        });
    }
    // A parameter that turns a remote method into an account-wide one.
    if let Some(param) = LOCAL_ONLY_PARAMS
        .iter()
        .find(|param| params.get(**param).is_some_and(|v| !v.is_null()))
    {
        return Err(Denied::LocalOnly {
            method: format!("{method} with {param}"),
        });
    }
    if method == methods::MUTATE {
        check_mutate(scopes, &on_host, params)?;
    }
    // The engine forwards a call whose `targetDeviceId` names another device
    // over the account relay (`engine::rpc::forwardable`).
    on_host.allows(params.get("targetDeviceId"))
}

/// The devices a call may name: the host, and those it relays for this
/// device's scopes.
struct Target<'a> {
    host: &'a str,
    relays: &'a dyn Fn(&str) -> Option<Relayed>,
    scopes: Scopes,
}

impl Target<'_> {
    fn allows(&self, device: Option<&serde_json::Value>) -> Result<(), Denied> {
        let target = match device {
            None | Some(serde_json::Value::Null) => return Ok(()),
            Some(serde_json::Value::String(target)) => target,
            Some(_) => return Err(Denied::Forward),
        };
        if target == self.host {
            return Ok(());
        }
        match (self.relays)(target) {
            Some(Relayed::Device) => Ok(()),
            Some(Relayed::CloudComputer) if self.scopes.contains(Cloud) => Ok(()),
            // Without `cloud` a Cloud computer is any other device: the
            // answer doesn't say it is one.
            Some(Relayed::CloudComputer) | None => Err(Denied::Forward),
        }
    }
}

/// A `Mutate` call, whose `drive` scope is already checked.
fn check_mutate(
    scopes: Scopes,
    on_host: &Target<'_>,
    params: &serde_json::Value,
) -> Result<(), Denied> {
    // The op is the device's string: name it in errors only once it's known.
    let op = params
        .get("op")
        .and_then(|op| op.as_str())
        .filter(|op| MUTATE_TABLE.contains_key(op));
    let Some(op) = op else {
        return Err(Denied::LocalOnly {
            method: format!("{} with this op", methods::MUTATE),
        });
    };
    let method = || format!("{} {op}", methods::MUTATE);
    match mutate_rule(op) {
        LocalOnly => return Err(Denied::LocalOnly { method: method() }),
        Remote(scope) if !scopes.contains(scope) => {
            return Err(Denied::MissingScope {
                method: method(),
                scope,
            });
        }
        Remote(_) => {}
    }
    if op == "createChat" {
        // The person's cloud provider bills for a Cloud session (design
        // §5.3a).
        if params.get("cloud").and_then(|c| c.as_bool()) == Some(true) && !scopes.contains(Cloud) {
            return Err(Denied::MissingScope {
                method: format!("{} createChat on Cloud", methods::MUTATE),
                scope: Cloud,
            });
        }
        // Pointing a new session at a folder is like `setChatCwd` (D-07);
        // a project-less chat's own scratch folder (`~` or one under
        // `~/.halterio/scratch`, which the host makes) isn't.
        let cwd = params.get("cwd").filter(|cwd| !cwd.is_null());
        let own_folder = cwd.is_none_or(|cwd| {
            cwd.as_str().is_some_and(|cwd| {
                params.get("spaceId").is_none_or(serde_json::Value::is_null)
                    && halterio_proto::projectless::is_projectless_cwd(Some(cwd))
            })
        });
        if !own_folder && !scopes.contains(Workspace) {
            return Err(Denied::MissingScope {
                method: format!("{} createChat in a folder", methods::MUTATE),
                scope: Workspace,
            });
        }
        // A project-less chat names its host; it must be this one (or one it
        // relays for). A Cloud one may name the Cloud computer it goes to.
        on_host.allows(params.get("deviceId"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::json;

    use super::*;

    #[test]
    fn a_paired_device_never_names_a_cloud_computer_by_its_account_id() {
        let cloud = Scopes::computer().with(Scope::Cloud).with(Scope::Admin);
        let create = json!({"op": "createChat", "chatId": "c", "cloud": true,
            "cloudComputerId": "cc-1"});
        assert!(matches!(
            check(cloud, "host", methods::MUTATE, &create),
            Err(Denied::LocalOnly { .. })
        ));
        assert!(matches!(
            check(
                cloud,
                "host",
                methods::RESOLVE_CLOUD_COMPUTER,
                &json!({"cloudComputerId": "cc-1"})
            ),
            Err(Denied::LocalOnly { .. })
        ));
        // By a device the host relays (a Cloud computer it reaches), as before.
        let relays = |id: &str| (id == "cc-dev").then_some(Relayed::CloudComputer);
        let by_device = json!({"op": "createChat", "chatId": "c", "cloud": true,
            "deviceId": "cc-dev"});
        assert_eq!(
            check_relayed(cloud, "host", &relays, methods::MUTATE, &by_device),
            Ok(())
        );
        // A chat op that names its host must name one the device may reach.
        let delete = |target: &str| {
            json!({"op": "deleteChat", "chatId": "c",
            "targetDeviceId": target})
        };
        assert_eq!(
            check_relayed(cloud, "host", &relays, methods::MUTATE, &delete("cc-dev")),
            Ok(())
        );
        assert!(check_relayed(cloud, "host", &relays, methods::MUTATE, &delete("other")).is_err());
    }

    #[test]
    fn acting_on_a_limit_wait_takes_drive_and_stays_on_the_host() {
        let host =
            |target: &str| json!({"chatId": "c", "action": "resumeNow", "targetDeviceId": target});
        let check = |scopes, params| check(scopes, "host", methods::LIMIT_RESUME, &params);
        assert_eq!(check(Scopes::phone(), host("host")), Ok(()));
        assert!(check(Scopes::NONE.with(Scope::Observe), host("host")).is_err());
        assert!(check(Scopes::phone(), host("another-device")).is_err());
    }

    /// A bug's rules are read with `observe` and written only with `drive`,
    /// on the host the device reaches.
    #[test]
    fn editing_a_bugs_rules_takes_drive_and_stays_on_the_host() {
        let write = |target: &str| {
            json!({"chatId": "c", "file": "RULES.md", "content": "- x\n", "base": "",
            "targetDeviceId": target})
        };
        let check = |scopes, params| check(scopes, "host", methods::WRITE_HIVE_FILE, &params);
        let observe = Scopes::NONE.with(Scope::Observe);
        assert_eq!(
            check(observe, write("host")),
            Err(Denied::MissingScope {
                method: methods::WRITE_HIVE_FILE.into(),
                scope: Drive
            })
        );
        assert_eq!(
            super::check(observe, "host", methods::HIVE_FILES, &json!({"chatId": "c"})),
            Ok(()),
            "reading stays observe"
        );
        assert_eq!(check(Scopes::NONE.with(Scope::Drive), write("host")), Ok(()));
        assert_eq!(check(Scopes::phone(), write("host")), Ok(()));
        assert!(check(Scopes::phone(), write("another-device")).is_err());
    }

    #[test]
    fn every_method_has_exactly_one_rule() {
        let mut seen = BTreeMap::new();
        for (method, _) in RULES {
            *seen.entry(*method).or_insert(0) += 1;
        }
        let twice: Vec<_> = seen
            .iter()
            .filter(|(_, n)| **n > 1)
            .map(|(m, _)| m)
            .collect();
        assert!(twice.is_empty(), "classified more than once: {twice:?}");

        let all: BTreeSet<&str> = methods::ALL.iter().copied().collect();
        let ruled: BTreeSet<&str> = seen.keys().copied().collect();
        let missing: Vec<_> = all.difference(&ruled).collect();
        assert!(
            missing.is_empty(),
            "add these methods to policy::RULES (a Scope, or LocalOnly): {missing:?}"
        );
        let stale: Vec<_> = ruled.difference(&all).collect();
        assert!(stale.is_empty(), "not RPC methods: {stale:?}");
    }

    /// Continuing a session moves its conversation and starts another one:
    /// neither half alone lets a device do it (DAN-130).
    #[test]
    fn a_continuation_needs_both_of_its_scopes() {
        for (method, first, second) in [
            (methods::PREPARE_CHAT_CONTINUATION, Workspace, Observe),
            (methods::START_CHAT_CONTINUATION, Workspace, Drive),
        ] {
            let ask = |scopes| check(scopes, "host", method, &json!({}));
            for (held, missing) in [(first, second), (second, first)] {
                assert_eq!(
                    ask(Scopes::NONE.with(held)),
                    Err(Denied::MissingScope {
                        method: method.into(),
                        scope: missing
                    })
                );
            }
            assert_eq!(ask(Scopes::NONE.with(first).with(second)), Ok(()));
        }
        for (method, _) in ALSO_NEEDS {
            assert!(matches!(rule(method), Remote(_)), "{method}");
        }
    }

    /// The design's "local only" list (§5.2, §5.3 and the engine's own
    /// relay refusals) must never become reachable by adding a scope.
    #[test]
    fn sensitive_methods_stay_local() {
        for method in [
            methods::SIGN_IN,
            methods::SIGN_OUT,
            methods::STOP_ENGINE,
            methods::RELAY_COMMAND,
            methods::COMPUTER_USE_ACTION,
            methods::SET_COMPUTER_USE_ENABLED,
            methods::SET_COMPUTER_USE_PERSONAL_DATA,
            methods::SET_COMPUTER_USE_CLIPBOARD_SECRETS,
            methods::SET_COMPUTER_USE_HIDDEN_DESKTOP,
            methods::OPEN_SIMULATOR,
            methods::DESIGN_OPEN,
            methods::PUBLISH_VISUAL,
            methods::PUBLISH_IMAGE,
            methods::OPEN_DIALOG,
            methods::PUBLISH_HTML,
            methods::PREVIEW_HTML,
            methods::REQUEST_SECRET,
            methods::GET_SESSION_CONNECTORS,
            methods::REVEAL_PROJECT_VARIABLE,
            methods::VAULT_PUT_API_KEY,
            methods::VAULT_AUTHORIZE,
            methods::CLOUD_PROVIDER_CONNECT_START,
            methods::CLOUD_PROVIDER_PUT_KEY,
            methods::SET_CLOUD_USE,
            methods::CLOUD_ENABLE,
            methods::GITHUB_CONNECT_START,
            methods::BEGIN_PAIRING,
            methods::APPROVE_PAIRING,
            methods::UPDATE_PAIRED_DEVICE,
            methods::SET_REMOTE_ACCESS,
            methods::SET_ALLOW_OLDER_APPS,
            methods::SET_WSL_DISTRO_ENABLED,
            // A whole conversation goes to another computer.
            methods::CONTINUE_CHAT,
            // H15: a paired device can't inject an outside call.
            methods::DELIVER_AUTOMATION_WEBHOOK,
            // A paired device can't inject a bot task either.
            methods::DELIVER_BOT_TASK,
        ] {
            assert_eq!(rule(method), LocalOnly, "{method}");
            let every: Scopes = Scope::EVERY.into_iter().collect();
            assert!(
                check(every, "host", method, &json!({})).is_err(),
                "{method}"
            );
        }
    }

    #[test]
    fn design_examples_need_their_scopes() {
        for (method, scope) in [
            (methods::WATCH_CHATS, Observe),
            (methods::WATCH_DOC_MESSAGES, Observe),
            (methods::LIST_MODELS, Observe),
            (methods::QUEUE_COMMAND, Drive),
            (methods::UPLOAD_COMMIT, Drive),
            (methods::RESOLVE_DIALOG, Drive),
            (methods::GET_CHECKOUT_DIFF, Review),
            (methods::LIST_GIT_HISTORY, Review),
            (methods::READ_WORKSPACE_FILE, Workspace),
            (methods::WRITE_WORKSPACE_FILE, Workspace),
            (methods::DISCARD_WORKING_TREE, Workspace),
            (methods::COMMIT_CHECKOUT, Workspace),
            (methods::PULL_CHECKOUT, Workspace),
            (methods::RUN_PROJECT_ACTION, Workspace),
            (methods::LIST_AUTOMATIONS, Observe),
            (methods::RUN_AUTOMATION, Drive),
            (methods::SET_AUTOMATION_WEBHOOK_KEY, Admin),
            (methods::GET_BOT_TASK_SETTINGS, Observe),
            (methods::SET_BOT_TASK_SETTINGS, Admin),
            (methods::WRITE_HIVE_FILE, Drive),
            (methods::HIVE_OUTCOME, Drive),
            (methods::APPROVE_HIVE_OUTCOME, Admin),
            (methods::RESOLVE_AUTOMATION_CHANGE, Admin),
            (methods::SAVE_AUTOMATION, Admin),
            (methods::OPEN_TERMINAL, Terminal),
            (methods::WRITE_TERMINAL, Terminal),
            (methods::RUN_CHAT_PROGRAM, Terminal),
            (methods::WATCH_CHAT_PROGRAMS, Terminal),
            (methods::READ_CHAT_PROGRAM_OUTPUT, Terminal),
            (methods::STOP_CHAT_PROGRAM, Terminal),
            (methods::INSTALL_HARNESS, Admin),
            (methods::APPLY_UPDATE, Drive),
            (methods::START_AGENT_LOGIN, Admin),
        ] {
            assert_eq!(rule(method), Remote(scope), "{method}");
            let without: Scopes = Scope::EVERY.into_iter().filter(|s| *s != scope).collect();
            assert_eq!(
                check(without, "host", method, &json!({})),
                Err(Denied::MissingScope {
                    method: method.to_string(),
                    scope
                })
            );
            assert_eq!(
                check(Scopes::NONE.with(scope), "host", method, &json!({})),
                Ok(())
            );
        }
    }

    /// Design §5.3: `drive` creates, renames, archives and marks sessions
    /// seen. Deleting and the device rows are opt-in, and tooling ops never
    /// leave the host.
    #[test]
    fn mutate_ops_need_their_own_scopes() {
        let mutate = |scopes, params| check(scopes, "host", methods::MUTATE, &params);
        let phone = Scopes::phone();
        for op in [
            "createChat",
            "renameChat",
            "setChatArchived",
            "markChatSeen",
            "setChatSnooze",
            "setChatNotifyLevel",
            "setHiveBug",
            "removeHiveBug",
            "setHivePullRequestNews",
            "setHivePaused",
            "setHivePurpose",
            "setHiveThread",
            "setHiveTidyNotes",
            "snoozeHiveNeed",
            "saveHiveTemplate",
            "removeHiveTemplate",
            "adoptIntoCrew",
            "releaseFromCrew",
            "setChatContinuedTo",
            "setChatSettleOnMerge",
            "setChatLimitResume",
            "linkChatPullRequest",
            "unlinkChatPullRequest",
        ] {
            assert_eq!(
                mutate(phone, json!({"op": op, "chatId": "c"})),
                Ok(()),
                "{op}"
            );
        }
        assert_eq!(
            mutate(phone, json!({"op": "deleteSpace", "spaceId": "s"})),
            Err(Denied::MissingScope {
                method: "Mutate deleteSpace".into(),
                scope: Admin
            })
        );
        assert_eq!(
            mutate(phone, json!({"op": "createSpace"})),
            Err(Denied::MissingScope {
                method: "Mutate createSpace".into(),
                scope: Workspace
            })
        );
        assert_eq!(
            mutate(Scopes::computer(), json!({"op": "createSpace"})),
            Ok(())
        );
        let every: Scopes = Scope::EVERY.into_iter().collect();
        assert_eq!(mutate(every, json!({"op": "deleteChat"})), Ok(()));
        // An op needs `drive` as well as its own scope.
        assert!(matches!(
            mutate(Scopes::NONE.with(Admin), json!({"op": "deleteChat"})),
            Err(Denied::MissingScope { scope: Drive, .. })
        ));
        assert_eq!(
            mutate(every, json!({"op": "setChatHost"})),
            Err(Denied::LocalOnly {
                method: "Mutate setChatHost".into()
            })
        );
        // Unknown, missing or odd ops are denied without echoing them.
        for params in [json!({"op": "dropEverything"}), json!({}), json!({"op": 7})] {
            assert_eq!(
                mutate(every, params),
                Err(Denied::LocalOnly {
                    method: "Mutate with this op".into()
                })
            );
        }
    }

    #[test]
    fn created_chats_stay_on_the_host_and_off_cloud() {
        let create = |params| check(Scopes::phone(), "host-1", methods::MUTATE, &params);
        assert_eq!(
            create(json!({"op": "createChat", "chatId": "c", "deviceId": "host-1"})),
            Ok(())
        );
        assert_eq!(
            create(json!({"op": "createChat", "chatId": "c", "cloud": false})),
            Ok(())
        );
        assert_eq!(
            create(json!({"op": "createChat", "chatId": "c", "deviceId": "laptop"})),
            Err(Denied::Forward)
        );
        assert_eq!(
            create(json!({"op": "createChat", "chatId": "c", "cloud": true})),
            Err(Denied::MissingScope {
                method: "Mutate createChat on Cloud".into(),
                scope: Cloud
            })
        );
    }

    /// Security review 2026-11-26, D-07: pointing a new session at a folder
    /// is like `setChatCwd` (`workspace`); its own scratch folder isn't.
    #[test]
    fn a_created_chat_s_folder_needs_workspace() {
        let create = |scopes, params| check(scopes, "host-1", methods::MUTATE, &params);
        let in_folder =
            json!({"op": "createChat", "chatId": "c", "deviceId": "host-1", "cwd": "/Users/x"});
        assert_eq!(
            create(Scopes::phone(), in_folder.clone()),
            Err(Denied::MissingScope {
                method: "Mutate createChat in a folder".into(),
                scope: Workspace
            })
        );
        assert_eq!(create(Scopes::computer(), in_folder), Ok(()));
        for cwd in [json!(null), json!("~"), json!("~/.halterio/scratch/2026-11-26-abc")] {
            let params =
                json!({"op": "createChat", "chatId": "c", "deviceId": "host-1", "cwd": cwd});
            assert_eq!(create(Scopes::phone(), params), Ok(()), "{cwd}");
        }
        let in_project =
            json!({"op": "createChat", "chatId": "c", "spaceId": "s", "cwd": "/w/app-wt"});
        assert!(create(Scopes::phone(), in_project.clone()).is_err());
        assert_eq!(create(Scopes::computer(), in_project), Ok(()));
    }

    /// D-07: a new GitHub repository is configuration (`admin`).
    #[test]
    fn creating_a_repository_needs_admin() {
        assert_eq!(rule(methods::CREATE_REPO), Remote(Admin));
    }

    #[test]
    fn unknown_methods_are_denied() {
        let every: Scopes = Scope::EVERY.into_iter().collect();
        assert_eq!(rule("NotAMethod"), LocalOnly);
        assert!(matches!(
            check(every, "host", "NotAMethod", &json!({})),
            Err(Denied::LocalOnly { .. })
        ));
    }

    #[test]
    fn defaults_leave_terminal_and_admin_opt_in() {
        let phone = Scopes::phone();
        assert!(phone.contains(Observe) && phone.contains(Drive) && phone.contains(Review));
        assert!(!phone.contains(Workspace));
        let computer = Scopes::computer();
        assert!(computer.contains(Workspace));
        for scopes in [phone, computer] {
            assert!(!scopes.contains(Terminal) && !scopes.contains(Admin));
        }
        // A phone with the defaults can watch and send, not read files.
        assert!(check(phone, "host", methods::QUEUE_COMMAND, &json!({})).is_ok());
        assert!(check(phone, "host", methods::READ_WORKSPACE_FILE, &json!({})).is_err());
    }

    #[test]
    fn calls_stay_on_the_host() {
        let scopes = Scopes::phone();
        let call = |params| check(scopes, "host-1", methods::QUEUE_COMMAND, &params);
        assert_eq!(call(json!({"chatId": "c"})), Ok(()));
        assert_eq!(call(json!({"targetDeviceId": null})), Ok(()));
        assert_eq!(call(json!({"targetDeviceId": "host-1"})), Ok(()));
        assert_eq!(
            call(json!({"targetDeviceId": "laptop"})),
            Err(Denied::Forward)
        );
        assert_eq!(call(json!({"targetDeviceId": 7})), Err(Denied::Forward));
        // Scope comes first: an unscoped call doesn't learn about forwarding.
        assert!(matches!(
            check(
                scopes,
                "host-1",
                methods::OPEN_TERMINAL,
                &json!({"targetDeviceId": "x"})
            ),
            Err(Denied::MissingScope { .. })
        ));
    }

    #[test]
    fn calls_may_name_a_relayed_device_with_the_same_scopes() {
        let wsl = |id: &str| (id == "wsl-ubuntu").then_some(Relayed::Device);
        let check = |scopes, method, params| check_relayed(scopes, "host-1", &wsl, method, &params);
        let phone = Scopes::phone();
        let queue = |target: &str| json!({"chatId": "c", "targetDeviceId": target});
        assert_eq!(
            check(phone, methods::QUEUE_COMMAND, queue("wsl-ubuntu")),
            Ok(())
        );
        assert_eq!(
            check(phone, methods::QUEUE_COMMAND, queue("host-1")),
            Ok(())
        );
        assert_eq!(
            check(phone, methods::QUEUE_COMMAND, queue("laptop")),
            Err(Denied::Forward)
        );
        // The host's grant bounds what reaches the distro.
        assert!(matches!(
            check(
                phone,
                methods::OPEN_TERMINAL,
                json!({"targetDeviceId": "wsl-ubuntu"})
            ),
            Err(Denied::MissingScope { .. })
        ));
        let chat = |device: &str| json!({"op": "createChat", "deviceId": device});
        assert_eq!(check(phone, methods::MUTATE, chat("wsl-ubuntu")), Ok(()));
        assert_eq!(
            check(phone, methods::MUTATE, chat("laptop")),
            Err(Denied::Forward)
        );
        // Without a relay, nothing changes.
        assert_eq!(
            super::check(
                phone,
                "host-1",
                methods::QUEUE_COMMAND,
                &queue("wsl-ubuntu")
            ),
            Err(Denied::Forward)
        );
    }

    /// The host's relay in the Cloud tests: a WSL distro and a Cloud
    /// computer. Any other id (another paired host, an account device) is
    /// nobody's to reach.
    fn cloud_relay(id: &str) -> Option<Relayed> {
        match id {
            "wsl-ubuntu" => Some(Relayed::Device),
            "cc-dev" => Some(Relayed::CloudComputer),
            _ => None,
        }
    }

    fn every() -> Scopes {
        Scope::EVERY.into_iter().collect()
    }

    fn without_cloud() -> Scopes {
        every().iter().filter(|s| *s != Cloud).collect()
    }

    #[test]
    fn the_cloud_scope_opens_four_methods_and_nothing_else_account_wide() {
        let opened = [
            methods::CLOUD_COMPUTERS,
            methods::CLOUD_COMPUTER_START,
            methods::CLOUD_COMPUTER_STOP,
            methods::RESOLVE_CLOUD_COMPUTER,
        ];
        for method in opened {
            assert_eq!(rule(method), Remote(Cloud), "{method}");
            assert_eq!(
                check(Scopes::NONE.with(Cloud), "host", method, &json!({})),
                Ok(()),
                "{method}"
            );
            // Every other scope together still isn't enough.
            assert_eq!(
                check(without_cloud(), "host", method, &json!({})),
                Err(Denied::MissingScope {
                    method: method.to_string(),
                    scope: Cloud
                }),
                "{method}"
            );
        }
        let cloud_only: Vec<_> = RULES
            .iter()
            .filter(|(_, rule)| *rule == Remote(Cloud))
            .map(|(m, _)| *m)
            .collect();
        assert_eq!(cloud_only, opened, "cloud grants exactly these");
        for method in [
            methods::CLOUD_STATUS,
            methods::CLOUD_ENABLE,
            methods::CLOUD_DELETE,
            methods::CLOUD_SESSIONS,
            methods::CLOUD_SESSION_WAKE,
            methods::CLOUD_SESSION_SLEEP,
            methods::CLOUD_SESSION_DELETE,
            methods::CLOUD_PROVIDERS,
            methods::CLOUD_PROVIDER_CONNECT_START,
            methods::CLOUD_PROVIDER_CONNECT_POLL,
            methods::CLOUD_PROVIDER_PUT_KEY,
            methods::CLOUD_PROVIDER_DEFAULT,
            methods::CLOUD_PROVIDER_DISCONNECT,
            methods::SET_CLOUD_USE,
            methods::CLOUD_COMPUTER_ADD,
            methods::CLOUD_COMPUTER_UPDATE,
            methods::CLOUD_COMPUTER_DELETE,
            methods::CLOUD_COMPUTER_CONNECT,
            methods::CLOUD_COMPUTER_SCREEN,
            methods::CLOUD_COMPUTER_OPEN_LINK,
            methods::CLOUD_VAULT_ENROLL,
            methods::BOT_ACCOUNT_SETTINGS,
            methods::BOT_SET_TARGET,
            methods::BOT_TASKS,
            methods::BOT_LINEAR_INSTALL,
            methods::BOT_LINK_GITHUB,
            methods::BOT_UNLINK,
            methods::VAULT_STATUS,
            methods::VAULT_PUT_API_KEY,
            methods::VAULT_AUTHORIZE,
            methods::VAULT_DISCONNECT,
            methods::VAULT_REVOKE_DEVICE,
            methods::GITHUB_CONNECT_START,
            methods::LIST_GITHUB_REPOS,
            methods::LIST_CLOUD_BRANCHES,
            methods::AUTH_STATUS,
            methods::SIGN_IN,
        ] {
            assert_eq!(rule(method), LocalOnly, "{method}");
            assert!(
                matches!(
                    check(every(), "host", method, &json!({})),
                    Err(Denied::LocalOnly { .. })
                ),
                "{method}"
            );
        }
    }

    #[test]
    fn a_cloud_session_needs_drive_and_cloud() {
        let create = |scopes, params| check(scopes, "host-1", methods::MUTATE, &params);
        let cloud_chat = json!({"op": "createChat", "chatId": "c", "cloud": true});
        let phone_cloud = Scopes::phone().with(Cloud);
        assert_eq!(create(phone_cloud, cloud_chat.clone()), Ok(()));
        // Without cloud: every other scope still can't.
        assert!(matches!(
            create(without_cloud(), cloud_chat.clone()),
            Err(Denied::MissingScope { scope: Cloud, .. })
        ));
        // Cloud alone isn't drive.
        assert!(matches!(
            create(Scopes::NONE.with(Cloud), cloud_chat),
            Err(Denied::MissingScope { scope: Drive, .. })
        ));
        // Naming the Cloud computer to use; never any other device.
        let on = |device: &str| json!({"op": "createChat", "chatId": "c", "cloud": true, "deviceId": device});
        let relayed = |scopes, params| {
            check_relayed(scopes, "host-1", &cloud_relay, methods::MUTATE, &params)
        };
        assert_eq!(relayed(phone_cloud, on("cc-dev")), Ok(()));
        assert_eq!(relayed(phone_cloud, on("laptop")), Err(Denied::Forward));
        assert!(relayed(Scopes::phone(), on("cc-dev")).is_err());
    }

    #[test]
    fn without_cloud_every_path_to_a_cloud_computer_is_denied() {
        let call =
            |scopes, method, params| check_relayed(scopes, "host-1", &cloud_relay, method, &params);
        let scopes = without_cloud();
        // Calls that name it.
        for method in [
            methods::QUEUE_COMMAND,
            methods::WATCH_DOC_MESSAGES,
            methods::LIST_HARNESSES,
            methods::GET_CHECKOUT_DIFF,
            methods::OPEN_TERMINAL,
            methods::READ_WORKSPACE_FILE,
            methods::INSTALL_HARNESS,
        ] {
            assert_eq!(
                call(
                    scopes,
                    method,
                    json!({"chatId": "c", "targetDeviceId": "cc-dev"})
                ),
                Err(Denied::Forward),
                "{method}"
            );
        }
        // A chat created there, plain or Cloud.
        assert_eq!(
            call(
                scopes,
                methods::MUTATE,
                json!({"op": "createChat", "chatId": "c", "deviceId": "cc-dev"})
            ),
            Err(Denied::Forward)
        );
        assert!(
            call(
                scopes,
                methods::MUTATE,
                json!({"op": "createChat", "chatId": "c", "cloud": true, "deviceId": "cc-dev"})
            )
            .is_err()
        );
        // The four Cloud methods.
        for method in [
            methods::CLOUD_COMPUTERS,
            methods::CLOUD_COMPUTER_START,
            methods::CLOUD_COMPUTER_STOP,
            methods::RESOLVE_CLOUD_COMPUTER,
        ] {
            assert!(
                call(scopes, method, json!({"id": "cc-1"})).is_err(),
                "{method}"
            );
        }
        // The WSL distro is still reached as before.
        assert_eq!(
            call(
                Scopes::phone(),
                methods::QUEUE_COMMAND,
                json!({"targetDeviceId": "wsl-ubuntu"})
            ),
            Ok(())
        );
    }

    #[test]
    fn cloud_reaches_the_cloud_computer_with_the_device_s_other_scopes_only() {
        let call =
            |scopes, method, params| check_relayed(scopes, "host-1", &cloud_relay, method, &params);
        let phone = Scopes::phone().with(Cloud);
        let there = |extra: serde_json::Value| {
            let mut params = json!({"chatId": "c", "targetDeviceId": "cc-dev"});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            params
        };
        // What a phone does with a session there.
        for method in [
            methods::QUEUE_COMMAND,
            methods::QUEUE_MESSAGE,
            methods::WATCH_DOC_MESSAGES,
            methods::WATCH_QUEUE,
            methods::LIST_HARNESSES,
            methods::LIST_MODELS,
            methods::GET_CHECKOUT_DIFF,
            methods::WATCH_CHECKOUT_DIFF_STATS,
            methods::GET_CHANGE_REQUEST,
            methods::POST_CHANGE_REQUEST_COMMENT,
        ] {
            assert_eq!(call(phone, method, there(json!({}))), Ok(()), "{method}");
        }
        // Cloud is not terminal, workspace or admin there.
        for (method, scope) in [
            (methods::OPEN_TERMINAL, Terminal),
            (methods::WRITE_TERMINAL, Terminal),
            (methods::READ_WORKSPACE_FILE, Workspace),
            (methods::WRITE_WORKSPACE_FILE, Workspace),
            (methods::CLONE_REPO, Workspace),
            (methods::RUN_PROJECT_ACTION, Workspace),
            (methods::INSTALL_HARNESS, Admin),
            (methods::START_AGENT_LOGIN, Admin),
        ] {
            assert_eq!(
                call(phone, method, there(json!({}))),
                Err(Denied::MissingScope {
                    method: method.to_string(),
                    scope
                }),
                "{method}"
            );
        }
        for (op, scope) in [
            ("deleteChat", Admin),
            ("createSpace", Workspace),
            ("setChatCwd", Workspace),
        ] {
            assert!(
                matches!(
                    call(
                        phone,
                        methods::MUTATE,
                        json!({"op": op, "chatId": "c", "deviceId": "cc-dev"})
                    ),
                    Err(Denied::MissingScope { scope: s, .. }) if s == scope
                ),
                "{op}"
            );
        }
        // Local-only stays local-only on the Cloud computer too.
        assert!(matches!(
            call(every(), methods::SIGN_IN, there(json!({}))),
            Err(Denied::LocalOnly { .. })
        ));
    }

    /// `cloudKeys` turns an account call to a Cloud computer into one on the
    /// account's vault (its Cloud API keys and Claude plan token): no
    /// device reaches it, whatever it holds, on any device it names.
    #[test]
    fn no_scope_reaches_the_vault_through_cloud_keys() {
        let call = |method, params| check_relayed(every(), "host-1", &cloud_relay, method, &params);
        for method in [
            methods::LIST_AGENT_ACCOUNTS,
            methods::ACTIVATE_AGENT_ACCOUNT,
            methods::FORGET_AGENT_ACCOUNT,
        ] {
            for target in [None, Some("host-1"), Some("cc-dev"), Some("wsl-ubuntu")] {
                for keys in [json!(true), json!(false), json!("yes")] {
                    let mut params = json!({
                        "harness": "claude-code",
                        "accountId": "anthropic-key:k1",
                        "cloudKeys": keys,
                    });
                    if let Some(target) = target {
                        params["targetDeviceId"] = target.into();
                    }
                    assert_eq!(
                        call(method, params),
                        Err(Denied::LocalOnly {
                            method: format!("{method} with cloudKeys")
                        }),
                        "{method} on {target:?}"
                    );
                }
            }
            // Without it, the same calls stay what their own rule says.
            assert_eq!(
                call(
                    method,
                    json!({"harness": "claude-code", "accountId": "a", "targetDeviceId": "cc-dev"})
                ),
                Ok(()),
                "{method}"
            );
        }
    }

    #[test]
    fn cloud_forwards_only_to_the_host_s_own_cloud_computers() {
        let call = |relay: &dyn Fn(&str) -> Option<Relayed>, target: &str| {
            check_relayed(
                Scopes::phone().with(Cloud),
                "host-1",
                relay,
                methods::QUEUE_COMMAND,
                &json!({"chatId": "c", "targetDeviceId": target}),
            )
        };
        assert_eq!(call(&cloud_relay, "cc-dev"), Ok(()));
        assert_eq!(call(&cloud_relay, "host-1"), Ok(()));
        // Another paired host, an account device, a Cloud computer of
        // somebody else's host: not in this host's relay, so denied.
        for target in ["laptop", "cc-other", "cloud-session-1"] {
            assert_eq!(call(&cloud_relay, target), Err(Denied::Forward), "{target}");
        }
        // A host without a relay forwards nowhere, whatever the scopes.
        assert_eq!(
            check(
                every(),
                "host-1",
                methods::QUEUE_COMMAND,
                &json!({"targetDeviceId": "cc-dev"})
            ),
            Err(Denied::Forward)
        );
    }

    #[test]
    fn no_default_grants_cloud() {
        for scopes in [Scopes::phone(), Scopes::computer()] {
            assert!(!scopes.contains(Cloud));
        }
        assert_eq!(Scope::Cloud.name(), "cloud");
        assert_eq!(
            serde_json::to_value(Scopes::phone().with(Cloud)).unwrap(),
            json!(["observe", "drive", "review", "cloud"])
        );
    }

    #[test]
    fn scopes_serialize_as_names() {
        let scopes = Scopes::computer();
        let json = serde_json::to_value(scopes).unwrap();
        assert_eq!(json, json!(["observe", "drive", "review", "workspace"]));
        assert_eq!(serde_json::from_value::<Scopes>(json).unwrap(), scopes);
        assert!(serde_json::from_value::<Scopes>(json!(["root"])).is_err());
        assert_eq!(Scopes::from_bits(0xff), Scope::EVERY.into_iter().collect());
    }
}
