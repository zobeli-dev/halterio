//! A bug's other conversations on its host (H13, docs/design/hive.md §9).
//!
//! A bug is its session, its home conversation. The person may start more:
//! top-level sessions with a `hive-thread:` row naming the bug
//! (`Mutate setHiveThread`). Each leads from the bug's one home, so they
//! share the rules, the crew rules, the notes, the reports and the
//! playbooks; each keeps a digest of its own; and the crew a conversation
//! starts is that conversation's (its reports and pull request news wake
//! it), shown as the bug's.
//!
//! What two leads writing one home need, and where it is:
//!
//! - A conversation that isn't the home adds lines to `rules`, `crew` and
//!   `notes` and doesn't replace them; every write takes the home's lock
//!   (both in the bug's Halterio server, `halterio_mcp::tools::hive`).
//! - Its digest is `threads/<chatId>.md` in the home. The host merges the
//!   "Needs you" lines of all of them into the bug's row ([`merged_needs`]:
//!   the home's first), with which conversation listed each (`needsFrom`),
//!   so a view opens the one that asked.
//! - Its run gets the bug's guide and one more line ([`thread_line`]); its
//!   Halterio server is stamped with the bug's id ([`BUG_ENV`]).
//!
//! A conversation is live while its session is here, top level and not
//! settled, and its bug is in the Hive. Its bug taken out of the Hive: it is
//! a plain session again, and comes back with it. Deleted for good: its
//! digest goes ([`forget_gone_threads`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use halterio_proto::Chat;
use halterio_proto::hive::{HiveThread, THREADS_DIR, thread_digest_file};

use crate::EngineError;
use crate::workspace_host::WorkspaceHost;

/// The bug a conversation belongs to, on its Halterio server: its id
/// differs from the server's own chat when the server speaks for one of the
/// bug's other conversations.
pub const BUG_ENV: &str = "HALTERIO_HIVE_BUG";

/// What a conversation without a title is called.
const UNTITLED: &str = "a new conversation";

/// Who leads in a run: the bug itself, or one of its conversations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeadOf {
    /// The bug's session id: the home is this bug's.
    pub bug_id: String,
    /// The conversation's title, when the run is one that isn't the bug's
    /// own session.
    pub thread: Option<String>,
}

fn title_of(chat: &Chat) -> Option<String> {
    chat.title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(|title| title.lines().next().unwrap_or(title).to_owned())
}

/// Whether `chat` may lead as a conversation of a bug here: top level, not
/// settled, on this computer, and its id a plain file name (it names its
/// digest in the home).
fn live_here(chat: &Chat, device_id: &str) -> bool {
    chat.is_top_level()
        && !chat.archived
        && chat.device_id == device_id
        && halterio_proto::hive::valid_thread_id(&chat.id)
}

/// Whether `bug_id` is a bug in the Hive whose session is here: known (not
/// deleted, nor in Recently deleted) and on this computer, where its home
/// is. A deleted bug's conversations are plain sessions; restored, they are
/// its again.
fn bug_here(
    workspace: &WorkspaceHost,
    bugs: &[halterio_proto::hive::HiveBug],
    bug_id: &str,
) -> bool {
    halterio_proto::hive::bug(bugs, bug_id).is_some()
        && workspace
            .chat(bug_id)
            .ok()
            .flatten()
            .is_some_and(|bug| bug.device_id == workspace.device_id())
}

/// `bug_id`'s live conversations on this host, with their sessions, the
/// oldest first.
pub fn live_threads(workspace: &WorkspaceHost, bug_id: &str) -> Vec<(HiveThread, Chat)> {
    let threads = workspace.hive_threads();
    if !threads.iter().any(|thread| thread.bug_id == bug_id) {
        return Vec::new();
    }
    if !bug_here(workspace, &workspace.hive_bugs(), bug_id) {
        return Vec::new();
    }
    threads
        .into_iter()
        .filter(|thread| thread.bug_id == bug_id)
        .filter_map(|thread| {
            let chat = workspace.chat(&thread.session_id).ok().flatten()?;
            live_here(&chat, workspace.device_id()).then_some((thread, chat))
        })
        .collect()
}

/// Who leads when `chat_id` runs: a bug in the Hive leads as itself; a live
/// conversation of one leads from its home. `None` for anything else.
pub fn lead_of(workspace: &WorkspaceHost, chat_id: &str) -> Option<LeadOf> {
    let bugs = workspace.hive_bugs();
    if halterio_proto::hive::bug(&bugs, chat_id).is_some() {
        return Some(LeadOf {
            bug_id: chat_id.to_owned(),
            thread: None,
        });
    }
    let thread = workspace.hive_thread(chat_id)?;
    if !bug_here(workspace, &bugs, &thread.bug_id) {
        return None;
    }
    let chat = workspace.chat(chat_id).ok().flatten()?;
    if !live_here(&chat, workspace.device_id()) {
        return None;
    }
    Some(LeadOf {
        bug_id: thread.bug_id,
        thread: Some(title_of(&chat).unwrap_or_else(|| UNTITLED.to_owned())),
    })
}

