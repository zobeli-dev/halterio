//! The sessions engine's side of turn reliability (IM20; the retry itself is
//! [`crate::turn_retry`]): what a turn's end tells the retry book, the retry
//! on the session's row, sending the failed turn again, and the start
//! timeout for a turn the harness accepted but never started. `sessions.rs`
//! keeps only the hooks.

use std::sync::Arc;

use chrono::Utc;
use halterio_doc::MessagePart;
use halterio_proto::turn_retry::{TransientCause, TurnRetry, transient_cause};
use halterio_proto::{AgentEvent, DoneStatus, HarnessId};

use super::limit_wait::latest_user_message;
use super::{Inner, ResendClaim, SessionsEngine, native_command};
use crate::EngineError;
use crate::sessions::Resend;

/// How long a turn the harness accepted may go without a sign that it
/// started before it fails. A turn that has started and is quiet (a long
/// build) is never touched. `HALTERIO_TURN_START_TIMEOUT_MS` overrides it.
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// What the timed-out turn ends with. It says what happened and what to do.
pub(super) const START_TIMEOUT_MESSAGE: &str = "The agent didn’t start this turn within 5 \
     minutes, so Halterio stopped it. Send your message again to retry.";

fn start_timeout() -> std::time::Duration {
    std::env::var("HALTERIO_TURN_START_TIMEOUT_MS")
        .ok()
        .and_then(|ms| ms.parse::<u64>().ok())
        .map_or(START_TIMEOUT, std::time::Duration::from_millis)
}

/// Whether `event` shows the turn under way: anything from the model or the
/// agent's work, a heartbeat included, or the turn's end. A session starting,
/// a steer's boundary and context and command reports come from the CLI
/// before the provider has answered anything.
pub(super) fn starts_turn(event: &AgentEvent) -> bool {
    !matches!(
        event,
        AgentEvent::SessionStarted { .. }
            | AgentEvent::Steered { .. }
            | AgentEvent::ContextUsage { .. }
            | AgentEvent::AvailableCommands { .. }
    )
}

/// The start timeout of one run's current turn (see [`START_TIMEOUT`]).
pub(super) struct StartWatch {
    deadline: Option<tokio::time::Instant>,
    timeout: std::time::Duration,
}

impl StartWatch {
    /// Armed for a run that starts with a turn; an idle start has none yet.
    pub(super) fn new(idle: bool) -> Self {
        let timeout = start_timeout();
        Self {
            deadline: (!idle && !timeout.is_zero()).then(|| tokio::time::Instant::now() + timeout),
            timeout,
        }
    }

    /// A new turn was accepted into a parked runtime.
    pub(super) fn arm(&mut self) {
        if self.deadline.is_none() && !self.timeout.is_zero() {
            self.deadline = Some(tokio::time::Instant::now() + self.timeout);
        }
    }

    pub(super) fn saw(&mut self, event: &AgentEvent) {
        if starts_turn(event) {
            self.deadline = None;
        }
    }

    pub(super) fn deadline(&self) -> Option<tokio::time::Instant> {
        self.deadline
    }

    pub(super) fn disarm(&mut self) {
        self.deadline = None;
    }
}

/// A new message's hold on a retry it took: see `limit_wait::TakenWait`.
pub(super) struct TakenRetry<'a> {
    inner: &'a Inner,
    chat_id: &'a str,
}

impl Drop for TakenRetry<'_> {
    fn drop(&mut self) {
        if let Some(book) = self.inner.retry_book.get() {
            book.release_taken(self.chat_id);
            self.inner.refresh_limit_wait(self.chat_id);
        }
    }
}

impl SessionsEngine {
    /// Wire the retry book (called once at engine assembly).
    pub fn set_retry_book(&self, book: Arc<crate::turn_retry::Book>) {
        let _ = self.inner.retry_book.set(book);
    }

    pub(crate) fn retry_book(&self) -> Option<Arc<crate::turn_retry::Book>> {
        self.inner.retry_book.get().cloned()
    }

    /// Whether `chat_id` still wants its failed turn retried.
    pub(crate) fn retry_turn_wanted(&self, chat_id: &str) -> bool {
        self.inner.retry_turn_wanted(chat_id)
    }

    /// Send the turn a transient error failed again, under its own message
    /// id. The provider session that holds part of it gets Halterio's
    /// continuation; any other gets the request itself.
    pub(crate) async fn retry_failed_turn(
        &self,
        chat_id: &str,
        claimed: &crate::turn_retry::ClaimedRetry,
    ) -> Result<Resend, EngineError> {
        let cause = claimed.cause;
        self.resend_turn(
            chat_id,
            &claimed.message_id,
            &claimed.attachments,
            ResendClaim::Retry(claimed.claim),
            move |text| crate::turn_retry::continuation_prompt(cause, text),
        )
        .await
    }
}

impl Inner {
    /// What `chat_id`'s row says about a retry.
    pub(super) fn retry_row(&self, chat_id: &str) -> Option<TurnRetry> {
        self.retry_book.get()?.row(chat_id)
    }

