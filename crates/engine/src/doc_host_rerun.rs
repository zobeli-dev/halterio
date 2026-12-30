//! A level refusal's "Run with Full access" (DAN-118): the doc host's side.
//!
//! A run asked for a level its agent can't hold on this computer, and the
//! host refused it (`crate::sessions`, AG-4). The person picks a level on the
//! error card, and the refused message runs again at that level, with
//! nothing retyped: a fresh attempt of its latest Run, with the same payload
//! and message id, so the transcript shows no second bubble (the executor's
//! user entry dedupes by message id). The attempt keeps the original's agent,
//! so a parent agent that sent the message still hears how it went. The
//! chat's row asks for the new level from now on, so its next sender (a
//! parent's `send_message`) asks for what ran.
//!
//! Only the person reaches this (`RerunAtLevel` isn't an agent method), and a
//! session the host holds to its level stays held: the run path clamps it
//! again (`crate::agent_gate`), whatever level is asked here.

use halterio_doc::{
    CommandBasedOn, MessagePart, MessageRole, SealedBody, SessionCommandEntry,
    SessionCommandPayload, SessionCommandStatus,
};
use halterio_proto::SandboxLevel;
use halterio_proto::run_errors::{LevelProblem, level_problem};

use super::{DocHost, command_transfers};
use crate::{EngineError, new_id, now_ms};

/// The latest Run of the chat's last message, when a level refusal answered
/// it and nothing has since.
fn refused_run(
    messages: &[halterio_doc::SessionMessageEntry],
    commands: &[SessionCommandEntry],
) -> Result<SessionCommandEntry, String> {
    let user = messages
        .iter()
        .rposition(|entry| entry.role == MessageRole::User)
        .ok_or("This session has no message to run again")?;
    let refused = messages[user + 1..].iter().any(|entry| {
        entry.parts.iter().any(|part| {
            matches!(part, MessagePart::Error { message, .. }
                if level_problem(message) == Some(LevelProblem::Refused))
        })
    });
    if !refused {
        return Err("This session’s last message wasn’t refused for its access level".into());
    }
    let message_id = &messages[user].id;
    commands
        .iter()
        .filter(|command| {
            matches!(&command.payload,
                SessionCommandPayload::Run { message_id: id, .. } if id == message_id)
        })
        .max_by_key(|command| command.issued_at)
        .cloned()
        .ok_or_else(|| "Halterio couldn’t find the message that was refused".into())
}