/// The home `chat_id` writes to: its bug's when it is a live conversation of
/// one, its own otherwise (`crate::hive::home`). Not made here.
pub fn home_of(workspace: &WorkspaceHost, data_dir: &Path, chat_id: &str) -> Option<PathBuf> {
    match lead_of(workspace, chat_id) {
        Some(lead) => crate::hive::home(data_dir, &lead.bug_id),
        None => crate::hive::home(data_dir, chat_id),
    }
}

/// The bug and its live conversations: the sessions whose crew is the
/// bug's, each with its conversation's title (`None` for the bug's own).
pub fn leads(workspace: &WorkspaceHost, bug_id: &str) -> Vec<(String, Option<String>)> {
    let mut leads = vec![(bug_id.to_owned(), None)];
    leads.extend(live_threads(workspace, bug_id).into_iter().map(|(thread, chat)| {
        (
            thread.session_id,
            Some(title_of(&chat).unwrap_or_else(|| UNTITLED.to_owned())),
        )
    }));
    leads
}

/// The paused bugs (H11) and their live conversations, each with the bug
/// whose resume message what waits for it joins: a paused bug's
/// conversations wait with it, and what waited goes to the bug's own
/// session in its one resume message.
pub fn paused_leads(workspace: &WorkspaceHost) -> HashMap<String, String> {
    let bugs = workspace.hive_bugs();
    let mut paused: HashMap<String, String> = bugs
        .iter()
        .filter(|bug| bug.paused)
        .map(|bug| (bug.session_id.clone(), bug.session_id.clone()))
        .collect();
    if paused.is_empty() {
        return paused;
    }
    for thread in workspace.hive_threads() {
        if paused.get(&thread.bug_id) == Some(&thread.bug_id)
            && bug_here(workspace, &bugs, &thread.bug_id)
            && workspace
                .chat(&thread.session_id)
                .ok()
                .flatten()
                .is_some_and(|chat| chat.is_top_level())
        {
            paused.insert(thread.session_id, thread.bug_id);
        }
    }
    paused
}

/// Whether `chat_id` takes no turn nobody typed (H11): a paused bug, or a
/// conversation of one. The goal loop, timers and "Fix failing checks" ask
/// this; a bug's own session alone is `crate::hive_pause::paused`.
pub fn is_paused_lead(workspace: &WorkspaceHost, chat_id: &str) -> bool {
    paused_leads(workspace).contains_key(chat_id)
}

/// After `chat_id` was settled, restored or deleted: when it is one of a
/// bug's conversations whose home is here, publish the bug's merged
/// "Needs you" lines again, so a settled or deleted conversation's lines
/// leave the row and a restored one's come back. False when nothing
/// changed.
pub fn resync_needs_after(workspace: &WorkspaceHost, data_dir: &Path, chat_id: &str) -> bool {
    let Some(thread) = workspace.hive_thread(chat_id) else {
        return false;
    };
    if !bug_here(workspace, &workspace.hive_bugs(), &thread.bug_id) {
        return false;
    }
    let Some(home) = crate::hive::home(data_dir, &thread.bug_id).filter(|home| home.is_dir())
    else {
        return false;
    };
    match sync_merged_needs(workspace, &home, &thread.bug_id, None) {
        Ok(changed) => changed,
        Err(error) => {
            tracing::warn!(%error, bug = %thread.bug_id, "couldn't publish a bug's needs again");
            false
        }
    }
}

/// The line a conversation's run gets after the bug's own ([`crate::hive::lead_prompt`]).
pub fn thread_line(name: &str, thread: &str) -> String {
    format!(
        "[Halterio: this is one of {name}’s conversations, \u{201c}{thread}\u{201d}, not its home. \
Rules, crew rules and notes are shared with its other conversations: add lines, don’t replace \
them. Your digest here is this conversation’s own (`digest`). Crew you start here report to \
this conversation. Nobody typed this line.]"
    )
}

/// The guide's section about the bug's other conversations, when it has a
/// live one (`crate::hive::GUIDE_SECTIONS`).
pub(crate) fn guide_section(cx: &crate::hive::GuideContext<'_>) -> Option<String> {
    let threads = live_threads(cx.workspace, &cx.bug.session_id);
    if threads.is_empty() {
        return None;
    }
    let names: Vec<String> = threads
        .iter()
        .map(|(_, chat)| {
            format!(
                "\u{201c}{}\u{201d}",
                title_of(chat).unwrap_or_else(|| UNTITLED.to_owned())
            )
        })
        .collect();
    Some(format!(
        "## More than one conversation\n\n\
The person talks to you in more than one conversation: this session, your home, and {}. Each \
one reads this guide and the same files. The line Halterio adds to each message says when you \
are in one that isn't your home. There: add lines to `rules`, `crew` and `notes`, don't replace \
them; `digest` is that conversation's own, and Halterio shows the Needs you lines of all of \
them together; the crew you start there report there. `take_into_crew` and \
`release_from_crew` are only in your home.\n",
        names.join(", ")
    ))
}

