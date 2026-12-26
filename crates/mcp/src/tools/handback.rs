//! O6, hand-back and cleanup (`docs/design/agent-orchestration.md` §4):
//! `get_chat`'s `checkout`, and `archive_chat { remove_worktree }`.
//!
//! The git work happens on the chat's host (`GetChatCheckout` and
//! `RemoveChatWorktree`, `crates/engine/src/chat_checkout.rs`), which also
//! holds the guards. Merging stays with the parent's own git. A side chat on
//! another device (Mesh M5) has its worktree and branch on that host, so its
//! `handBack` says to push or open a pull request there and fetch it here.

use std::time::Duration;

use futures::future::BoxFuture;
use halterio_proto::Chat;
use halterio_rpc::methods;
use serde_json::{Value, json};

use super::{ArchiveArgs, Tools, session_for};

/// A host that doesn't answer leaves `checkout` with an error, not the call.
const CHECKOUT_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) const ARCHIVE_DESCRIPTION: &str = "Archive a chat (hide it from the active sidebar list); pass archived=false to restore. Use it to tidy up chats you created. remove_worktree: true also removes the chat's own worktree and its halterio/<name> branch, once you have what you need from it (get_chat's checkout shows its branch, commits and changes). Merge or cherry-pick the branch with git in your own checkout first, or open a pull request: no tool merges for you. A chat on another device has its branch only there: have it push the branch (or open a pull request) and fetch it before you remove anything. The worktree is kept, and nothing is archived, while it has uncommitted changes, commits on no other branch, or other chats working in it, unless force: true, which discards them. The project checkout is never removed. Archiving doesn't stop a running turn: interrupt_chat does.";

pub(super) fn archive_schema() -> Value {
    super::chat_key_schema(json!({
        "archived": { "type": "boolean", "default": true },
        "remove_worktree": { "type": "boolean", "default": false, "description": "Also remove the chat's own git worktree and its halterio/<name> branch. Refused while it holds work that exists nowhere else, unless force is set. Not with archived: false, and not while the chat is working." },
        "force": { "type": "boolean", "default": false, "description": "With remove_worktree: remove it even with uncommitted changes or unmerged commits, which are lost." }
    }))
}