impl DocHost {
    /// Run `chat_id`'s refused message again at `level`.
    pub fn rerun_at_level(&self, chat_id: &str, level: SandboxLevel) -> Result<(), EngineError> {
        let other = |message: String| EngineError::Other(message);
        let workspace = self
            .workspace()
            .ok_or_else(|| other("No workspace".into()))?;
        let chat = workspace
            .chat(chat_id)?
            .ok_or_else(|| other("That session no longer exists".into()))?;
        if chat.device_id != self.device_id() {
            return Err(other("A session runs again on its own computer".into()));
        }
        if self
            .sessions()
            .is_some_and(|sessions| sessions.turn_in_flight(chat_id))
        {
            return Err(other("This session is already running".into()));
        }
        let handle = self.open(chat_id)?;
        let messages = handle.doc.read_entries()?;
        let commands = handle.doc.read_commands()?;
        let old = refused_run(&messages, &commands).map_err(other)?;
        let SessionCommandPayload::Run {
            mut request,
            message_id,
        } = old.payload
        else {
            unreachable!("refused_run returns Run commands")
        };
        request.sandbox = level;
        // The first attempt made its worktree and pointed the row at it.
        if request.worktree.take().is_some()
            && let Some(cwd) = chat.cwd.clone()
        {
            request.cwd = cwd;
        }
        if let Some(mut config) = chat.config.clone()
            && config.sandbox != level
        {
            config.sandbox = level;
            workspace.set_chat_config(chat_id, &config)?;
        }
        let now = now_ms();
        let attempt = SessionCommandEntry {
            id: new_id(),
            payload: SessionCommandPayload::Run {
                request,
                message_id,
            },
            issued_by: self.inner.config.device_id.clone(),
            issued_at: now,
            based_on: messages.last().map(|m| CommandBasedOn {
                turn_id: Some(m.id.clone()),
                frontier: None,
            }),
            expires_at: Some(now + halterio_doc::COMMAND_DEFAULT_TTL_MS),
            status: SessionCommandStatus::Pending,
            resolution: None,
            agent: old.agent,
        };
        tracing::info!(chat = %chat_id, old = %old.id, new = %attempt.id, ?level,
            "running a refused message again at the level the person picked");
        let sealed = self.row_gate().map(|_| {
            let body = serde_json::to_value(&attempt.payload).unwrap_or_default();
            let seal = self.own_command_seal(
                chat_id,
                &attempt.id,
                &body,
                attempt.expires_at,
                attempt.agent.as_ref(),
            );
            SealedBody { body, seal }
        });
        self.boot_hold().sent_here(&attempt.id);
        handle.doc.queue_command_sealed(&attempt, sealed.as_ref())?;
        let transfers = command_transfers(&attempt);
        self.spawn_command_delivery(chat_id, attempt, transfers);
        if tokio::runtime::Handle::try_current().is_ok() {
            let host = self.clone();
            self.spawn_worker(async move { host.drain_commands(&handle).await });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::{MessageStatus, SessionMessageEntry};

    fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts,
            created_at: 0,
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn text(text: &str) -> MessagePart {
        MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }
    }

    fn error(message: &str) -> MessagePart {
        MessagePart::Error {
            id: "e0".into(),
            message: message.into(),
        }
    }

    fn run(id: &str, message_id: &str, issued_at: i64) -> SessionCommandEntry {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "payload": {"kind": "run", "messageId": message_id, "request": {
                "prompt": "p", "model": null, "reasoning": null, "cwd": "/w",
                "sandbox": "read-only", "resume": null,
            }},
            "issuedBy": "d",
            "issuedAt": issued_at,
            "status": "applied",
        }))
        .unwrap()
    }

    const REFUSED: &str = "Cursor doesn’t enforce a sandbox, so this session can’t run with \
                           Read only: the agent would have full access. Run it with Full access.";

    #[test]
    fn the_latest_run_of_the_refused_message_runs_again() {
        let messages = [
            entry("u1", MessageRole::User, vec![text("first")]),
            entry("a1", MessageRole::Assistant, vec![text("done")]),
            entry("u2", MessageRole::User, vec![text("look around")]),
            entry("a2", MessageRole::Assistant, vec![error(REFUSED)]),
        ];
        let commands = [run("c1", "u1", 1), run("c2", "u2", 2), run("c3", "u2", 3)];
        assert_eq!(refused_run(&messages, &commands).unwrap().id, "c3");
    }

    #[test]
    fn only_a_level_refusal_after_the_last_message_runs_again() {
        let commands = [run("c1", "u1", 1)];
        let other_error = [
            entry("u1", MessageRole::User, vec![text("hi")]),
            entry(
                "a1",
                MessageRole::Assistant,
                vec![error("Claude is overloaded")],
            ),
        ];
        assert!(refused_run(&other_error, &commands).is_err());
        let answered = [
            entry("u0", MessageRole::User, vec![text("old")]),
            entry("a0", MessageRole::Assistant, vec![error(REFUSED)]),
            entry("u1", MessageRole::User, vec![text("hi")]),
            entry("a1", MessageRole::Assistant, vec![text("hello")]),
        ];
        assert!(
            refused_run(&answered, &commands).is_err(),
            "already answered"
        );
        let held = [
            entry("u1", MessageRole::User, vec![text("hi")]),
            entry(
                "a1",
                MessageRole::Assistant,
                vec![error(
                    "Cursor doesn’t enforce a sandbox, and this session is held to Read only, \
                     so it can’t run on Cursor.",
                )],
            ),
        ];
        assert!(
            refused_run(&held, &commands).is_err(),
            "held sessions stay held"
        );
    }
}