/// Make `thread_id`'s digest in `home` when it has none yet.
pub fn ensure_thread_digest(home: &Path, thread_id: &str, title: &str) -> std::io::Result<()> {
    let path = home.join(thread_digest_file(thread_id));
    if path.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(home.join(THREADS_DIR))?;
    std::fs::write(path, halterio_proto::hive::digest_template(title))
}

/// The "Needs you" lines of `bug_id` and its live conversations, merged as
/// its row keeps them: the home's `DIGEST.md` first, then each
/// conversation's digest, the oldest first. `own`, when given, is what one of
/// them says now in place of its file (a Halterio server that just wrote
/// it). Returns the lines and who listed each.
pub fn merged_needs(
    workspace: &WorkspaceHost,
    home: &Path,
    bug_id: &str,
    own: Option<(&str, &[String])>,
) -> (Vec<String>, Vec<String>) {
    let read = |chat_id: &str, file: &str| -> Vec<String> {
        if let Some((id, needs)) = own
            && id == chat_id
        {
            return needs.to_vec();
        }
        std::fs::read_to_string(home.join(file))
            .map(|digest| halterio_proto::hive::digest_needs(&digest))
            .unwrap_or_default()
    };
    let mut lists: Vec<(String, Vec<String>)> =
        vec![(bug_id.to_owned(), read(bug_id, crate::hive::DIGEST_FILE))];
    for (thread, _) in live_threads(workspace, bug_id) {
        let needs = read(&thread.session_id, &thread_digest_file(&thread.session_id));
        lists.push((thread.session_id, needs));
    }
    let lists: Vec<(&str, Vec<String>)> = lists
        .iter()
        .map(|(id, needs)| (id.as_str(), needs.clone()))
        .collect();
    halterio_proto::hive::merge_needs(&lists)
}

/// Publish the merged needs of `bug_id` in its row when they differ from
/// what it has (`crate::hive::sync_needs` for a bug with conversations).
pub fn sync_merged_needs(
    workspace: &WorkspaceHost,
    home: &Path,
    bug_id: &str,
    own: Option<(&str, &[String])>,
) -> Result<bool, EngineError> {
    let (items, from) = merged_needs(workspace, home, bug_id, own);
    workspace.set_hive_needs_from(bug_id, &items, &from)
}

/// Drop the digests in `home` of conversations `gone` says were deleted for
/// good. Returns their ids.
pub fn forget_gone_threads(home: &Path, gone: impl Fn(&str) -> bool) -> Vec<String> {
    let mut forgotten = Vec::new();
    let Ok(entries) = std::fs::read_dir(home.join(THREADS_DIR)) else {
        return forgotten;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(id) = name.strip_suffix(".md") else {
            continue;
        };
        if id.is_empty() || !gone(id) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => forgotten.push(id.to_owned()),
            Err(error) => {
                tracing::warn!(%error, chat = %id, "couldn't remove a deleted conversation's digest");
            }
        }
    }
    forgotten
}

/// Start a new conversation of `bug_id` on this host, for a timer or an
/// outside request the person chose to give one of its own (H8, H15): a
/// session in the bug's project with its agent, titled `title`, and its
/// `hive-thread:` row. Returns its id; the caller sends the first message.
pub fn create_thread(
    workspace: &WorkspaceHost,
    bug_id: &str,
    title: Option<&str>,
) -> Result<String, EngineError> {
    if halterio_proto::hive::bug(&workspace.hive_bugs(), bug_id).is_none() {
        return Err(EngineError::Other("That bug isn’t in the Hive.".into()));
    }
    let Some(bug) = workspace.chat(bug_id)? else {
        return Err(EngineError::Other(
            "That bug’s session isn’t on this computer.".into(),
        ));
    };
    if bug.device_id != workspace.device_id() {
        return Err(EngineError::Other(
            "That bug runs on another computer: its conversations start there.".into(),
        ));
    }
    let chat_id = uuid::Uuid::new_v4().to_string();
    workspace.create_chat_with_parent(
        &chat_id,
        bug.space_id.as_deref(),
        Some(&bug.device_id),
        bug.config.clone(),
        bug.cwd.clone(),
        None,
    )?;
    if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
        workspace.rename_chat(&chat_id, title)?;
    }
    if let Err(error) = workspace.set_hive_thread(&chat_id, bug_id) {
        // Not left behind as a plain session.
        let _ = workspace.delete_chat(&chat_id);
        return Err(EngineError::Other(error.to_string()));
    }
    Ok(chat_id)
}

#[cfg(test)]
#[path = "hive_threads_tests.rs"]
mod tests;
