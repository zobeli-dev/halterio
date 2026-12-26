//! IM1: ask before a send resumes a large Claude session whose prompt cache
//! has gone cold (docs/IMPROVEMENTS.md, "IM1").
//!
//! A Claude Code session that sat idle longer than its prompt cache lives
//! makes Claude read its whole context again, uncached, on the next message.
//! On a large session that one message uses far more of the plan than a
//! normal one. Before a send like that, the desktop composer asks: continue
//! with the full context, compact first, start a new session from a summary,
//! or cancel (`crate::composer::idle_resume` wires the card and the choices).
//!
//! This half is pure: the thresholds, who may be asked, the measured facts
//! the card states, and how a compaction turned out. Nothing here guesses a
//! cost: the card says what was measured (the context size, how long the
//! session was idle) and what follows from it.

use std::time::Duration;

use gpui::{App, IntoElement, ParentElement, Styled, div, prelude::*, px};
use halterio_doc::{MessageRole, MessageStatus, SessionMessageEntry};
use halterio_proto::HarnessId;

use crate::theme::Theme;

/// The context size, in tokens, from which a cold resume asks first: the
/// session's `meta.contextUsage` (docs/context-usage.md), cache included.
pub const CONTEXT_TOKENS_TO_ASK: u64 = 100_000;

/// How long Claude Code's prompt cache lives for Halterio's sessions.
///
/// Halterio requests no lifetime of its own: `crates/harness/src/claude/`
/// sets neither `FORCE_PROMPT_CACHING_5M` nor `ENABLE_PROMPT_CACHING_1H`, so
/// the CLI picks. Signed in with a Claude plan it writes the one-hour cache:
/// on 2026-11-14 every cache write of 2,040 model calls from Halterio runs
/// on the development Mac (`"entrypoint":"halterio"` transcripts) was
/// `ephemeral_1h_input_tokens`, none `ephemeral_5m`. An Anthropic API key
/// gets five minutes by default; this takes the plan's hour, so such a
/// session is asked about later than its cache expires, never earlier.
pub const CLAUDE_PROMPT_CACHE_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// The prompt cache lifetime of `harness`'s sessions, for the harnesses this
/// asks about. Another harness joins by returning its own lifetime here.
pub fn prompt_cache_lifetime(harness: HarnessId) -> Option<Duration> {
    match harness {
        HarnessId::ClaudeCode => Some(CLAUDE_PROMPT_CACHE_LIFETIME),
        _ => None,
    }
}

/// Who is sending. Only a person at the desktop composer can answer the
/// question; everything else goes through unasked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    /// A message the user sends by hand from the desktop composer.
    DesktopComposer,
    /// A message queued during a response, sent when the turn ends.
    Queued,
    /// An automation run.
    Automation,
    /// An agent's message (`message_chat`, a parent wake).
    Agent,
    /// The engine itself (usage-limit resume).
    Engine,
    /// The phone apps and the web app.
    OtherDevice,
}

/// What is known about a send when it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeFacts {
    pub sender: Sender,
    /// Settings → General → "Ask before resuming a large idle session".
    pub setting_on: bool,
    /// The harness the session ran on so far.
    pub session_harness: Option<HarnessId>,
    /// The harness this send runs on (the picker may switch it).
    pub send_harness: Option<HarnessId>,
    /// The session's measured context, in tokens.
    pub context_tokens: Option<u64>,
    /// When the model last worked in the session, epoch millis.
    pub last_activity_ms: Option<i64>,
    pub now_ms: i64,
    /// The message is a native command (`/compact`, `/clear`): the provider
    /// routes it itself, and the user already chose what it does.
    pub native_command: bool,
    /// The host starts this session over in a fresh provider session on its
    /// own before it gets this large: a Hive lead whose host advertises
    /// `hive-fresh-session-v1` (the engine's `hive_fresh`).
    pub host_starts_fresh: bool,
}

/// Why a send asks first: the measured facts the card states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub context_tokens: u64,
    pub idle: Duration,
}

