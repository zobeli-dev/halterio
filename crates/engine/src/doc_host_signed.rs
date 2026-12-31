//! Signed rows (docs/design/one-connection-model.md §5.2, P4): the doc
//! host's side. Rows this engine writes are sealed ([`DocHost::seal_row`]);
//! commands and queued messages are checked before the host acts on them
//! ([`DocHost::refused_command`], [`DocHost::refused_queued`]). The rules are
//! in [`crate::signed_rows`].

use std::sync::Arc;

use halterio_doc::{
    MessagePart, MessageRole, MessageStatus, QueuedMessage, SealedBody, SessionCommandEntry,
    SessionCommandPayload, SessionMessageEntry,
};
use halterio_proto::mesh::AgentOrigin;
use halterio_proto::signed_rows::{RowKind, RowSeal, command_body_v2, queued_body, valid_row_id};

use super::{ChatDocHandle, DocHost, lock};
use crate::EngineError;
use crate::signed_rows::{RowGate, Verdict, attaches_local_files};

/// RC-2: why a command whose id appears on more than one row wasn't run.
/// Why a sealed row whose payload changed between reads was refused (F1-8).
const CHANGED_REFUSAL: &str = "This computer didn’t run this: the command changed while it \
     was being checked.";
const DUPLICATE_REFUSAL: &str = "This computer didn’t run this: another command in this \
    session has the same id, so it may have been changed on the way.";

/// RC-5: why a queued message that already went out wasn't sent again.
const REPLAY_REFUSAL: &str = "This computer didn’t send this again: it was already sent. \
    A copy of it may have been put back in the queue on the way.";

/// A command as a client sealed it (`QueueCommand`'s `commandId`, `seal`
/// and the `command` exactly as sent).
#[derive(Clone, Debug)]
pub struct ClientSeal {
    pub command_id: String,
    pub body: serde_json::Value,
    pub seal: Option<RowSeal>,
}

impl DocHost {
    /// Engine assembly: seal the rows this engine writes and check the rows
    /// it hosts. Without a gate (tests, bare engines) rows are written
    /// unsigned and run unchecked, as before P4.
    pub fn set_row_gate(&self, gate: Arc<RowGate>) {
        let _ = self.inner.row_gate.set(gate);
    }

    pub(crate) fn row_gate(&self) -> Option<&Arc<RowGate>> {
        self.inner.row_gate.get()
    }

    /// The id and stored body for a command this engine is about to write,
    /// and its seal ([`RowGate::seal_for_caller`]). A relay caller's own
    /// seal (a phone's, a forwarding computer's) is kept with the body it
    /// signed; anyone else's row is this engine's to vouch for.
    pub(crate) fn command_seal(
        &self,
        chat_id: &str,
        payload: &SessionCommandPayload,
        client: Option<ClientSeal>,
        expires_at: Option<i64>,
        agent: Option<&AgentOrigin>,
    ) -> Result<(String, Option<SealedBody>), EngineError> {
        let id = match &client {
            Some(client) if !valid_row_id(&client.command_id) => {
                return Err(EngineError::Other("commandId isn’t a valid id".into()));
            }
            Some(client) => client.command_id.clone(),
            None => crate::new_id(),
        };
        if self.row_gate().is_none() {
            return Ok((id, None));
        }
        if let Some(client) = client
            && client.seal.is_some()
            && halterio_rpc::caller().is_relay()
        {
            return Ok((
                id,
                Some(SealedBody {
                    body: client.body,
                    seal: client.seal,
                }),
            ));
        }
        let body = serde_json::to_value(payload).unwrap_or_default();
        let seal = self.own_command_seal(chat_id, &id, &body, expires_at, agent);
        Ok((id, Some(SealedBody { body, seal })))
    }

    /// This engine's seal over a command row it writes for the current
    /// caller (none through the plaintext relay): version 2, which signs the
    /// row's expiry and agent too (RC-2), when the chat's host checks it;
    /// version 1 for an older host.
    pub(crate) fn own_command_seal(
        &self,
        chat_id: &str,
        id: &str,
        body: &serde_json::Value,
        expires_at: Option<i64>,
        agent: Option<&AgentOrigin>,
    ) -> Option<RowSeal> {
        let gate = self.row_gate()?;
        if halterio_rpc::caller().is_relay() {
            return None;
        }
        let v2 = self.remote_host_for(chat_id).is_none_or(|host| {
            self.workspace().is_some_and(|workspace| {
                workspace.device_supports(&host, halterio_proto::capabilities::SIGNED_ROWS_V2)
            })
        });
        if !v2 {
            return gate.seal(RowKind::Command, chat_id, id, body);
        }
        let agent = serde_json::to_value(agent).unwrap_or_default();
        gate.seal_v2(
            RowKind::Command,
            chat_id,
            id,
            &command_body_v2(body, expires_at, &agent),
        )
    }

