//! What a device paired over Direct Link reaches of the rows this engine
//! knows (security review 2026-11-26, D-01; docs/design/remote-control.md
//! §5.3).
//!
//! Signed in, this engine's registry is the account's: it lists every
//! computer's devices, projects, sessions and their docs, and a chat-addressed
//! call (`QueueCommand`, `WatchDocMessages`, a `Mutate` op by `chatId`) works
//! on any of them, wherever it runs. The scope policy only checks
//! `targetDeviceId`, so without this a phone paired with one computer could
//! read and drive every computer on the account through it.
//!
//! [`fence`] wraps the service paired devices get. For a [`Caller::DirectLink`]
//! call it:
//!
//! - **Lists** only the rows of the devices the call may reach: this engine,
//!   and the devices it relays for paired devices in that view (its WSL
//!   distros, and its own Cloud computers for a device holding `cloud`;
//!   [`PeerView::is_host`]). That is `WatchDevices`, `WatchSpaces`,
//!   `WatchChats`, `WatchSessions` and `SearchMessages`' hits.
//! - **Refuses** a call that names a chat (`chatId`, `parentChatId`,
//!   `bugChatId`, …, a tool blob's `{chatId}/…`), a project (`spaceId`,
//!   `spaceIds`) or a device (`deviceId`) whose row belongs to any other
//!   device, the way the policy refuses a `targetDeviceId` it doesn't relay
//!   ([`halterio_remote::Denied::Forward`]). A `Mutate` op's `deviceId`
//!   (`createSpace`, `createChat`, `renameDevice`, `removeDevice`) must be one
//!   of them outright. A device may also name its own rows: a computer the
//!   account introduced (its paired id is its engine's) delegating to this
//!   one names its own session as the new session's `parentChatId`.
//!
//! An id this engine has no row for passes: a new chat's id, or one the
//! handler refuses itself. Nothing lists another device's ids to the device
//! any more, and they are random.
//!
//! Relay peers ([`Caller::Peer`]) aren't fenced: an account device is a full
//! peer of the account until control runs inside Noise
//! (docs/design/one-connection-model.md §5).

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use halterio_rpc::{Caller, RpcError, RpcReply, RpcService, methods};
use serde_json::Value;

use crate::remote_peers::PeerView;
use crate::workspace_host::WorkspaceHost;

/// Parameters that name one chat.
const CHAT_PARAMS: &[&str] = &[
    "chatId",
    "parentChatId",
    "bugChatId",
    "sourceChatId",
    "keptChatId",
];
/// Parameters that name several.
const CHAT_LIST_PARAMS: &[&str] = &["chatIds"];
const SPACE_PARAMS: &[&str] = &["spaceId"];
const SPACE_LIST_PARAMS: &[&str] = &["spaceIds"];

/// `inner`, as paired devices may use it on this engine (`host`): see the
/// module docs. `peers` is the view `inner` was built with
/// ([`PeerView::relayed`] or [`PeerView::relayed_cloud`]).
pub fn fence(
    inner: Arc<dyn RpcService>,
    host: impl Into<String>,
    workspace: WorkspaceHost,
    peers: PeerView,
) -> Arc<dyn RpcService> {
    Arc::new(RowFence {
        inner,
        rows: Rows {
            host: host.into(),
            workspace,
            peers,
        },
    })
}

struct RowFence {
    inner: Arc<dyn RpcService>,
    rows: Rows,
}

/// Who owns what, as this engine knows it.
#[derive(Clone)]
struct Rows {
    host: String,
    workspace: WorkspaceHost,
    peers: PeerView,
}

impl Rows {
    /// Whether a paired device's call may reach a row of `device`.
    fn reaches(&self, device: &str) -> bool {
        device == self.host || self.peers.is_host(device)
    }

    fn chat_owner(&self, chat_id: &str) -> Option<String> {
        match self.workspace.chat(chat_id) {
            Ok(Some(chat)) => Some(chat.device_id),
            _ => self.peers.chat_host(chat_id),
        }
    }

    fn space_owner(&self, space_id: &str) -> Option<String> {
        match self.workspace.space(space_id) {
            Ok(Some(space)) => Some(space.device_id),
            _ => self.peers.space_host(space_id),
        }
    }

    fn known_device(&self, device: &str) -> bool {
        self.workspace
            .read_devices()
            .is_ok_and(|devices| devices.iter().any(|d| d.id == device))
            || self.peers.overlay().devices.iter().any(|d| d.id == device)
    }