/// Whether this send asks first, and with which facts.
pub fn should_ask(facts: &ResumeFacts) -> Option<Ask> {
    if facts.sender != Sender::DesktopComposer
        || !facts.setting_on
        || facts.native_command
        || facts.host_starts_fresh
    {
        return None;
    }
    let harness = facts.session_harness?;
    // A switch to another provider doesn't resume this one's session.
    if facts.send_harness.is_some_and(|next| next != harness) {
        return None;
    }
    let lifetime = prompt_cache_lifetime(harness)?;
    let context_tokens = facts
        .context_tokens
        .filter(|tokens| *tokens >= CONTEXT_TOKENS_TO_ASK)?;
    let idle_ms = facts.now_ms.checked_sub(facts.last_activity_ms?)?;
    let idle = Duration::from_millis(u64::try_from(idle_ms).ok()?);
    (idle > lifetime).then_some(Ask {
        context_tokens,
        idle,
    })
}

/// When the model last worked in `entries`: the end of the latest assistant
/// turn (its start plus its measured length), epoch millis.
pub fn last_model_activity_ms(entries: &[SessionMessageEntry]) -> Option<i64> {
    entries
        .iter()
        .filter(|entry| entry.role == MessageRole::Assistant)
        .map(|entry| {
            entry
                .created_at
                .saturating_add(entry.duration_ms.unwrap_or(0).max(0))
        })
        .max()
}

/// The newest user message: where a new session from a summary is cut.
pub fn last_user_message(entries: &[SessionMessageEntry]) -> Option<&str> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::User)
        .map(|entry| entry.id.as_str())
}

/// The four ways on, as the card offers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    ContinueFullContext,
    CompactThenSend,
    NewSessionFromSummary,
    Cancel,
}

impl Choice {
    pub fn label(self) -> &'static str {
        match self {
            Self::ContinueFullContext => "Send anyway",
            Self::CompactThenSend => "Compact & send",
            Self::NewSessionFromSummary => "New session from a summary",
            Self::Cancel => "Cancel",
        }
    }

    /// The key that picks it while the card asks: Enter compacts, the
    /// send chord keeps the full context.
    pub fn key_hint(self, mac: bool) -> Option<&'static str> {
        match (self, mac) {
            (Self::CompactThenSend, true) => Some("\u{21b5}"),
            (Self::CompactThenSend, false) => Some("Enter"),
            (Self::ContinueFullContext, true) => Some("\u{2318}\u{21b5}"),
            (Self::ContinueFullContext, false) => Some("Ctrl+Enter"),
            (Self::NewSessionFromSummary | Self::Cancel, _) => None,
        }
    }

    pub fn selector(self) -> &'static str {
        match self {
            Self::ContinueFullContext => "idle-resume-continue",
            Self::CompactThenSend => "idle-resume-compact",
            Self::NewSessionFromSummary => "idle-resume-summary",
            Self::Cancel => "idle-resume-cancel",
        }
    }

    /// Whether the draft leaves the composer now.
    pub fn sends(self) -> bool {
        !matches!(self, Self::Cancel)
    }
}

/// What the user's choice does, beyond the choice itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub choice: Choice,
    /// "Don't ask again" was ticked: the setting turns off.
    pub turn_setting_off: bool,
}

/// The ticked box applies with whichever way the user takes, Cancel too:
/// either way they said not to be asked again.
pub fn outcome(choice: Choice, dont_ask_again: bool) -> Outcome {
    Outcome {
        choice,
        turn_setting_off: dont_ask_again,
    }
}

/// `count` grouped by thousands: 182400 → "182,400".
fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, ch) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// How long, in the largest whole unit: "45 minutes", "3 hours", "2 days".
/// Rounded down, so it never says more than was measured.
pub fn idle_for(idle: Duration) -> String {
    let minutes = idle.as_secs() / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    if days > 0 {
        plural(days, "day", "days")
    } else if hours > 0 {
        plural(hours, "hour", "hours")
    } else {
        plural(minutes, "minute", "minutes")
    }
}