    /// This engine's seal over a queued row's text and attachments for the
    /// current caller, when it has a gate.
    pub(crate) fn queued_seal(
        &self,
        chat_id: &str,
        row_id: &str,
        text: &str,
        attachments: &[String],
    ) -> Option<RowSeal> {
        self.row_gate()?.seal_for_caller(
            RowKind::Queued,
            chat_id,
            row_id,
            &queued_body(text, attachments),
        )
    }

    /// This engine's own seal over a queued row it writes itself (a command
    /// it already checked, held for the turn end), whoever the caller is.
    pub(crate) fn own_queued_seal(&self, chat_id: &str, item: &QueuedMessage) -> Option<RowSeal> {
        self.row_gate()?.seal(
            RowKind::Queued,
            chat_id,
            &item.id,
            &queued_body(&item.text, &item.attachments),
        )
    }

    /// Check `entry` before running it. `Some(message)`: refused, and the
    /// reason is audited. `sealed` overrides the doc's copy (a relayed
    /// command that hasn't landed in the doc yet).
    ///
    /// On the drain (`sealed` is `None`) the row is read once, and a sealed
    /// row's payload, expiry and agent are put into `entry` from that read:
    /// the drain runs exactly what was checked (review F1-8), and the v2
    /// hash covers the row's raw `agent` JSON, not a re-encoding (F1-9).
    pub(crate) fn refused_command(
        &self,
        handle: &ChatDocHandle,
        entry: &mut SessionCommandEntry,
        sealed: Option<SealedBody>,
    ) -> Option<String> {
        let gate = self.row_gate()?;
        let mut raw_agent = None;
        let sealed = match sealed {
            Some(sealed) => sealed,
            None => {
                // RC-2: the seal checked is the one on the row that runs. Two
                // rows with one id (a forged copy beside a signed original)
                // can't be told apart, so neither runs.
                if handle.doc.command_id_count(&entry.id).unwrap_or(0) > 1 {
                    tracing::warn!(chat = %handle.chat_id, command = %entry.id,
                        "signed rows: refused a command id that appears more than once");
                    return Some(DUPLICATE_REFUSAL.into());
                }
                match handle.doc.command_row(&entry.id).ok().flatten() {
                    Some((sealed, row)) if sealed.seal.is_some() => {
                        let Ok(payload) =
                            serde_json::from_value::<SessionCommandPayload>(sealed.body.clone())
                        else {
                            return Some(CHANGED_REFUSAL.into());
                        };
                        if std::mem::discriminant(&payload) != std::mem::discriminant(&entry.payload)
                        {
                            return Some(CHANGED_REFUSAL.into());
                        }
                        entry.payload = payload;
                        entry.expires_at =
                            row.get("expiresAt").and_then(serde_json::Value::as_i64);
                        let agent = row.get("agent").cloned().unwrap_or(serde_json::Value::Null);
                        entry.agent = serde_json::from_value(agent.clone()).ok().flatten();
                        raw_agent = Some(agent);
                        sealed
                    }
                    Some((sealed, _)) => sealed,
                    None => SealedBody {
                        body: serde_json::to_value(&entry.payload).unwrap_or_default(),
                        seal: None,
                    },
                }
            }
        };
        // A version 2 seal also signs the row's expiry and agent (RC-2).
        let sealed = match &sealed.seal {
            Some(seal) if seal.version() == 2 => SealedBody {
                body: command_body_v2(
                    &sealed.body,
                    entry.expires_at,
                    &raw_agent.unwrap_or_else(|| {
                        serde_json::to_value(&entry.agent).unwrap_or_default()
                    }),
                ),
                seal: sealed.seal.clone(),
            },
            _ => sealed,
        };
        let uploads = self.inner.uploads.get().map(|u| u.dir().to_path_buf());
        let needs_workspace = match &entry.payload {
            SessionCommandPayload::Run { request, .. } => {
                attaches_local_files(&request.attachments, uploads.as_deref())
            }
            _ => false,
        };
        match gate.check(
            RowKind::Command,
            &handle.chat_id,
            &entry.id,
            &sealed,
            needs_workspace,
        ) {
            Verdict::Refused(refusal) => Some(refusal.message(&gate.name_of(refusal.signer()))),
            // Written here: checked when this engine wrote it.
            Verdict::Signed { signer } if signer == gate.device_id() => None,
            Verdict::Signed { signer } => self.remote_run_refusal(handle, entry, &signer),
            // An older app's row (no seal, or a signer this computer can't
            // look up): it can't be told from anyone's while "Allow older
            // Halterio apps" is on, and is refused when it's off. A remote
            // caller's `QueueCommand` was checked when it arrived.
            Verdict::Unverified => None,
        }
    }

    /// RC-1 on the host: a Run another device sealed (`signer`) works in a
    /// folder [`crate::run_trust`] allows.
    fn remote_run_refusal(
        &self,
        handle: &ChatDocHandle,
        entry: &SessionCommandEntry,
        signer: &str,
    ) -> Option<String> {
        let SessionCommandPayload::Run { request, .. } = &entry.payload else {
            return None;
        };
        let (Some(workspace), Some(repos)) = (self.workspace(), self.inner.repos.get()) else {
            return None;
        };
        if let Err(refusal) =
            crate::run_trust::check_run_folders(workspace, repos, &handle.chat_id, request)
        {
            tracing::warn!(chat = %handle.chat_id, command = %entry.id, %signer,
                "refused a run from another device: {refusal}");
            return Some(format!("This computer didn’t run this: {refusal}."));
        }
        None
    }

