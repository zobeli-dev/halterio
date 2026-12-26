//! Delegation depth and budgets (Phase 7 O7,
//! `docs/design/agent-orchestration.md` §4).
//!
//! - Depth: a new chat's parent must sit less than `orchestration.maxDepth`
//!   levels down (default 1, so only top-level chats have side chats), and
//!   so must the chat this server speaks for before it creates chats at all.
//!   The engine enforces the same rule on `createChat` (`delegation.rs`);
//!   this check says no first, before anything is written.
//! - Budget: one root chat's whole tree runs at most
//!   `orchestration.maxLiveChildren` side chats at once (default 8). A side
//!   chat counts while its turn is open (working, or waiting on an answer),
//!   archived or not, since archiving doesn't stop a turn. A chat this
//!   connection just created counts from the moment it passes the check
//!   until its session row shows up ([`STARTING_FOR`] at most), so a
//!   `create_chats` fan-out can't overshoot while none of its children has
//!   started yet.
//! - Cloud stays one level deep whatever the setting: the edge answers
//!   `too_deep` when a delegated Cloud chat starts chats.

use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use halterio_proto::Chat;
use halterio_proto::orchestration::{self as tree, OrchestrationSettings};
use halterio_proto::view::{Indicator, effective_indicator};

use super::{Tools, orchestration::lock, session_for};

/// How long a chat created here counts as starting without a session row.
/// A Run the host rejects never makes one; this lets its slot go.
const STARTING_FOR: Duration = Duration::from_secs(120);

const CLOUD_TOO_DEEP: &str = "Cloud chats stay one level deep: the Cloud edge refuses chats started by a delegated Cloud chat (too_deep), whatever orchestration.maxDepth says.";

/// Chats this connection created that haven't started yet.
#[derive(Default)]
pub(super) struct Starting(std::sync::Mutex<Vec<StartingChat>>);

struct StartingChat {
    chat_id: String,
    root: String,
    title: Option<String>,
    at: Instant,
}

/// A place in a root's budget, held from the check until the chat is
/// created and its first message sent. Dropped without [`Slot::keep`], it
/// gives the place back.
pub(super) struct Slot<'a> {
    starting: &'a Starting,
    chat_id: String,
    kept: bool,
}

impl Slot<'_> {
    pub(super) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if !self.kept {
            lock(&self.starting.0).retain(|s| s.chat_id != self.chat_id);
        }
    }
}

fn is_cloud(chat: &Chat) -> bool {
    halterio_proto::is_cloud_device(&chat.device_id, "")
}

fn title_of(chat: Option<&Chat>, id: &str) -> String {
    match chat.and_then(|c| c.title.as_deref()).map(str::trim) {
        Some(title) if !title.is_empty() => format!("\"{title}\""),
        _ => format!("Chat {}", super::short(id)),
    }
}

/// Why a new chat under `parent`, made by the agent of `origin`, is too
/// deep for `settings`, or `None`.
fn depth_refusal(
    settings: &OrchestrationSettings,
    chats: &[Chat],
    origin: Option<&str>,
    parent: Option<&str>,
) -> Option<String> {
    let find = |id: &str| chats.iter().find(|c| c.id == id);
    if let Some(origin) = origin {
        let depth = tree::depth(origin, tree::parent_in(chats));
        if depth >= 1 && find(origin).is_some_and(is_cloud) {
            return Some(format!("{CLOUD_TOO_DEEP} Do the work in this chat."));
        }
        if let Some(refusal) = settings.origin_refusal(depth) {
            return Some(refusal);
        }
    }
    // A chat on a Cloud computer is a chat on a device: the same depth
    // (HC11). Only the old per-chat Cloud machines stay one level deep.
    let parent = parent?;
    let depth = tree::depth(parent, tree::parent_in(chats));
    settings.depth_refusal(depth, &title_of(find(parent), parent))
}

/// The side chats of `root`'s tree with an open turn, as `(id, title,
/// state)`.
fn running(
    root: &str,
    chats: &[Chat],
    sessions: &[halterio_proto::Session],
) -> Vec<(String, Option<String>, &'static str)> {
    let now = chrono::Utc::now();
    tree::descendants(root, chats)
        .into_iter()
        .filter_map(|chat| {
            let state = match effective_indicator(session_for(sessions, chat).as_ref(), now) {
                Indicator::Working => "working",
                Indicator::AwaitingInput => "waiting for an answer",
                _ => return None,
            };
            Some((chat.id.clone(), chat.title.clone(), state))
        })
        .collect()
}