/// `count` in the card's short form, rounded down so it never says more than
/// was measured: 182400 → "182k", 1234567 → "1.2M", 999 → "999".
pub fn short_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        let tenths = count / 100_000;
        if tenths.is_multiple_of(10) {
            format!("{}M", tenths / 10)
        } else {
            format!("{}.{}M", tenths / 10, tenths % 10)
        }
    } else if count >= 1_000 {
        format!("{}k", count / 1_000)
    } else {
        count.to_string()
    }
}

/// The card's one line: how long it sat and how big it is.
pub fn headline(ask: Ask) -> String {
    format!(
        "Idle {} \u{00b7} {} tokens",
        idle_for(ask.idle),
        short_tokens(ask.context_tokens)
    )
}

/// Why the card asks, on hover: what was measured and what follows from it.
pub fn detail(ask: Ask) -> String {
    format!(
        "This session\u{2019}s context is {} tokens. To answer, Claude has to read all of it \
         again, which uses much more of your plan than a normal message. Compacting first \
         makes it smaller.",
        grouped(ask.context_tokens)
    )
}

/// While compaction runs.
pub const COMPACTING: &str = "Compacting this session\u{2026}";
pub const COMPACTING_DETAIL: &str = "Your message sends when it\u{2019}s done.";
/// While the new session is made.
pub const STARTING_SUMMARY: &str = "Starting a new session from a summary\u{2026}";
pub const STARTING_SUMMARY_DETAIL: &str = "Your message goes to the new session.";
/// Compaction ended without making the context smaller.
pub const COMPACT_FAILED: &str =
    "Couldn\u{2019}t compact this session. Your message is still in the composer.";
/// Compaction took longer than [`COMPACT_DEADLINE`].
pub const COMPACT_TIMED_OUT: &str =
    "Compaction is taking too long. Your message is still in the composer.";

/// Longest a held message waits for compaction.
pub const COMPACT_DEADLINE: Duration = Duration::from_secs(10 * 60);
/// A context measurement may land just after the turn ends: how long a
/// compaction that looks failed is given before it's called so.
pub const LATE_MEASUREMENT_GRACE: Duration = Duration::from_secs(3);
/// Longest the new session may take to appear before its send gives up.
pub const NEW_SESSION_DEADLINE: Duration = Duration::from_secs(60);

/// Where a compaction the card started stands, read from the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactProgress {
    /// Not started, or still running.
    Running,
    /// Over, and the context is smaller than before.
    Compacted,
    /// Over, and the context is not smaller.
    Failed,
}

/// `compact_message` is the `/compact` message the card sent; `seen_running`
/// is whether the session has been seen working since. Over means: the
/// message is in the transcript, the session isn't working, nothing after
/// it streams, and it either was seen working or has an answer.
pub fn compact_progress(
    entries: &[SessionMessageEntry],
    compact_message: &str,
    run_live: bool,
    seen_running: bool,
    tokens_before: u64,
    tokens_now: Option<u64>,
) -> CompactProgress {
    let Some(at) = entries.iter().position(|entry| entry.id == compact_message) else {
        return CompactProgress::Running;
    };
    let after = &entries[at + 1..];
    let answered = after
        .iter()
        .any(|entry| entry.role == MessageRole::Assistant);
    let streaming = after
        .iter()
        .any(|entry| entry.status == Some(MessageStatus::Streaming));
    if run_live || streaming || !(seen_running || answered) {
        return CompactProgress::Running;
    }
    if tokens_now.is_some_and(|now| now < tokens_before) {
        CompactProgress::Compacted
    } else {
        CompactProgress::Failed
    }
}