    /// [`Self::refused_command`] for a queued message the host just took.
    pub(crate) fn refused_queued(
        &self,
        handle: &ChatDocHandle,
        item: &QueuedMessage,
    ) -> Option<String> {
        let gate = self.row_gate()?;
        let uploads = self.inner.uploads.get().map(|u| u.dir().to_path_buf());
        let sealed = SealedBody {
            body: queued_body(&item.text, &item.attachments),
            seal: item.seal.clone(),
        };
        match gate.check(
            RowKind::Queued,
            &handle.chat_id,
            &item.id,
            &sealed,
            attaches_local_files(&item.attachments, uploads.as_deref()),
        ) {
            Verdict::Refused(refusal) => Some(refusal.message(&gate.name_of(refusal.signer()))),
            Verdict::Signed { .. } | Verdict::Unverified => None,
        }
    }

    /// The queue of a session handed off to another computer, as this host
    /// would send it: the other one seals the rows as its own, so a row this
    /// host wouldn't run doesn't go along. Why is said in the chat.
    pub(crate) fn queue_to_hand_off(
        &self,
        handle: &Arc<ChatDocHandle>,
    ) -> Result<Vec<QueuedMessage>, EngineError> {
        let mut queue = handle.doc.read_queue()?;
        queue.retain(|item| {
            if self.queued_row_sent(handle, item) {
                return false;
            }
            let refusal = self.refused_queued(handle, item);
            if let Some(message) = &refusal {
                self.show_refusal(handle, &item.id, message);
            }
            refusal.is_none()
        });
        Ok(queue)
    }

    /// RC-5: the host-note key of a queued row this host sent. Host notes
    /// are apart from the command ledger (F1-2), so a command id can't make
    /// a row look sent.
    fn sent_queued_key(chat_id: &str, row_id: &str) -> String {
        format!("queued:{chat_id}:{row_id}")
    }

    /// Whether this host already sent `item` as a turn (RC-5). Only with a
    /// gate, like the rest of the signed-row checks.
    fn queued_row_sent(&self, handle: &ChatDocHandle, item: &QueuedMessage) -> bool {
        self.row_gate().is_some()
            && self
                .inner
                .store
                .has_host_note(&Self::sent_queued_key(&handle.chat_id, &item.id))
                .unwrap_or(false)
    }

    /// Record that `item` went out as a turn, so the same row put back in
    /// the queue is refused (RC-5). Recorded once it went: a send that
    /// failed puts the row back to be sent again.
    pub(crate) fn note_queued_sent(&self, handle: &ChatDocHandle, item: &QueuedMessage) {
        if self.row_gate().is_none() {
            return;
        }
        let key = Self::sent_queued_key(&handle.chat_id, &item.id);
        if let Err(err) = self.inner.store.note_host(&key) {
            tracing::warn!(chat = %handle.chat_id, row = %item.id, error = %err,
                "host-note write for a sent queued message failed");
        }
    }

    /// Say in the chat that a row wasn't run, the way a run that failed to
    /// start says why: an entry with an error part. Once per row.
    pub(crate) fn show_refusal(&self, handle: &Arc<ChatDocHandle>, row_id: &str, message: &str) {
        let id = format!("refused:{row_id}");
        let shown = handle
            .doc
            .read_entries()
            .is_ok_and(|entries| entries.iter().any(|e| e.id == id));
        if shown {
            return;
        }
        let entry = SessionMessageEntry {
            id: id.clone(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Error {
                id: "e0".into(),
                message: message.to_string(),
            }],
            created_at: crate::now_ms(),
            device_id: self.inner.config.device_id.clone(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        if let Err(err) = handle.doc.push_message(&entry) {
            tracing::warn!(chat = %handle.chat_id, error = %err, "refusal entry failed");
        }
        self.save_snapshot(handle);
    }

    /// Host side of a refused queued row: it's out of the queue already;
    /// say why in the chat instead of sending it. `true` when refused.
    pub(crate) fn refuse_taken_row(
        &self,
        handle: &Arc<ChatDocHandle>,
        item: &QueuedMessage,
    ) -> bool {
        let message = if self.queued_row_sent(handle, item) {
            // RC-5: a row put back after it went out (same id, text and
            // seal) is a replay, not a new message.
            tracing::warn!(chat = %handle.chat_id, row = %item.id,
                "signed rows: refused a queued message that was already sent");
            Some(REPLAY_REFUSAL.to_string())
        } else {
            self.refused_queued(handle, item)
        };
        let Some(message) = message else {
            return false;
        };
        lock(&handle.held_sends).remove(&item.id);
        handle.publish_queue();
        self.show_refusal(handle, &item.id, &message);
        true
    }
}

#[cfg(test)]
#[path = "doc_host_signed_tests.rs"]
mod tests;