    /// Hold `chat_id`'s retry for a message that isn't the one it retries.
    pub(super) fn take_turn_retry<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: Option<&str>,
    ) -> Option<TakenRetry<'a>> {
        let took = self.retry_book.get()?.take(chat_id, message_id);
        took.then(|| {
            self.refresh_limit_wait(chat_id);
            TakenRetry {
                inner: self,
                chat_id,
            }
        })
    }

    /// The session exists, this device hosts it, it isn't settled, it isn't
    /// an automation run (automations keep their own rules), and the
    /// account's switch is on.
    pub(super) fn retry_turn_wanted(&self, chat_id: &str) -> bool {
        let Some(workspace) = self.workspace() else {
            return false;
        };
        let open = workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .is_some_and(|chat| chat.device_id == self.device_id && !chat.archived);
        open
            && !crate::automations::is_automation_chat(chat_id)
            && self.retry_book.get().is_some_and(|book| book.on())
    }

    /// Tell the retry book how a turn ended, ahead of the status that says
    /// so, as for limits: the queue goes the moment that lands.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_turn_end_for_retry(
        &self,
        chat_id: &str,
        run_id: &str,
        harness_id: HarnessId,
        status: DoneStatus,
        parts: &[MessagePart],
        stopped_by_person: bool,
        limited: bool,
    ) {
        let Some(book) = self.retry_book.get() else {
            return;
        };
        let cause = turn_failure_cause(status, parts, stopped_by_person || limited).filter(|_| {
            !self.has_pending_steers(chat_id, run_id) && !self.continues_with_sent_message(chat_id)
        });
        let message_id = cause
            .and_then(|_| self.doc_host()?.open(chat_id).ok())
            .and_then(|handle| latest_user_message(&handle.doc().read_entries().ok()?))
            .filter(|(_, text)| !native_command(text, harness_id))
            .map(|(id, _)| id);
        let attachments = message_id
            .as_deref()
            .map_or_else(Vec::new, |id| self.sent_images(chat_id, id));
        if let Some(cause) = cause {
            tracing::info!(chat = %chat_id, ?cause, "a turn failed on a transient provider error");
        }
        book.turn_ended(
            chat_id,
            harness_id,
            crate::turn_retry::TurnEnd {
                message_id,
                attachments,
                cause,
            },
            self.retry_turn_wanted(chat_id),
            || self.stopped_since_send(chat_id),
            Utc::now(),
        );
    }
}

/// Why a turn that just ended is worth retrying: it failed, nobody stopped
/// it, no limit stopped it, and its last error is a transient provider one.
pub(super) fn turn_failure_cause(
    status: DoneStatus,
    parts: &[MessagePart],
    stopped_or_limited: bool,
) -> Option<TransientCause> {
    if status != DoneStatus::Errored || stopped_or_limited {
        return None;
    }
    parts
        .iter()
        .rev()
        .find_map(|part| match part {
            MessagePart::Error { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .and_then(transient_cause)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(message: &str) -> MessagePart {
        MessagePart::Error {
            id: "e".into(),
            message: message.into(),
        }
    }

    #[test]
    fn only_a_failed_turns_last_error_counts() {
        let overloaded = error("Claude is overloaded right now — try again shortly.");
        assert_eq!(
            turn_failure_cause(DoneStatus::Errored, &[overloaded.clone()], false),
            Some(TransientCause::Overloaded)
        );
        // Stopped by the person, or by a limit: not a retry's business.
        assert_eq!(
            turn_failure_cause(DoneStatus::Errored, &[overloaded.clone()], true),
            None
        );
        // A turn that finished, with a retry notice on the way.
        assert_eq!(
            turn_failure_cause(DoneStatus::Completed, &[overloaded.clone()], false),
            None
        );
        // The CLI's "still retrying" notice, then a crash: the crash decides.
        assert_eq!(
            turn_failure_cause(
                DoneStatus::Errored,
                &[
                    overloaded,
                    error("Claude exited unexpectedly (exit code 137): ")
                ],
                false
            ),
            None
        );
        assert_eq!(
            turn_failure_cause(DoneStatus::Errored, &[error(START_TIMEOUT_MESSAGE)], false),
            None,
            "a turn that never started is not retried"
        );
    }

    #[test]
    fn a_turn_starts_with_anything_from_the_model() {
        assert!(!starts_turn(&AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "m".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "s".into(),
            assistant_message_id: "a".into(),
        }));
        assert!(!starts_turn(&AgentEvent::ContextUsage {
            tokens: Some(1),
            window: None
        }));
        assert!(starts_turn(&AgentEvent::ReasoningDelta {
            text: String::new()
        }));
        assert!(starts_turn(&AgentEvent::TextDelta { text: "a".into() }));
        assert!(starts_turn(&AgentEvent::Done {
            status: DoneStatus::Errored,
            result: None,
            error: None,
            session_id: None,
        }));
    }

    #[tokio::test(start_paused = true)]
    async fn the_watch_disarms_on_the_first_sign_of_work_and_rearms_for_a_new_turn() {
        let mut watch = StartWatch::new(false);
        assert!(watch.deadline().is_some(), "a dispatched turn is watched");
        watch.saw(&AgentEvent::ContextUsage {
            tokens: None,
            window: None,
        });
        assert!(watch.deadline().is_some());
        watch.saw(&AgentEvent::ReasoningDelta {
            text: String::new(),
        });
        assert!(
            watch.deadline().is_none(),
            "a quiet turn that started is left alone"
        );
        watch.arm();
        assert!(watch.deadline().is_some());
        assert!(StartWatch::new(true).deadline().is_none(), "an idle start");
    }
}