/// Settings → General's row: "Ask before resuming a large idle session".
pub fn settings_row(theme: &Theme, cx: &App) -> gpui::AnyElement {
    use crate::settings::widgets;
    let on = crate::settings::ask_before_idle_resume(cx);
    widgets::card_row(theme, false)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(
                    theme,
                    "Ask before resuming a large idle session",
                ))
                .child(widgets::meta_line(
                    theme,
                    vec![
                        div()
                            .child(
                                "Before a message to a large Claude session that sat idle past \
                                 its cache, offer to compact it or start a new session.",
                            )
                            .into_any_element(),
                    ],
                )),
        )
        .child(
            widgets::toggle_switch(theme, on, "ask-before-idle-resume")
                .id("ask-before-idle-resume-toggle")
                .debug_selector(|| "ask-before-idle-resume-toggle".into())
                .tab_index(0)
                .role(gpui::Role::Switch)
                .aria_label("Ask before resuming a large idle session")
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focus_visible({
                    let accent = theme.accent;
                    move |s| s.border_2().border_color(accent)
                })
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |s| {
                        s.ask_before_idle_resume = !on;
                    });
                    cx.refresh_windows();
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_doc::MessagePart;

    #[test]
    fn enter_compacts_and_the_send_chord_keeps_the_full_context() {
        assert_eq!(Choice::CompactThenSend.key_hint(true), Some("\u{21b5}"));
        assert_eq!(
            Choice::ContinueFullContext.key_hint(true),
            Some("\u{2318}\u{21b5}")
        );
        assert_eq!(Choice::CompactThenSend.key_hint(false), Some("Enter"));
        assert_eq!(
            Choice::ContinueFullContext.key_hint(false),
            Some("Ctrl+Enter")
        );
        assert_eq!(Choice::NewSessionFromSummary.key_hint(true), None);
        assert_eq!(Choice::Cancel.key_hint(true), None);
    }

    const HOUR_MS: i64 = 60 * 60 * 1000;
    const NOW: i64 = 1_800_000_000_000;

    fn facts() -> ResumeFacts {
        ResumeFacts {
            sender: Sender::DesktopComposer,
            setting_on: true,
            session_harness: Some(HarnessId::ClaudeCode),
            send_harness: Some(HarnessId::ClaudeCode),
            context_tokens: Some(182_400),
            last_activity_ms: Some(NOW - 3 * HOUR_MS),
            now_ms: NOW,
            native_command: false,
            host_starts_fresh: false,
        }
    }

    fn entry(id: &str, role: MessageRole, at: i64, duration: Option<i64>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: "t".into(),
                text: id.into(),
            }],
            created_at: at,
            device_id: "d".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: duration,
        }
    }

    #[test]
    fn a_large_claude_session_idle_past_its_cache_asks() {
        assert_eq!(
            should_ask(&facts()),
            Some(Ask {
                context_tokens: 182_400,
                idle: Duration::from_millis(3 * HOUR_MS as u64),
            })
        );
    }

    #[test]
    fn both_thresholds_must_hold() {
        // Exactly at the context threshold asks; below it doesn't.
        let at = ResumeFacts {
            context_tokens: Some(CONTEXT_TOKENS_TO_ASK),
            ..facts()
        };
        assert!(should_ask(&at).is_some());
        let small = ResumeFacts {
            context_tokens: Some(CONTEXT_TOKENS_TO_ASK - 1),
            ..facts()
        };
        assert_eq!(should_ask(&small), None);
        // Unmeasured context never asks.
        let unmeasured = ResumeFacts {
            context_tokens: None,
            ..facts()
        };
        assert_eq!(should_ask(&unmeasured), None);
        // Inside the cache lifetime (and exactly at it) the cache is warm.
        let lifetime_ms = CLAUDE_PROMPT_CACHE_LIFETIME.as_millis() as i64;
        for idle in [0, 5 * 60 * 1000, lifetime_ms] {
            let warm = ResumeFacts {
                last_activity_ms: Some(NOW - idle),
                ..facts()
            };
            assert_eq!(should_ask(&warm), None, "idle {idle} ms");
        }
        let cold = ResumeFacts {
            last_activity_ms: Some(NOW - lifetime_ms - 1000),
            ..facts()
        };
        assert!(should_ask(&cold).is_some());
        // No activity known, or a clock that runs backwards: no question.
        for last in [None, Some(NOW + HOUR_MS)] {
            let unknown = ResumeFacts {
                last_activity_ms: last,
                ..facts()
            };
            assert_eq!(should_ask(&unknown), None);
        }
    }

    #[test]
    fn the_lifetime_is_what_claude_sessions_get_not_five_minutes() {
        assert_eq!(
            prompt_cache_lifetime(HarnessId::ClaudeCode),
            Some(Duration::from_secs(3600))
        );
        let ten_minutes = ResumeFacts {
            last_activity_ms: Some(NOW - 10 * 60 * 1000),
            ..facts()
        };
        assert_eq!(should_ask(&ten_minutes), None);
    }

    #[test]
    fn only_claude_code_asks_and_only_when_it_resumes_its_own_session() {
        for harness in [
            HarnessId::Codex,
            HarnessId::Cursor,
            HarnessId::Opencode,
            HarnessId::Pi,
            HarnessId::Mock,
        ] {
            assert_eq!(prompt_cache_lifetime(harness), None);
            let other = ResumeFacts {
                session_harness: Some(harness),
                send_harness: Some(harness),
                ..facts()
            };
            assert_eq!(should_ask(&other), None, "{harness:?}");
        }
        // A switch to Codex starts Codex's own session: nothing resumes.
        let switched = ResumeFacts {
            send_harness: Some(HarnessId::Codex),
            ..facts()
        };
        assert_eq!(should_ask(&switched), None);
        // The picker not resolved yet: the session's harness decides.
        let unresolved = ResumeFacts {
            send_harness: None,
            ..facts()
        };
        assert!(should_ask(&unresolved).is_some());
        let unknown = ResumeFacts {
            session_harness: None,
            ..facts()
        };
        assert_eq!(should_ask(&unknown), None);
    }

    #[test]
    fn only_a_message_typed_at_the_desktop_composer_asks() {
        for sender in [
            Sender::Queued,
            Sender::Automation,
            Sender::Agent,
            Sender::Engine,
            Sender::OtherDevice,
        ] {
            let facts = ResumeFacts { sender, ..facts() };
            assert_eq!(should_ask(&facts), None, "{sender:?}");
        }
    }

    #[test]
    fn the_setting_turns_it_off_and_native_commands_never_ask() {
        let off = ResumeFacts {
            setting_on: false,
            ..facts()
        };
        assert_eq!(should_ask(&off), None);
        let command = ResumeFacts {
            native_command: true,
            ..facts()
        };
        assert_eq!(should_ask(&command), None);
    }

    #[test]
    fn last_activity_is_the_end_of_the_latest_assistant_turn() {
        let entries = [
            entry("u1", MessageRole::User, 1_000, None),
            entry("a1", MessageRole::Assistant, 2_000, Some(500)),
            entry("u2", MessageRole::User, 9_000, None),
            entry("a2", MessageRole::Assistant, 3_000, Some(4_000)),
            entry("s", MessageRole::System, 20_000, None),
        ];
        assert_eq!(last_model_activity_ms(&entries), Some(7_000));
        assert_eq!(last_user_message(&entries), Some("u2"));
        assert_eq!(last_model_activity_ms(&entries[..1]), None);
        // A negative stamp from a peer is no length.
        let odd = [entry("a", MessageRole::Assistant, 5_000, Some(-9))];
        assert_eq!(last_model_activity_ms(&odd), Some(5_000));
    }

    #[test]
    fn the_card_states_what_was_measured() {
        let ask = Ask {
            context_tokens: 182_400,
            idle: Duration::from_secs(3 * 3600 + 40 * 60),
        };
        assert_eq!(headline(ask), "Idle 3 hours \u{00b7} 182k tokens");
        let detail = detail(ask);
        assert!(
            detail.starts_with("This session\u{2019}s context is 182,400 tokens."),
            "{detail}"
        );
        assert!(detail.contains("read all of it again"));
        assert!(detail.contains("much more of your plan than a normal message"));
        // No invented numbers: the only digits are the measured context.
        let digits: String = detail.chars().filter(char::is_ascii_digit).collect();
        assert_eq!(digits, "182400");
        assert!(!detail.contains('%') && !detail.contains('$'));
    }

    #[test]
    fn idle_time_reads_in_its_largest_whole_unit() {
        assert_eq!(idle_for(Duration::from_secs(61 * 60)), "1 hour");
        assert_eq!(idle_for(Duration::from_secs(2 * 3600 + 59 * 60)), "2 hours");
        assert_eq!(idle_for(Duration::from_secs(25 * 3600)), "1 day");
        assert_eq!(idle_for(Duration::from_secs(5 * 86_400)), "5 days");
        assert_eq!(idle_for(Duration::from_secs(45 * 60)), "45 minutes");
        assert_eq!(idle_for(Duration::from_secs(60)), "1 minute");
        assert_eq!(grouped(100_000), "100,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(999), "999");
    }

    #[test]
    fn token_counts_shorten_without_rounding_up() {
        assert_eq!(short_tokens(100_000), "100k");
        assert_eq!(short_tokens(182_999), "182k");
        assert_eq!(short_tokens(999_999), "999k");
        assert_eq!(short_tokens(1_000_000), "1M");
        assert_eq!(short_tokens(1_299_999), "1.2M");
        assert_eq!(short_tokens(999), "999");
    }

    #[test]
    fn each_choice_says_what_it_does_and_dont_ask_again_rides_any_of_them() {
        assert_eq!(Choice::ContinueFullContext.label(), "Send anyway");
        assert_eq!(Choice::CompactThenSend.label(), "Compact & send");
        assert_eq!(
            Choice::NewSessionFromSummary.label(),
            "New session from a summary"
        );
        assert!(!Choice::Cancel.sends());
        assert!(Choice::CompactThenSend.sends());
        for choice in [
            Choice::ContinueFullContext,
            Choice::CompactThenSend,
            Choice::NewSessionFromSummary,
            Choice::Cancel,
        ] {
            assert!(outcome(choice, true).turn_setting_off);
            assert!(!outcome(choice, false).turn_setting_off);
            assert_eq!(outcome(choice, false).choice, choice);
        }
    }

    #[test]
    fn a_compaction_is_over_when_its_turn_is_and_worked_when_the_context_shrank() {
        let mut entries = vec![
            entry("u1", MessageRole::User, 1, None),
            entry("a1", MessageRole::Assistant, 2, Some(1)),
        ];
        let progress = |entries: &[SessionMessageEntry], live, seen, now| {
            compact_progress(entries, "compact", live, seen, 180_000, now)
        };
        // Not in the transcript yet.
        assert_eq!(
            progress(&entries, false, true, Some(9_000)),
            CompactProgress::Running
        );
        entries.push(entry("compact", MessageRole::User, 3, None));
        // In, but the turn hasn't started: not over.
        assert_eq!(
            progress(&entries, false, false, Some(180_000)),
            CompactProgress::Running
        );
        assert_eq!(
            progress(&entries, true, true, Some(180_000)),
            CompactProgress::Running
        );
        // Over: smaller is done, the same or unmeasured failed.
        assert_eq!(
            progress(&entries, false, true, Some(9_000)),
            CompactProgress::Compacted
        );
        assert_eq!(
            progress(&entries, false, true, Some(180_000)),
            CompactProgress::Failed
        );
        assert_eq!(
            progress(&entries, false, true, None),
            CompactProgress::Failed
        );
        // An answer proves the turn ran even if no working state was seen.
        let mut streaming = entry("a2", MessageRole::Assistant, 4, None);
        streaming.status = Some(MessageStatus::Streaming);
        entries.push(streaming);
        assert_eq!(
            progress(&entries, false, false, Some(9_000)),
            CompactProgress::Running
        );
        entries.last_mut().unwrap().status = Some(MessageStatus::Complete);
        assert_eq!(
            progress(&entries, false, false, Some(9_000)),
            CompactProgress::Compacted
        );
    }

    #[test]
    fn a_lead_whose_host_starts_fresh_is_never_asked() {
        assert!(should_ask(&facts()).is_some());
        let lead = ResumeFacts {
            host_starts_fresh: true,
            ..facts()
        };
        assert_eq!(should_ask(&lead), None);
    }
}
