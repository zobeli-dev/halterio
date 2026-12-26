//! The Hive after a `Mutate` (docs/design/hive.md §2, §5).
//!
//! - **Tell the bug's host.** A bug's `hive:` row is in this account's
//!   registry. A host that keeps a registry of its own (a computer paired over
//!   Direct Link, a Cloud computer, a WSL distro) never sees that row, and it
//!   is the host that decides whether a run leads (`crate::hive::prepare`),
//!   what its guide says (its purpose, H6) and whether its crew's pull
//!   request news wakes it (`crate::hive_wake`). So the ops in
//!   [`told_to_bug_host`] for a session on such a host are
//!   written here and also sent on to the host, which writes the same row in
//!   its own registry. Joining and leaving go on in the background, and a
//!   host that can't be reached hears on the next change. The switches
//!   ([`told_first`]) carry one field nothing sends again, so they reach the
//!   host first: when it can't be reached, or refuses, the op fails and this
//!   account's row stays as it was.
//! - **A deleted bug's home.** After a delete (`deleteChat`, `deleteSpace`,
//!   `purgeChat`), the homes of sessions gone for good go too
//!   (`crate::hive::forget_gone`).
//! - **A conversation settled, restored or deleted (H13).** Its bug's row
//!   merges the "Needs you" lines of its live conversations, so after
//!   `setChatArchived`, `deleteChat` or `restoreChat` of one the bug's host
//!   publishes them again (`crate::hive_threads::resync_needs_after`).

use super::*;

/// The `Mutate` ops on a bug's row that its host acts on, so a host with a
/// registry of its own must write them too: joining and leaving, its
/// purpose, and the switches it reads when it decides what wakes the bug.
pub(super) fn told_to_bug_host(op: &str) -> bool {
    matches!(
        op,
        "setHiveBug"
            | "removeHiveBug"
            | "setHivePurpose"
            | "setHivePullRequestNews"
            | "setHivePaused"
            | "setHiveThread"
            | "setHiveTidyNotes"
    )
}

/// The ops in [`told_to_bug_host`] that are switches: the host must take
/// them before this account's row changes ([`EngineRpc::tell_bug_host_first`]),
/// as nothing tells it the value again.
pub(super) fn told_first(op: &str) -> bool {
    // H13: a conversation's row is written once, so its host takes it first
    // too: when it can't, making the conversation fails.
    matches!(
        op,
        "setHivePullRequestNews" | "setHivePaused" | "setHiveThread" | "setHiveTidyNotes"
    )
}

/// [`EngineRpc::older_account_host_refusal`]'s error. "host does not support"
/// is what the apps read as "Halterio on that computer needs an update".
const OLDER_HOST_REFUSAL: &str =
    "the bug's host does not support this switch: Halterio there is older than this app";

/// A `setHiveBug` sent on to the bug's host carries the template this
/// account's row keeps (H7), when the op itself names none: the New bug
/// dialog sends it only once, and a host that missed that send (away, or on
/// an older engine then) learns it on the next Edit. The host keeps a
/// template once, so sending it again changes nothing there.
pub(super) fn with_row_template(
    params: &mut serde_json::Value,
    row: Option<(String, Option<String>)>,
) {
    let Some((template, tz)) = row else {
        return;
    };
    let Some(params) = params.as_object_mut() else {
        return;
    };
    if params.get("template").is_some_and(|t| !t.is_null()) {
        return;
    }
    params.insert("template".into(), template.into());
    if let Some(tz) = tz {
        params.insert("templateTz".into(), tz.into());
    }
}

/// A `setHiveBug` sent on to the bug's host for a session this account's
/// row has out of the Hive is a join: `rejoin` tells the host to start its
/// row as a new bug's. A leave is told in the background and dropped while
/// the host is away, so without it the host would read the join as an Edit
/// and keep the old bug's pause, tidying and purpose. An older host ignores
/// the field.
pub(super) fn mark_rejoin(params: &mut serde_json::Value, member: bool) {
    if member {
        return;
    }
    if let Some(params) = params.as_object_mut() {
        params.insert("rejoin".into(), true.into());
    }
}

/// What [`EngineRpc::hive_follow_up`] found to do once the op is written.
#[derive(Default)]
pub(super) struct HiveFollowUp {
    /// The paired host to send the op on to, and the op.
    tell: Option<(String, serde_json::Value)>,
    /// A delete: drop the homes of sessions gone for good.
    sweep: bool,
    /// H13: a session settled, restored or deleted; when it is a bug's
    /// conversation, its bug's needs are published again.
    resync: Option<String>,
}