fn budget_refusal(max: u32, running: &[(String, Option<String>, &'static str)]) -> String {
    let names = running
        .iter()
        .map(|(id, title, state)| match title.as_deref().map(str::trim) {
            Some(title) if !title.is_empty() => format!("\"{title}\" (chat {id}, {state})"),
            _ => format!("chat {id} ({state})"),
        })
        .collect::<Vec<_>>()
        .join("; ");
    format!(
        "Not started: this chat tree already has {} side chats running, and this device runs at most {max} at once per tree (orchestration.maxLiveChildren). Running: {names}. Wait for one to finish (wait_for_chats on those ids, until: any), or stop one you no longer need (interrupt_chat, then archive_chat), then create this chat again.",
        running.len(),
    )
}

impl Tools {
    /// The depth check for a chat under `parent` (`None` for a top-level
    /// one), before anything is written.
    pub(super) fn check_depth<'a>(
        &'a self,
        parent: Option<&'a str>,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let origin = self
                .halterio
                .origin()
                .chat_id
                .as_deref()
                .filter(|o| !halterio_proto::voice::is_orchestrator_chat(o));
            if origin.is_none() && parent.is_none() {
                return Ok(());
            }
            let (settings, chats) = tokio::try_join!(
                self.halterio.orchestration_settings(),
                self.halterio.chats()
            )?;
            match depth_refusal(&settings, &chats, origin, parent) {
                Some(refusal) => anyhow::bail!(refusal),
                None => Ok(()),
            }
        })
    }

    /// Take a place for `chat_id` in its root's budget, or refuse with the
    /// side chats that are running.
    pub(super) fn reserve<'a>(
        &'a self,
        parent: &'a str,
        chat_id: &'a str,
        title: Option<&'a str>,
    ) -> BoxFuture<'a, anyhow::Result<Slot<'a>>> {
        Box::pin(async move {
            let (settings, chats, sessions) = tokio::try_join!(
                self.halterio.orchestration_settings(),
                self.halterio.chats(),
                self.halterio.sessions()
            )?;
            let root = tree::root_of(parent, &chats);
            let mut live = running(&root, &chats, &sessions);
            let mut starting = lock(&self.starting.0);
            starting.retain(|s| {
                s.at.elapsed() < STARTING_FOR
                    && !sessions.iter().any(|row| row.chat_id == s.chat_id)
            });
            for chat in starting.iter().filter(|s| s.root == root) {
                if !live.iter().any(|(id, ..)| *id == chat.chat_id) {
                    live.push((chat.chat_id.clone(), chat.title.clone(), "starting"));
                }
            }
            let max = settings.clamped().max_live_children;
            anyhow::ensure!(live.len() < max as usize, budget_refusal(max, &live));
            starting.push(StartingChat {
                chat_id: chat_id.to_owned(),
                root,
                title: title.map(str::to_owned),
                at: Instant::now(),
            });
            Ok(Slot {
                starting: &self.starting,
                chat_id: chat_id.to_owned(),
                kept: false,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>, device: &str) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": device, "archived": false, "title": id,
            "createdAt": "2026-11-04T00:00:00Z", "parentChatId": parent,
        }))
        .unwrap()
    }

    #[test]
    fn depth_refusals_name_the_setting_and_keep_cloud_one_level_deep() {
        let chats = [
            chat("root", None, "dev"),
            chat("kid", Some("root"), "dev"),
            chat("cloudkid", Some("root"), "cloud-machine-1"),
        ];
        let one = OrchestrationSettings::default();
        let two = OrchestrationSettings {
            max_depth: 2,
            ..Default::default()
        };
        assert_eq!(
            depth_refusal(&one, &chats, Some("root"), Some("root")),
            None
        );
        let refused = depth_refusal(&one, &chats, Some("kid"), Some("kid")).unwrap();
        assert!(refused.contains("orchestration.maxDepth"), "{refused}");
        assert_eq!(depth_refusal(&two, &chats, Some("kid"), Some("kid")), None);
        // An old per-chat Cloud machine's chat stays one level deep.
        let on_cloud = depth_refusal(&two, &chats, Some("cloudkid"), Some("cloudkid")).unwrap();
        assert!(on_cloud.contains("too_deep"), "{on_cloud}");
    }

    #[test]
    fn the_budget_refusal_names_every_running_side_chat() {
        let text = budget_refusal(
            2,
            &[
                ("id-a".into(), Some("alpha".into()), "working"),
                ("id-b".into(), None, "starting"),
            ],
        );
        assert!(text.contains("\"alpha\" (chat id-a, working)"), "{text}");
        assert!(text.contains("chat id-b (starting)"), "{text}");
        assert!(text.contains("at most 2"), "{text}");
    }
}
