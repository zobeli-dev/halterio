//! halterio-proto — wire types shared by engine, UI, and RPC.
//!
//! Ported from halterio's `packages/control/src/wire.ts` + `packages/harness/src/types.ts`.
//! Context occupancy is replicated per chat; billing `Usage` remains a harness passthrough.

pub mod agent;
pub mod attachment_mentions;
pub mod auto_fix_ci;
pub mod automations;
// The Halterio bot's tasks on a computer (docs/design/halterio-bot.md §11).
pub mod bot_account;
pub mod bot_tasks;
pub mod chat_mentions;
pub mod chat_programs;
pub mod change_request_assessment;
pub mod change_request_merge;
// Continue on another computer (DAN-130).
pub mod chat_continuation;
pub mod chat_fork;
pub mod chat_handoff;
pub mod cloud;
pub mod cloud_chats;
pub mod cloud_providers;
pub mod cloud_sandbox;
pub mod cloud_sandbox_fit;
pub mod cloud_use;
pub mod commit_checkout;
pub mod connectors;
pub mod debug_mode;
pub mod device_paths;
// Dialogs an agent makes to ask the person something.
pub mod dialogs;
pub mod entities;
pub mod file_mentions;
pub mod goals;
pub mod hive;
pub mod hive_done;
pub mod hive_handoff;
pub mod hive_outside;
pub mod hive_schedule;
pub mod invocation;
pub mod mesh;
pub mod message_search;
pub mod model_list;
pub mod motion;
pub mod new_project;
pub mod orchestration;
pub mod plan_usage;
pub mod preview;
pub mod program_status;
pub mod project_copy;
pub mod projectless;
pub mod prompt_suggestion;
pub mod question_fork;
pub mod providers;
pub mod limit_resume;
pub mod notify_level;
pub mod run_errors;
pub mod run_pull_requests;
pub mod secret_requests;
pub mod session_import;
pub mod session_pull_requests;
pub mod session_trash;
pub mod settle;
// Signed command and queue rows (docs/design/one-connection-model.md §5.2).
pub mod signed_rows;
pub mod sidebar_pins;
pub mod snooze;
pub mod storage;
pub mod turn_retry;
pub mod view;
pub mod voice;
pub mod windows_consoles;
pub mod workspace;
pub mod worktree_env;

pub use agent::*;
pub use chat_programs::{ChatProgram, ChatProgramOutput, ChatProgramState, ChatProgramsSnapshot};
pub use cloud::*;
pub use cloud_providers::*;
pub use cloud_use::*;
pub use entities::*;
pub use preview::*;
pub use program_status::*;
pub use sidebar_pins::*;
pub use workspace::*;

/// Parse "0.2.12" (tolerating a `-suffix`/`+build` tail on the last part)
/// into a comparable triple — the fleet feature-gate primitive (device rows
/// stamp `Device::version` at boot). `None` for anything that doesn't lead
/// with three dotted integers, and gates treat `None` as "too old".
pub fn version_triple(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim().splitn(3, '.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch = parts.next()?;
    let patch: u64 = patch
        .split(['-', '+'])
        .next()
        .unwrap_or(patch)
        .parse()
        .ok()?;
    Some((major, minor, patch))
}