impl Tools {
    /// `get_chat`'s `checkout`: where the chat works and what it holds there.
    /// Never fails the call: a host that can't say gives `{error}`. Boxed to
    /// keep the dispatcher's frame small (see `wait_for_chats`).
    pub(super) fn checkout<'a>(&'a self, chat: &'a Chat) -> BoxFuture<'a, Value> {
        Box::pin(async move {
            if chat.device_id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX) {
                return json!({ "kind": "cloud" });
            }
            if let Some(spec) = self.unmade_worktree(chat).await {
                return json!({
                    "kind": "worktree",
                    "pending": "The host makes the worktree when the chat's first turn starts.",
                    "base": spec.base,
                });
            }
            if chat.cwd.as_deref().is_none_or(str::is_empty) {
                return Value::Null;
            }
            let call = self.halterio.call(
                methods::GET_CHAT_CHECKOUT,
                json!({ "chatId": chat.id, "targetDeviceId": chat.device_id }),
            );
            match tokio::time::timeout(CHECKOUT_TIMEOUT, call).await {
                Ok(Ok(checkout)) => checkout,
                Ok(Err(error)) => json!({ "error": format!("{error:#}") }),
                Err(_) => json!({ "error": "the chat's device didn't answer" }),
            }
        })
    }

    /// A wait's `handBack` for the parent of a side chat that finished in a
    /// worktree of its own, else null. The chat the wait started from can
    /// predate the worktree, so its branch is read again. Boxed like
    /// `checkout`.
    pub(super) fn hand_back<'a>(&'a self, chat: &'a Chat) -> BoxFuture<'a, Value> {
        Box::pin(async move {
            let origin = self.halterio.origin().chat_id.as_deref();
            if origin.is_none() || chat.parent_chat_id.as_deref() != origin {
                return Value::Null;
            }
            let ours = |b: &Option<String>| b.as_deref().is_some_and(|b| b.starts_with("halterio/"));
            let branch = if ours(&chat.branch) {
                chat.branch.clone()
            } else {
                match self.halterio.resolve_chat(&chat.id).await {
                    Ok(fresh) if ours(&fresh.branch) => fresh.branch,
                    _ => None,
                }
            };
            let Some(branch) = branch else {
                return Value::Null;
            };
            // On another computer (Mesh M5), the branch exists only there.
            match self.remote_device_name(chat).await {
                Some(device) => json!(halterio_proto::remote_worktree_hand_back(&branch, &device)),
                None => json!(halterio_proto::worktree_hand_back(&branch)),
            }
        })
    }

    /// The name of the computer `chat` runs on, when that isn't the one this
    /// server speaks from; its id when the device list doesn't name it. A
    /// Cloud chat keeps the general text: `remove_worktree` doesn't reach it.
    async fn remote_device_name(&self, chat: &Chat) -> Option<String> {
        if chat.device_id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX) {
            return None;
        }
        let here = match self.halterio.origin().device_id.clone() {
            Some(device) => device,
            None => self.halterio.local_device_id().await.ok()?,
        };
        if chat.device_id == here {
            return None;
        }
        let devices = self.halterio.devices().await.unwrap_or_default();
        Some(
            devices
                .into_iter()
                .find(|device| device.id == chat.device_id)
                .map(|device| device.name)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| chat.device_id.clone()),
        )
    }

    /// `archive_chat`. With `remove_worktree`, the worktree goes first, so a
    /// refusal leaves the chat as it was. Boxed like `checkout`.
    pub(super) fn archive(&self, args: ArchiveArgs) -> BoxFuture<'_, anyhow::Result<Value>> {
        Box::pin(async move {
            let chat = self.halterio.resolve_chat(&args.chat).await?;
            let archived = args.archived.unwrap_or(true);
            let remove = args.remove_worktree.unwrap_or(false);
            anyhow::ensure!(
                !remove || archived,
                "remove_worktree archives the chat; it can't be combined with archived: false"
            );
            anyhow::ensure!(
                remove || !args.force.unwrap_or(false),
                "force only applies with remove_worktree: true"
            );
            let worktree = if remove {
                Some(self.remove_worktree(&chat, args.force.unwrap_or(false)).await?)
            } else {
                None
            };
            self.halterio
                .mutate(json!({ "op": "setChatArchived", "chatId": chat.id, "archived": archived }))
                .await?;
            let mut result = json!({ "chatId": chat.id, "title": chat.title, "archived": archived });
            if let Some(worktree) = worktree {
                result["worktree"] = worktree;
            }
            Ok(result)
        })
    }

    async fn remove_worktree(&self, chat: &Chat, force: bool) -> anyhow::Result<Value> {
        anyhow::ensure!(
            !chat.device_id.starts_with(halterio_proto::CLOUD_DEVICE_PREFIX),
            "this chat runs on a Cloud machine; it has no worktree here to remove"
        );
        let sessions = self.halterio.sessions().await?;
        let session = session_for(&sessions, chat);
        let working = halterio_proto::view::effective_indicator(session.as_ref(), chrono::Utc::now())
            == halterio_proto::view::Indicator::Working;
        anyhow::ensure!(
            !working,
            "the chat is still working in its worktree; wait for it, or interrupt_chat it first"
        );
        self.halterio
            .call(
                methods::REMOVE_CHAT_WORKTREE,
                json!({ "chatId": chat.id, "force": force, "targetDeviceId": chat.device_id,
                    "agentOrigin": self.halterio.agent_origin() }),
            )
            .await
            // The host's refusal is the message; the method name is noise.
            .map_err(|error| {
                let text = format!("{error:#}");
                let prefix = format!("{}: ", methods::REMOVE_CHAT_WORKTREE);
                anyhow::anyhow!("{}", text.strip_prefix(&prefix).unwrap_or(&text))
            })
    }
}
