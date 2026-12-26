//! Recently deleted sessions (docs/design/inbox.md, "Trash";
//! `halterio_proto::session_trash`). Deleting a session moves it to the trash
//! (`Mutate trashChat`, `rpc/session_trash.rs`); this service removes it for
//! good once its 30 days are up, and stops a run this device hosts when another
//! device deleted the session.
//!
//! What "for good" removes is what a delete removed at once before: the
//! session's doc on this device (its local snapshot), and through the `chats`
//! tombstone that stays behind, its Cloud machine (the edge's orphan sweep
//! deletes a machine whose chat is gone and not in the trash). Harness session
//! files, run journals, uploads and worktrees were never removed by a delete,
//! and still aren't: Settings → Storage (`crate::storage_usage`) offers the
//! journals and worktrees of sessions gone for good, when someone asks. For
//! the worktrees, this service notes the working folders of this device's
//! sessions it sees in the trash (`note_trashed_worktrees`), as evidence.
//!
//! The device that deleted a session removes it; another one only after a
//! week's grace, or at once when that device has left the account. Nothing
//! happens before the replica has heard the account, so a restore made on
//! another device is never undone by a stale copy.

use std::time::Duration;

use halterio_proto::session_trash::TrashedSession;
use tokio_util::sync::CancellationToken;

use crate::doc_host::DocHost;
use crate::sessions::SessionsEngine;
use crate::workspace_host::WorkspaceHost;

/// The period is 30 days long; a sweep every ten minutes is plenty.
const SWEEP_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// The trash rows `device` should remove for good at `now_ms`. A session that
/// went with another goes when that one goes, or on its own if that one has
/// left the trash already.
pub fn due_purges(
    trash: &[TrashedSession],
    device: &str,
    known_device: impl Fn(&str) -> bool,
    now_ms: i64,
) -> Vec<String> {
    trash
        .iter()
        .filter(|row| {
            row.with_session_id
                .as_deref()
                .is_none_or(|with| trash.iter().all(|other| other.session_id != with))
        })
        .filter(|row| row.due_on(device, known_device(&row.deleted_by), now_ms))
        .map(|row| row.session_id.clone())
        .collect()
}

/// Remove `chat_id` and the sessions that went with it for good, on this
/// device. Returns the ids removed (empty when it wasn't in the trash).
pub fn purge(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    sessions: &SessionsEngine,
    chat_id: &str,
) -> Vec<String> {
    // Settings → Storage may offer their worktrees once they're gone.
    crate::storage_usage::note_trashed_worktrees(workspace, sessions, doc_host.device_id());
    let removed = workspace.forget_trashed(chat_id);
    for id in &removed {
        doc_host.purge_chat(id);
    }
    removed
}

#[derive(Clone)]
pub struct SessionTrash {
    workspace: WorkspaceHost,
    doc_host: DocHost,
    sessions: SessionsEngine,
    shutdown: CancellationToken,
}

impl SessionTrash {
    pub fn start(
        workspace: WorkspaceHost,
        doc_host: DocHost,
        sessions: SessionsEngine,
        device_id: &str,
    ) -> Self {
        let service = Self {
            workspace,
            doc_host,
            sessions,
            shutdown: CancellationToken::new(),
        };
        // A Cloud machine runs agents; the account's own devices tidy up.
        if !halterio_proto::is_cloud_device(device_id, "") {
            tokio::spawn(service.clone().run(device_id.to_owned()));
        }
        service
    }

    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    async fn run(self, device_id: String) {
        let mut preferences = self.workspace.watch_sidebar_preferences();
        let mut tick = tokio::time::interval(SWEEP_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                _ = tick.tick() => {
                    self.sweep_once(&device_id, chrono::Utc::now().timestamp_millis());
                    // A bug's home goes with its session, deleted here or
                    // on another device (`crate::hive::forget_gone`).
                    if self.workspace.in_sync() {
                        self.sessions.forget_hive_homes();
                    }
                }
                changed = preferences.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            self.stop_trashed_runs(&device_id).await;
        }
    }

    /// A session deleted on another device keeps no run going here.
    async fn stop_trashed_runs(&self, device_id: &str) {
        let trash = self.workspace.trashed_sessions();
        for row in trash.iter().filter(|row| row.device_id == device_id) {
            if self.sessions.turn_in_flight(&row.session_id)
                && let Err(error) = self.sessions.terminate(&row.session_id).await
            {
                tracing::debug!(chat = %row.session_id, %error, "stopping a deleted session failed");
            }
        }
    }

    fn sweep_once(&self, device_id: &str, now_ms: i64) {
        if !self.workspace.in_sync() {
            return;
        }
        let trash = self.workspace.trashed_sessions();
        if trash.is_empty() {
            return;
        }
        // Settings → Storage's evidence, also for sessions another device
        // removes for good before this one does.
        crate::storage_usage::note_trashed_worktrees(&self.workspace, &self.sessions, device_id);
        let devices = self.workspace.read_devices().unwrap_or_default();
        let known = |id: &str| devices.iter().any(|device| device.id == id);
        for id in due_purges(&trash, device_id, known, now_ms) {
            let removed = purge(&self.workspace, &self.doc_host, &self.sessions, &id);
            tracing::info!(chat = %id, removed = removed.len(), "removed a deleted session for good");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::session_trash::{KEEP_MS, OTHERS_GRACE_MS};

    fn row(id: &str, by: &str, at: i64, with: Option<&str>) -> TrashedSession {
        TrashedSession {
            session_id: id.into(),
            title: None,
            space_id: None,
            device_id: "mac".into(),
            deleted_at_ms: at,
            deleted_by: by.into(),
            with_session_id: with.map(str::to_owned),
        }
    }

    #[test]
    fn purges_after_thirty_days_on_a_fake_clock() {
        let day = 24 * 60 * 60 * 1000;
        let trash = [
            row("old", "mac", 0, None),
            row("new", "mac", 20 * day, None),
        ];
        let known = |_: &str| true;
        assert!(due_purges(&trash, "mac", known, 29 * day).is_empty());
        assert_eq!(due_purges(&trash, "mac", known, 30 * day), ["old"]);
        assert_eq!(due_purges(&trash, "mac", known, 50 * day), ["old", "new"]);
    }

    #[test]
    fn another_device_waits_unless_the_deleter_left_the_account() {
        let trash = [row("s", "laptop", 0, None)];
        assert!(due_purges(&trash, "mac", |_| true, KEEP_MS).is_empty());
        assert_eq!(
            due_purges(&trash, "mac", |_| true, KEEP_MS + OTHERS_GRACE_MS),
            ["s"]
        );
        assert_eq!(due_purges(&trash, "mac", |_| false, KEEP_MS), ["s"]);
    }

    #[test]
    fn a_session_that_went_with_another_goes_with_it() {
        let trash = [
            row("lead", "mac", 0, None),
            row("helper", "mac", 0, Some("lead")),
        ];
        assert_eq!(due_purges(&trash, "mac", |_| true, KEEP_MS), ["lead"]);
        let alone = [row("helper", "mac", 0, Some("lead"))];
        assert_eq!(due_purges(&alone, "mac", |_| true, KEEP_MS), ["helper"]);
    }
}