    /// Whether a chat (or project) owned by `owner`, if anyone, may be named
    /// by device `caller`.
    fn may_name(&self, caller: &str, owner: Option<String>) -> bool {
        owner.is_none_or(|owner| owner == caller || self.reaches(&owner))
    }

    /// Refuse `method` from paired device `caller` when `params` name a row
    /// of a device it can't reach.
    fn check(&self, caller: &str, method: &str, params: &Value) -> Result<(), RpcError> {
        let Some(params) = params.as_object() else {
            return Ok(());
        };
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        let texts = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        };
        let mut chats: Vec<&str> = CHAT_PARAMS.iter().filter_map(|key| text(key)).collect();
        chats.extend(CHAT_LIST_PARAMS.iter().flat_map(|key| texts(key)));
        // `{chatId}/{partId}`: a tool's output in that chat's doc.
        if method == methods::FETCH_TOOL_BLOB
            && let Some(chat) = text("blobRef").and_then(|r| r.split('/').next())
        {
            chats.push(chat);
        }
        if chats
            .iter()
            .any(|chat| !self.may_name(caller, self.chat_owner(chat)))
        {
            return Err(refused());
        }
        let mut spaces: Vec<&str> = SPACE_PARAMS.iter().filter_map(|key| text(key)).collect();
        spaces.extend(SPACE_LIST_PARAMS.iter().flat_map(|key| texts(key)));
        if spaces
            .iter()
            .any(|space| !self.may_name(caller, self.space_owner(space)))
        {
            return Err(refused());
        }
        if let Some(device) = text("deviceId") {
            // A registry op names the device whose rows it writes: only one
            // the device may reach. Elsewhere `deviceId` can be a name (a
            // Cloud computer's); only another device's id is refused.
            let named = method == methods::MUTATE || self.known_device(device);
            if named && !self.reaches(device) {
                return Err(refused());
            }
        }
        Ok(())
    }

    /// `item` of `method`'s reply, without the rows of devices the call
    /// can't reach.
    fn filter(&self, method: &str, mut item: Value) -> Value {
        let owner_key = match method {
            methods::WATCH_DEVICES => "id",
            methods::WATCH_SPACES | methods::WATCH_CHATS | methods::WATCH_SESSIONS => "deviceId",
            methods::SEARCH_MESSAGES => {
                if let Some(hits) = item.get_mut("hits").and_then(Value::as_array_mut) {
                    hits.retain(|hit| {
                        hit.get("chatId")
                            .and_then(Value::as_str)
                            .is_none_or(|chat| {
                                self.chat_owner(chat).is_none_or(|owner| self.reaches(&owner))
                            })
                    });
                }
                return item;
            }
            _ => return item,
        };
        if let Some(rows) = item.as_array_mut() {
            // Each device once per item: a list can hold thousands of rows.
            let mut seen: HashMap<String, bool> = HashMap::new();
            rows.retain(|row| {
                let Some(device) = row.get(owner_key).and_then(Value::as_str) else {
                    return false;
                };
                *seen
                    .entry(device.to_string())
                    .or_insert_with(|| self.reaches(device))
            });
        }
        item
    }
}

fn refused() -> RpcError {
    RpcError::Failed(format!("forbidden: {}", halterio_remote::Denied::Forward))
}

/// Whether `method`'s reply lists rows [`Rows::filter`] trims.
fn filtered(method: &str) -> bool {
    matches!(
        method,
        methods::WATCH_DEVICES
            | methods::WATCH_SPACES
            | methods::WATCH_CHATS
            | methods::WATCH_SESSIONS
            | methods::SEARCH_MESSAGES
    )
}

#[async_trait]
impl RpcService for RowFence {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        let Caller::DirectLink { device_id: caller } = halterio_rpc::caller() else {
            return self.inner.handle(method, params).await;
        };
        if let Err(refusal) = self.rows.check(&caller, method, &params) {
            tracing::info!(method, "remote: a paired device named another device's row");
            return Err(refusal);
        }
        let reply = self.inner.handle(method, params).await?;
        if !filtered(method) {
            return Ok(reply);
        }
        let method = method.to_string();
        Ok(match reply {
            RpcReply::Value(value) => RpcReply::Value(self.rows.filter(&method, value)),
            RpcReply::Stream(stream) => {
                let rows = self.rows.clone();
                RpcReply::Stream(stream.map(move |item| rows.filter(&method, item)).boxed())
            }
        })
    }
}