impl EngineRpc {
    /// Read before the op is parsed (it consumes the params).
    pub(super) fn hive_follow_up(&self, params: &serde_json::Value) -> HiveFollowUp {
        let op = params
            .get("op")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        HiveFollowUp {
            tell: (told_to_bug_host(op) && !told_first(op))
                .then(|| self.hive_bug_host(params))
                .flatten()
                .map(|host| {
                    let mut params = params.clone();
                    if let Some(params) = params.as_object_mut() {
                        params.remove("targetDeviceId");
                    }
                    if op == "setHiveBug" {
                        let chat_id = params
                            .get("chatId")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let row = self.workspace.hive_template(&chat_id);
                        with_row_template(&mut params, row);
                        // A join, not an Edit: the host may have missed the
                        // leave (it was away), so it starts the row anew.
                        let member = self
                            .workspace
                            .hive_bugs()
                            .iter()
                            .any(|bug| bug.session_id == chat_id);
                        mark_rejoin(&mut params, member);
                    }
                    (host, params)
                }),
            sweep: matches!(op, "deleteChat" | "deleteSpace" | "purgeChat"),
            resync: matches!(op, "setChatArchived" | "deleteChat" | "restoreChat")
                .then(|| params.get("chatId")?.as_str().map(str::to_owned))
                .flatten(),
        }
    }

    /// A switch ([`told_first`]) on a bug whose session is on a paired host:
    /// send it there and wait. `Some(Err(..))` when the host can't be reached
    /// (a stopped Cloud computer is woken, as for any write to its sessions)
    /// or refuses it (an older engine doesn't know the op); then the op isn't
    /// written here. `None` when there is no such host, or it took the op.
    pub(super) async fn tell_bug_host_first(
        &self,
        params: &serde_json::Value,
    ) -> Option<Result<(), RpcError>> {
        let op = params.get("op").and_then(serde_json::Value::as_str)?;
        if !told_first(op) {
            return None;
        }
        if let Some(refusal) = self.older_account_host_refusal(op, params) {
            return Some(Err(refusal));
        }
        let host = self.hive_bug_host(params)?;
        let peers = self.peers.as_ref()?;
        let client = match peers.client(&host) {
            Some(client) => client,
            None => match self.wake_cloud_host(peers, &host).await {
                Ok(Some(client)) => client,
                Ok(None) => return Some(Err(peers.unreachable(&host))),
                Err(error) => return Some(Err(error)),
            },
        };
        let mut params = params.clone();
        if let Some(params) = params.as_object_mut() {
            params.remove("targetDeviceId");
        }
        let sent = tokio::time::timeout(
            forward_deadline(methods::MUTATE),
            client.call(methods::MUTATE, params),
        )
        .await;
        match sent {
            Ok(Ok(_)) => None,
            Ok(Err(error)) => {
                tracing::warn!(%host, %error, "the bug's host didn't take its Hive switch");
                Some(Err(error))
            }
            Err(_) => Some(Err(RpcError::Transport(format!(
                "no reply from device {host} for {}",
                methods::MUTATE
            )))),
        }
    }

    /// Pausing a bug (H11) or turning on its upkeep (H14) when its session
    /// is on another computer of this account whose engine is older than
    /// these switches. That computer reads the row from this registry, so
    /// nothing tells it first, and an engine from before them ignores the
    /// field: the row would say "Paused" while every report still wakes the
    /// bug. Its device row says what it runs: the engines that keep pause
    /// and upkeep are the ones that advertise `hive-threads-v1` (one
    /// release). Turning a switch off is never refused, and the logical
    /// Cloud device (no engine) is left as it was.
    fn older_account_host_refusal(
        &self,
        op: &str,
        params: &serde_json::Value,
    ) -> Option<RpcError> {
        let field = match op {
            "setHivePaused" => "paused",
            "setHiveTidyNotes" => "on",
            _ => return None,
        };
        if !params.get(field)?.as_bool()? {
            return None;
        }
        let chat_id = params.get("chatId")?.as_str()?;
        let device_id = self.workspace.chat(chat_id).ok().flatten()?.device_id;
        if device_id == self.workspace.device_id() || self.is_cloud_account_device(&device_id) {
            return None;
        }
        let current = self.workspace.read_devices().is_ok_and(|devices| {
            devices.iter().any(|device| {
                device.id == device_id
                    && device.supports(halterio_proto::capabilities::HIVE_THREADS_V1)
            })
        });
        (!current).then(|| RpcError::Failed(OLDER_HOST_REFUSAL.into()))
    }

    /// The paired host of the bug the op names: the one it names
    /// (`targetDeviceId`, sent by the dialog right after the session was made
    /// there, before this engine has heard of it), else the one holding the
    /// session. `None` for a session in this account's registry: its host
    /// reads the row there.
    fn hive_bug_host(&self, params: &serde_json::Value) -> Option<String> {
        let peers = self.peers.as_ref()?;
        let chat_id = params.get("chatId")?.as_str()?;
        if self.workspace.chat(chat_id).ok().flatten().is_some() {
            return None;
        }
        params
            .get("targetDeviceId")
            .and_then(serde_json::Value::as_str)
            .filter(|id| peers.is_host(id))
            .map(str::to_string)
            .or_else(|| peers.chat_host(chat_id))
    }

