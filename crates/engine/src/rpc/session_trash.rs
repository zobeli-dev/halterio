//! `Mutate trashChat | restoreChat | purgeChat`: Recently deleted
//! (`crate::session_trash`, docs/design/inbox.md).
//!
//! `trashChat` does what `deleteChat` did at once, minus what Restore would
//! need: it stops the run this engine hosts, puts a Cloud session's machine
//! to sleep (deleting it is left to the end), and moves the rows to the
//! trash. `deleteChat` stays the immediate delete, for older callers and for
//! cleanups that were never a session to the person.

use super::*;
use crate::cloud_client::SessionAction;

impl EngineRpc {
    pub(super) fn trash_chat_op(&self, chat_id: String) -> Result<(), RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        let Some(chat) = self.workspace.chat(&chat_id).map_err(failed)? else {
            // Gone already, as a second delete of it always was.
            return Ok(());
        };
        let on_cloud = halterio_proto::is_cloud_device(&chat.device_id, "");
        // A Cloud session's children on Cloud go with it, as they did with a
        // delete: its delegates and its side chats on its machine.
        let children: Vec<String> = if on_cloud {
            self.workspace
                .read_chats()
                .unwrap_or_default()
                .into_iter()
                .filter(|child| {
                    child.parent_chat_id.as_deref() == Some(chat_id.as_str())
                        && halterio_proto::is_cloud_device(&child.device_id, "")
                })
                .map(|child| child.id)
                .collect()
        } else {
            Vec::new()
        };
        let now = chrono::Utc::now().timestamp_millis();
        self.voice.retire_chat(&chat_id);
        self.workspace
            .trash_chat(&chat_id, None, now)
            .map_err(failed)?;
        crate::design::service().forget_chat(&chat_id);
        for child in &children {
            self.voice.retire_chat(child);
            if let Err(err) = self.workspace.trash_chat(child, Some(&chat_id), now) {
                tracing::warn!(chat = %child, error = %err, "deleting a Cloud session's child failed");
            }
        }
        let stopped: Vec<String> = std::iter::once(chat_id).chain(children).collect();
        // Stop the runs this engine hosts. The doc stays for a restore.
        let sessions = self.sessions.clone();
        let stop = stopped.clone();
        tokio::spawn(async move {
            for chat_id in stop {
                if let Err(err) = sessions.terminate(&chat_id).await {
                    tracing::debug!(chat = %chat_id, error = %err, "trashChat stop skipped");
                }
                sessions.forget_status(&chat_id);
            }
        });
        if on_cloud {
            let cloud = self.cloud();
            tokio::spawn(async move {
                for chat_id in stopped {
                    if let Err(err) = cloud.session_action(&chat_id, SessionAction::Sleep).await {
                        tracing::warn!(chat = %chat_id, error = %err, "deleted session's Cloud machine kept awake");
                    }
                }
            });
        }
        Ok(())
    }

    pub(super) fn restore_chat_op(&self, chat_id: String) -> Result<(), RpcError> {
        let restored = self
            .workspace
            .restore_chat(&chat_id)
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if restored.is_empty() {
            return Err(RpcError::Failed(
                "That session isn’t in Recently deleted any more".into(),
            ));
        }
        // A session whose project was removed since comes back without one
        // (a project-less session), not hidden under a project that's gone.
        for id in &restored {
            let Ok(Some(mut chat)) = self.workspace.chat(id) else {
                continue;
            };
            let gone = chat
                .space_id
                .as_deref()
                .is_some_and(|space| matches!(self.workspace.space(space), Ok(None)));
            if gone {
                chat.space_id = None;
                if let Err(err) = self.workspace.import_chat_row(&chat) {
                    tracing::warn!(chat = %id, error = %err, "restored session kept its removed project");
                }
            }
        }
        Ok(())
    }

    /// Delete now (`chatId`), or Empty (no `chatId`): everything in the
    /// trash that isn't only there with another session.
    pub(super) fn purge_chat_op(&self, chat_id: Option<String>) -> Result<(), RpcError> {
        let trash = self.workspace.trashed_sessions();
        let targets: Vec<String> = match chat_id {
            Some(id) => vec![id],
            None => trash
                .iter()
                .filter(|row| row.with_session_id.is_none())
                .map(|row| row.session_id.clone())
                .collect(),
        };
        let mut cloud_machines = Vec::new();
        for target in targets {
            let purged = crate::session_trash::purge(
                &self.workspace,
                &self.doc_host,
                &self.sessions,
                &target,
            );
            for id in purged {
                let restored = self.workspace.chat(&id).ok().flatten().is_some();
                let on_cloud = trash.iter().any(|row| {
                    row.session_id == id && halterio_proto::is_cloud_device(&row.device_id, "")
                });
                if on_cloud && !restored {
                    cloud_machines.push(id);
                }
            }
        }
        // The edge would delete them on its own once their chats are gone;
        // Delete now means now.
        self.delete_cloud_machines(cloud_machines);
        Ok(())
    }
}
