//! Retrying a turn that failed on the provider's side for a moment
//! (IM20, turn reliability): the provider was overloaded, had a server error,
//! or the connection dropped. The host waits about 10 s, 30 s and 90 s before
//! up to three retries of the same turn, one pending retry per session.
//!
//! The switch is account-wide, in the synced registry's `preferences` row
//! [`TURN_RETRY_PREFERENCES_ID`]. The retry itself belongs to the device
//! hosting the session, and travels on the session's row as
//! [`crate::NativeTurnOutcome::retry`].
//!
//! What counts as transient is read from the error text the harnesses write,
//! after the CLIs' own retries gave up: Claude Code and Codex both retry a
//! failed API call several times inside the turn, and only their last error
//! reaches the engine (their retry notices are progress, not an outcome).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::run_errors::{is_crash_report, provider_problem};

/// The `preferences` row with the account-wide switch.
pub const TURN_RETRY_PREFERENCES_ID: &str = "turnRetry";
/// Automatic retries of one turn before the failure stands.
pub const MAX_RETRIES: u32 = 3;
/// The wait before each retry, in seconds: the first, second and third.
pub const RETRY_DELAYS_SECS: [i64; MAX_RETRIES as usize] = [10, 30, 90];

/// The wait before retry number `attempt` (1-based).
pub fn retry_delay(attempt: u32) -> chrono::Duration {
    let ix = (attempt.max(1) as usize - 1).min(RETRY_DELAYS_SECS.len() - 1);
    chrono::Duration::seconds(RETRY_DELAYS_SECS[ix])
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TurnRetryPreferences {
    /// "Retry turns that fail on provider errors". On by default.
    pub on: bool,
}

impl Default for TurnRetryPreferences {
    fn default() -> Self {
        Self { on: true }
    }
}

/// Why a turn failed in a way worth trying again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransientCause {
    /// The provider said it is overloaded (529, 503).
    Overloaded,
    /// The provider answered with a server error (5xx).
    ServerError,
    /// The connection to the provider failed or dropped mid-reply.
    Connection,
}

impl TransientCause {
    /// The cause as a sentence fragment: "The provider is overloaded".
    pub fn describe(self) -> &'static str {
        match self {
            Self::Overloaded => "The provider is overloaded",
            Self::ServerError => "The provider had a server error",
            Self::Connection => "The connection to the provider dropped",
        }
    }
}

const OVERLOADED: &[&str] = &[
    "overloaded",
    // Codex's wording for a 5xx after its own retries (0.169.0).
    "high demand",
    "529",
    "service unavailable",
    "status 503",
    "(503)",
    "503 ",
];

const SERVER_ERROR: &[&str] = &[
    "server error",
    "internal error",
    "bad gateway",
    "gateway timeout",
    "repeated api errors",
    "api error: 50",
    "status 50",
    "status: 50",
    "status code 50",
    "http 50",
    "(500)",
    "(502)",
    "(504)",
    "500 internal",
];

const CONNECTION: &[&str] = &[
    "connection dropped",
    "connection error",
    "connection reset",
    "connection closed",
    "connection refused",
    "connection was closed",
    "connection terminated",
    "stream disconnected",
    "stream closed before",
    "error sending request",
    "error decoding response body",
    "network error",
    "socket hang up",
    "econnreset",
    "econnrefused",
    "etimedout",
    "fetch failed",
    "request timed out",
    "operation timed out",
    "unexpected eof",
    "incomplete message",
];

/// Words that mean the person or their request caused it, whatever else the
/// text says: retrying sends the same thing into the same refusal.
const NOT_TRANSIENT: &[&str] = &[
    "prompt is too long",
    "context window",
    "invalid request",
    "invalid_request",
    "isn't available",
    "not available",
    "not found",
    "refus",
    "content policy",
    "safety",
    "billing",
    "out of credits",
    "cloud credits",
    "cloud provider",
    "permission",
];

/// What made `message`, a failed turn's last error, transient, if anything.
/// Sign-in problems and usage limits never are (Q8 owns limits), nor is a
/// harness process that crashed: its stderr tail can say anything, and the
/// crash may be the work's own doing.
pub fn transient_cause(message: &str) -> Option<TransientCause> {
    if provider_problem(message).is_some() || is_crash_report(message) {
        return None;
    }
    let text = message.to_ascii_lowercase();
    if NOT_TRANSIENT.iter().any(|needle| text.contains(needle)) {
        return None;
    }
    let any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    if any(OVERLOADED) {
        Some(TransientCause::Overloaded)
    } else if any(SERVER_ERROR) {
        Some(TransientCause::ServerError)
    } else if any(CONNECTION) {
        Some(TransientCause::Connection)
    } else {
        None
    }
}

/// Where a failed turn's retry stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnRetryState {
    /// The host sends the turn again at `due_at`.
    Waiting,
    /// The retry is on its way; its run doesn't exist yet.
    Retrying,
    /// The retries ran out, each failing the same way. The failure stands.
    GaveUp,
}

impl TurnRetryState {
    /// Whether the turn may still finish on its own: whoever reads the
    /// failure (a goal, auto-fix CI) waits for the retry instead.
    pub fn pending(self) -> bool {
        matches!(self, Self::Waiting | Self::Retrying)
    }
}