    /// After the op was written here.
    pub(super) fn finish_hive_follow_up(&self, follow_up: HiveFollowUp) {
        if follow_up.sweep {
            let forgotten = self.sessions.forget_hive_homes();
            if !forgotten.is_empty() {
                tracing::info!(chats = ?forgotten, "removed the homes of deleted bugs");
            }
            // H7: a deleted bug's template timer, still waiting for approval.
            if let Some(automations) = &self.automations {
                let workspace = &self.workspace;
                let dropped = automations
                    .drop_pending_to_gone(&|chat_id| workspace.chat_gone_for_good(chat_id));
                if dropped > 0 {
                    tracing::info!(dropped, "dropped the changes waiting for deleted sessions");
                }
            }
        }
        if let Some(chat_id) = &follow_up.resync {
            self.sessions.resync_hive_thread_needs(chat_id);
        }
        let Some((host, params)) = follow_up.tell else {
            return;
        };
        let Some(client) = self.peers.as_ref().and_then(|peers| peers.client(&host)) else {
            tracing::info!(%host, "the bug's host is away; it hears on the next change");
            return;
        };
        // In the background: the person's row is written, and a host that
        // is slow to answer shouldn't hold the dialog.
        tokio::spawn(async move {
            let sent = tokio::time::timeout(
                forward_deadline(methods::MUTATE),
                client.call(methods::MUTATE, params),
            )
            .await;
            match sent {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%host, %error, "the bug's host didn't take its Hive row");
                }
                Err(_) => tracing::warn!(%host, "the bug's host didn't answer about its Hive row"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every op that writes a field the bug's host reads reaches a host with
    /// a registry of its own; the switches reach it first.
    #[test]
    fn the_bug_s_host_hears_every_row_op_and_the_switches_first() {
        for op in [
            "setHiveBug",
            "removeHiveBug",
            "setHivePurpose",
            "setHivePullRequestNews",
            "setHivePaused",
            "setHiveTidyNotes",
        ] {
            assert!(told_to_bug_host(op), "{op}");
        }
        for op in ["setHivePullRequestNews", "setHivePaused", "setHiveTidyNotes"] {
            assert!(told_first(op), "{op}");
        }
        assert!(!told_first("setHiveBug") && !told_first("setHivePurpose"));
        // The host writes these itself, from its own home.
        assert!(!told_to_bug_host("setHiveNeeds"));
        assert!(!told_to_bug_host("renameChat"));
    }

    /// An Edit sent on to the bug's host carries the row's template, so a
    /// host that missed the New bug's send is seeded after all; the op's
    /// own template, and a row without one, are left as they are.
    #[test]
    fn a_forwarded_join_carries_the_rows_template() {
        let row = || {
            Some((
                "pull-request-review".to_string(),
                Some("Europe/Zurich".to_string()),
            ))
        };
        let mut edit = json!({"op": "setHiveBug", "chatId": "c1", "species": "moth"});
        with_row_template(&mut edit, row());
        assert_eq!(edit["template"], "pull-request-review");
        assert_eq!(edit["templateTz"], "Europe/Zurich");

        let mut new = json!({"op": "setHiveBug", "chatId": "c1", "template": "ci-failures",
            "templateTz": "UTC"});
        with_row_template(&mut new, row());
        assert_eq!(new["template"], "ci-failures");
        assert_eq!(new["templateTz"], "UTC");

        let mut plain = json!({"op": "setHiveBug", "chatId": "c1"});
        with_row_template(&mut plain, None);
        assert!(plain.get("template").is_none() && plain.get("templateTz").is_none());

        let mut no_tz = json!({"op": "setHiveBug", "chatId": "c1"});
        with_row_template(&mut no_tz, Some(("morning-summary".into(), None)));
        assert_eq!(no_tz["template"], "morning-summary");
        assert!(no_tz.get("templateTz").is_none());
    }

    /// A join sent on to the host says it is one; an Edit doesn't.
    #[test]
    fn a_forwarded_join_says_it_is_one() {
        let mut join = json!({"op": "setHiveBug", "chatId": "c1", "species": "moth"});
        mark_rejoin(&mut join, false);
        assert_eq!(join["rejoin"], true);
        let mut edit = json!({"op": "setHiveBug", "chatId": "c1", "species": "moth"});
        mark_rejoin(&mut edit, true);
        assert!(edit.get("rejoin").is_none());
    }
}