/// A turn that failed on a transient provider error, and what comes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRetry {
    pub state: TurnRetryState,
    /// The retry waiting or under way, from 1 to [`MAX_RETRIES`]; after
    /// giving up, the retries made.
    pub attempt: u32,
    /// When a waiting retry goes out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<Utc>>,
    pub cause: TransientCause,
}

/// The `TurnRetry` RPC's verbs, both only meaningful on the session's host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnRetryAction {
    /// Drop the retry (or, after giving up, the row): the failure stands.
    Cancel,
    /// Send the turn again now. After giving up, a fresh round of retries.
    RetryNow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_errors_the_harnesses_write_after_their_own_retries() {
        for (text, cause) in [
            (
                "Claude is overloaded right now — try again shortly.",
                TransientCause::Overloaded,
            ),
            (
                "Claude is overloaded right now — try again shortly. API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}",
                TransientCause::Overloaded,
            ),
            (
                "Claude had a server error — try again.",
                TransientCause::ServerError,
            ),
            (
                "We’re currently experiencing high demand, which may cause temporary errors.",
                TransientCause::Overloaded,
            ),
            (
                "unexpected status 529 <unknown status code>: Overloaded, url: http://127.0.0.1:8765/v1/responses",
                TransientCause::Overloaded,
            ),
            (
                "Claude gave up after repeated API errors.",
                TransientCause::ServerError,
            ),
            (
                "API Error: 500 {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"Internal server error\"}}",
                TransientCause::ServerError,
            ),
            ("API Error: Connection error.", TransientCause::Connection),
            (
                "Claude's API connection dropped — try again.",
                TransientCause::Connection,
            ),
            ("API Error: Request timed out.", TransientCause::Connection),
            (
                "stream disconnected before completion: error decoding response body",
                TransientCause::Connection,
            ),
            (
                "unexpected status 503 Service Unavailable: upstream connect error",
                TransientCause::Overloaded,
            ),
            (
                "exceeded retry limit, last status: 500 Internal Server Error",
                TransientCause::ServerError,
            ),
        ] {
            assert_eq!(transient_cause(text), Some(cause), "{text}");
        }
    }

    #[test]
    fn sign_in_limits_crashes_and_the_persons_own_requests_are_not_transient() {
        for text in [
            "Not logged in · Please run /login",
            "Claude usage limit reached — try again after the limit resets.",
            "Claude rate limit reached — try again after it resets. 429",
            "Codex usage limit reached — it resets in 2m.",
            "Claude exited unexpectedly (exit code 1): Error: overloaded handler",
            "The conversation no longer fits the model's context window. Run /compact or start a new chat.",
            "The request was rejected as invalid.",
            "The selected model isn't available.",
            "Claude stopped: an image in the conversation could not be processed.",
            "The run hit the maximum number of turns.",
            "harness stream ended without Done",
            "Billing error — check your Claude plan or payment method.",
            "You're out of Cloud credits. Add credits to keep going.",
            "Use at most 500 words",
        ] {
            assert_eq!(transient_cause(text), None, "{text}");
        }
    }

    #[test]
    fn the_delays_grow_and_stop_at_the_last() {
        assert_eq!(retry_delay(1), chrono::Duration::seconds(10));
        assert_eq!(retry_delay(2), chrono::Duration::seconds(30));
        assert_eq!(retry_delay(3), chrono::Duration::seconds(90));
        assert_eq!(retry_delay(9), chrono::Duration::seconds(90));
        assert_eq!(retry_delay(0), chrono::Duration::seconds(10));
    }

    #[test]
    fn a_session_waiting_to_retry_does_not_read_as_failed() {
        let mut session = crate::Session {
            chat_id: "c".into(),
            device_id: "d".into(),
            status: crate::SessionStatus::Errored,
            started_at: None,
            updated_at: Utc::now(),
            last_turn_outcome: Some(crate::NativeTurnOutcome {
                status: crate::DoneStatus::Errored,
                finished_at: Utc::now(),
                limit: None,
                retry: Some(TurnRetry {
                    state: TurnRetryState::Waiting,
                    attempt: 1,
                    due_at: Some(Utc::now()),
                    cause: TransientCause::Overloaded,
                }),
            }),
            terminal_activity: None,
            last_completed_turn: None,
            running_subagents: 0,
            open_dialogs: Vec::new(),
        };
        assert!(session.retry_pending());
        assert_eq!(session.activity_status(), crate::SessionStatus::Idle);
        if let Some(outcome) = session.last_turn_outcome.as_mut() {
            outcome.retry = outcome.retry.map(|retry| TurnRetry {
                state: TurnRetryState::GaveUp,
                ..retry
            });
        }
        assert!(!session.retry_pending());
        assert_eq!(session.activity_status(), crate::SessionStatus::Errored);
    }

    #[test]
    fn only_a_waiting_or_running_retry_is_pending() {
        assert!(TurnRetryState::Waiting.pending());
        assert!(TurnRetryState::Retrying.pending());
        assert!(!TurnRetryState::GaveUp.pending());
    }
}
