//! Auto-fix CI on a session's own pull request (docs/IMPROVEMENTS.md, IM4).
//!
//! A switch on a pull request attached to a session. While it is on and the
//! pull request's checks have all finished with at least one failure, on a
//! head commit it hasn't asked about yet, the host asks that same session to
//! fix them: read the failing logs, fix the cause, commit and push to the pull
//! request's branch. It never merges.
//!
//! The switches are account-wide, in the synced registry's `preferences`
//! rows, as for settling: `autoFixCi` holds the default for new pull requests,
//! and `autoFixCi:<chatId>:<owner>/<name>/<number>` one pull request's own
//! answer (`on`, `since`) next to what the host has done about it (`run`).
//! One row per link because field names can't carry an id.
//!
//! [`next`] is the whole state machine; the host feeds it what the session
//! and the latest read of the checks say, and saves what it returns.

use serde::{Deserialize, Serialize};

use crate::ChangeRequestCheck;
use crate::change_request_assessment::{ChangeRequestCi, CiState, check_failed, check_status};
use crate::session_pull_requests::{SessionPullRequest, pull_request_ref};

/// The `preferences` row with the default for new pull requests.
pub const AUTO_FIX_CI_PREFERENCES_ID: &str = "autoFixCi";
/// Prefix of the per-pull-request `preferences` rows.
pub const AUTO_FIX_CI_PREFIX: &str = "autoFixCi:";
/// Fix requests per pull request before it pauses. Passing checks, or the
/// person switching it off and on, start the count again.
pub const MAX_ATTEMPTS: u32 = 3;
/// A request the session shows no turn for after this long, while idle, may
/// never have reached it.
pub const START_GRACE_MS: i64 = 10 * 60 * 1000;
/// Failed checks a request names; the rest are counted.
const LISTED_CHECKS: usize = 10;

/// The account's default and every pull request's own answer and progress.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AutoFixCiPreferences {
    /// "Fix failing checks" for pull requests linked from now on. Off by
    /// default.
    pub on: bool,
    /// When the default was last switched on: pull requests linked before
    /// keep their own answer, which is off unless someone gave one.
    pub on_since_ms: i64,
    /// Pull requests with their own answer or some progress.
    pub links: Vec<PullRequestAutoFix>,
}

/// One pull request of one session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestAutoFix {
    pub session_id: String,
    pub url: String,
    /// Its own switch, whatever the default is. `None` follows the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// When its switch was last turned on (or resumed). A run started under
    /// an older one is over.
    pub since_ms: i64,
    /// What the host has done, written by the device hosting the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<AutoFixRun>,
}

/// The host's progress on one pull request. It survives an engine restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoFixRun {
    /// The switch's `since` this run belongs to.
    pub generation: i64,
    /// Fix requests sent since the count last started.
    pub attempts: u32,
    /// The head commit the last request was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_head: Option<String>,
    pub phase: AutoFixPhase,
}

impl AutoFixRun {
    pub fn fresh(generation: i64) -> Self {
        Self {
            generation,
            attempts: 0,
            asked_head: None,
            phase: AutoFixPhase::Watching,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AutoFixPhase {
    /// Nothing asked and unanswered.
    Watching,
    /// The checks on `head` failed; the session is busy, so the request waits.
    Waiting { head: String },
    /// Saved just before the request goes out. Found later, the host can't
    /// tell whether it went, so it pauses rather than ask twice.
    Sending { head: String, at_ms: i64 },
    /// Asked about `head`; waiting for the turn to end and the checks to run.
    Fixing { head: String, sent_at_ms: i64 },
    /// Needs the person: one click resumes.
    Paused { reason: PauseReason, at_ms: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PauseReason {
    /// [`MAX_ATTEMPTS`] requests and the checks still fail.
    OutOfAttempts,
    /// The turn ended and the checks failed on the commit it was asked about:
    /// the agent didn't push.
    NoPush,
    /// The fix turn failed or was stopped.
    TurnFailed,
    /// It can't tell whether the request was sent (the engine stopped
    /// mid-send, or the session never started a turn for it).
    SendUnknown,
    /// The request couldn't be sent.
    SendFailed,
    #[serde(other)]
    Unknown,
}

impl PauseReason {
    /// Why it paused, for the session card.
    pub fn label(self) -> &'static str {
        match self {
            Self::OutOfAttempts => "Paused after 3 tries",
            Self::NoPush => "Paused: the agent didn’t push a fix",
            Self::TurnFailed => "Paused: the fix turn didn’t finish",
            Self::SendUnknown => "Paused: couldn’t tell whether the session got the request",
            Self::SendFailed => "Paused: couldn’t ask the session",
            Self::Unknown => "Paused",
        }
    }
}

/// What the session card shows for one pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoFixStatus {
    Off,
    /// On, nothing to do.
    Watching,
    /// The checks failed; waiting for the session to be free.
    Waiting,
    /// Asked; `attempt` of [`MAX_ATTEMPTS`].
    Fixing {
        attempt: u32,
    },
    Paused(PauseReason),
}

impl AutoFixCiPreferences {
    pub fn entry(&self, session_id: &str, url: &str) -> Option<&PullRequestAutoFix> {
        let key = row_key(url)?;
        self.links.iter().find(|entry| {
            entry.session_id == session_id && row_key(&entry.url) == Some(key.clone())
        })
    }

    /// The switch's generation when `link` has it on, `None` when off.
    pub fn generation(&self, link: &SessionPullRequest) -> Option<i64> {
        match self.entry(&link.session_id, &link.url) {
            Some(PullRequestAutoFix {
                on: Some(on),
                since_ms,
                ..
            }) => on.then_some(*since_ms),
            _ => (self.on && link.linked_at_ms >= self.on_since_ms).then_some(self.on_since_ms),
        }
    }

    pub fn is_on(&self, link: &SessionPullRequest) -> bool {
        self.generation(link).is_some()
    }

    /// The host's progress on `link` under its current switch.
    pub fn run(&self, link: &SessionPullRequest) -> Option<&AutoFixRun> {
        let generation = self.generation(link)?;
        self.entry(&link.session_id, &link.url)?
            .run
            .as_ref()
            .filter(|run| run.generation == generation)
    }

    pub fn status(&self, link: &SessionPullRequest) -> AutoFixStatus {
        if !self.is_on(link) {
            return AutoFixStatus::Off;
        }
        match self.run(link).map(|run| (run.attempts, &run.phase)) {
            None | Some((_, AutoFixPhase::Watching)) => AutoFixStatus::Watching,
            Some((_, AutoFixPhase::Waiting { .. })) => AutoFixStatus::Waiting,
            Some((attempts, AutoFixPhase::Sending { .. } | AutoFixPhase::Fixing { .. })) => {
                AutoFixStatus::Fixing {
                    attempt: attempts.max(1),
                }
            }
            Some((_, AutoFixPhase::Paused { reason, .. })) => AutoFixStatus::Paused(*reason),
        }
    }
}

/// The part of a row id after the session: `owner/name/number`, lowercased
/// like the link rows'.
pub fn row_key(url: &str) -> Option<String> {
    pull_request_ref(url).map(|parsed| parsed.row_key())
}

/// A check that failed, for the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedCheck {
    pub name: String,
    pub link: String,
}

/// What a read of the pull request's checks said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    /// None reported (yet: a commit just pushed has none for a moment).
    None,
    /// At least one hasn't finished.
    Running,
    /// All finished, none failed.
    Passed,
    /// All finished, at least one failed.
    Failed,
}

impl Checks {
    pub fn of(checks: &[ChangeRequestCheck]) -> Self {
        let finished = |check: &ChangeRequestCheck| {
            let status = check_status(check);
            check_failed(&status)
                || matches!(status.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED" | "STALE")
        };
        match ChangeRequestCi::from_checks(checks).state {
            CiState::NoChecks | CiState::Unknown => Self::None,
            CiState::Passed | CiState::Skipped => Self::Passed,
            CiState::Pending => Self::Running,
            CiState::Failed if checks.iter().all(finished) => Self::Failed,
            CiState::Failed => Self::Running,
        }
    }
}

pub fn failed_checks(checks: &[ChangeRequestCheck]) -> Vec<FailedCheck> {
    checks
        .iter()
        .filter(|check| check_failed(&check_status(check)))
        .map(|check| FailedCheck {
            name: [&check.name, &check.context]
                .into_iter()
                .find(|name| !name.trim().is_empty())
                .map_or_else(|| "Unnamed check".to_owned(), |name| name.trim().to_owned()),
            link: [&check.details_url, &check.target_url]
                .into_iter()
                .find(|link| !link.trim().is_empty())
                .map(|link| link.trim().to_owned())
                .unwrap_or_default(),
        })
        .collect()
}

/// One read of the pull request's head and checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub head: String,
    pub checks: Checks,
    pub read_at_ms: i64,
}

/// How a turn that ended went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnEnd {
    pub at_ms: i64,
    /// Completed, not failed or stopped.
    pub ok: bool,
}

/// The session, as far as the request cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionNow {
    /// A running turn, a pending approval or question, queued messages, or a
    /// turn waiting out a plan limit.
    pub busy: bool,
    pub last_turn: Option<TurnEnd>,
}

/// What [`next`] wants done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The run to save; the same as before when nothing changed.
    pub run: AutoFixRun,
    /// `run` is [`AutoFixPhase::Sending`]: save it, send, then save
    /// [`sent`] of it.
    pub send: bool,
    /// The decision needs a read of the checks newer than the one it had.
    pub read: bool,
}

/// The run once its request went out.
pub fn sent(run: &AutoFixRun, now_ms: i64) -> AutoFixRun {
    let mut run = run.clone();
    if let AutoFixPhase::Sending { head, .. } = &run.phase {
        run.phase = AutoFixPhase::Fixing {
            head: head.clone(),
            sent_at_ms: now_ms,
        };
    }
    run
}

pub fn paused(run: &AutoFixRun, reason: PauseReason, now_ms: i64) -> AutoFixRun {
    AutoFixRun {
        phase: AutoFixPhase::Paused {
            reason,
            at_ms: now_ms,
        },
        ..run.clone()
    }
}

/// The next step for an open pull request whose switch is on with
/// `generation`. `run` is what was saved, if anything; `seen` the latest read
/// of its checks, if any.
pub fn next(
    run: Option<&AutoFixRun>,
    generation: i64,
    seen: Option<&Observation>,
    session: SessionNow,
    now_ms: i64,
) -> Step {
    let run = match run {
        Some(run) if run.generation == generation => run.clone(),
        _ => AutoFixRun::fresh(generation),
    };
    let stay = |run: AutoFixRun| Step {
        run,
        send: false,
        read: false,
    };
    match run.phase.clone() {
        AutoFixPhase::Paused { .. } => stay(run),
        AutoFixPhase::Sending { .. } => stay(paused(&run, PauseReason::SendUnknown, now_ms)),
        AutoFixPhase::Fixing { head, sent_at_ms } => {
            let ended = session.last_turn.filter(|turn| turn.at_ms >= sent_at_ms);
            let Some(turn) = ended.filter(|_| !session.busy) else {
                if !session.busy && ended.is_none() && now_ms - sent_at_ms >= START_GRACE_MS {
                    return stay(paused(&run, PauseReason::SendUnknown, now_ms));
                }
                return stay(run);
            };
            if !turn.ok {
                return stay(paused(&run, PauseReason::TurnFailed, now_ms));
            }
            // Only a read made after the turn ended knows whether it pushed.
            let Some(seen) = seen.filter(|seen| seen.read_at_ms >= turn.at_ms) else {
                return Step {
                    run,
                    send: false,
                    read: true,
                };
            };
            match seen.checks {
                Checks::Passed => stay(reset(run)),
                Checks::Failed if seen.head == head => {
                    stay(paused(&run, PauseReason::NoPush, now_ms))
                }
                Checks::Failed => ask(run, seen, session, now_ms),
                Checks::Running | Checks::None => stay(run),
            }
        }
        AutoFixPhase::Watching | AutoFixPhase::Waiting { .. } => {
            let Some(seen) = seen else {
                return stay(run);
            };
            match seen.checks {
                Checks::Passed => stay(reset(run)),
                Checks::Failed if run.asked_head.as_deref() == Some(seen.head.as_str()) => {
                    stay(run)
                }
                Checks::Failed => ask(run, seen, session, now_ms),
                Checks::Running | Checks::None => match &run.phase {
                    AutoFixPhase::Waiting { head } if *head != seen.head => stay(AutoFixRun {
                        phase: AutoFixPhase::Watching,
                        ..run
                    }),
                    _ => stay(run),
                },
            }
        }
    }
}

/// The checks passed: the count starts again.
fn reset(run: AutoFixRun) -> AutoFixRun {
    AutoFixRun {
        attempts: 0,
        phase: AutoFixPhase::Watching,
        ..run
    }
}

/// The checks failed on a head not asked about yet.
fn ask(run: AutoFixRun, seen: &Observation, session: SessionNow, now_ms: i64) -> Step {
    let step = |run, send| Step {
        run,
        send,
        read: false,
    };
    if run.attempts >= MAX_ATTEMPTS {
        return step(paused(&run, PauseReason::OutOfAttempts, now_ms), false);
    }
    if session.busy {
        return step(
            AutoFixRun {
                phase: AutoFixPhase::Waiting {
                    head: seen.head.clone(),
                },
                ..run
            },
            false,
        );
    }
    step(
        AutoFixRun {
            attempts: run.attempts + 1,
            asked_head: Some(seen.head.clone()),
            phase: AutoFixPhase::Sending {
                head: seen.head.clone(),
                at_ms: now_ms,
            },
            ..run
        },
        true,
    )
}

/// The message the session gets.
pub fn request(
    url: &str,
    branch: &str,
    head: &str,
    failed: &[FailedCheck],
    attempt: u32,
) -> String {
    let short = head.get(..7).unwrap_or(head);
    let mut text = format!(
        "The checks on this session’s pull request failed: {url} (commit {short}).\n\nFailed checks:\n"
    );
    for check in failed.iter().take(LISTED_CHECKS) {
        if check.link.is_empty() {
            text.push_str(&format!("- {}\n", check.name));
        } else {
            text.push_str(&format!("- {}: {}\n", check.name, check.link));
        }
    }
    if failed.len() > LISTED_CHECKS {
        text.push_str(&format!("- and {} more\n", failed.len() - LISTED_CHECKS));
    }
    if failed.is_empty() {
        text.push_str("- see `gh pr checks`\n");
    }
    let branch = if branch.trim().is_empty() {
        "the pull request’s branch".to_owned()
    } else {
        format!("the pull request’s branch, `{}`", branch.trim())
    };
    text.push_str(&format!(
        "\nRead the failing logs (`gh pr checks {url}`, then `gh run view <run id> --log-failed`), \
         find the cause and fix it. Then commit the fix and push it to {branch}, so the checks run \
         again.\n\n\
         Never merge the pull request, never force-push, and never make a check pass by skipping, \
         disabling or weakening it. If the failure has nothing to do with this change, or you \
         can’t fix it, say why and stop without pushing.\n\n\
         (Halterio sent this because “Fix failing checks” is on for this pull request. Attempt \
         {attempt} of {MAX_ATTEMPTS}.)"
    ));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const D: &str = "dddddddddddddddddddddddddddddddddddddddd";

    fn seen(head: &str, checks: Checks, read_at_ms: i64) -> Observation {
        Observation {
            head: head.into(),
            checks,
            read_at_ms,
        }
    }

    fn idle() -> SessionNow {
        SessionNow::default()
    }

    fn busy() -> SessionNow {
        SessionNow {
            busy: true,
            last_turn: None,
        }
    }

    fn ended(at_ms: i64, ok: bool) -> SessionNow {
        SessionNow {
            busy: false,
            last_turn: Some(TurnEnd { at_ms, ok }),
        }
    }

    /// Feed `next` and keep what it saves, as the host does: a send goes out
    /// at once.
    struct Host {
        run: Option<AutoFixRun>,
        sent: Vec<String>,
    }

    impl Host {
        fn new() -> Self {
            Self {
                run: None,
                sent: Vec::new(),
            }
        }

        fn step(&mut self, seen: Option<&Observation>, session: SessionNow, now: i64) -> Step {
            let step = next(self.run.as_ref(), 1, seen, session, now);
            self.run = Some(if step.send {
                let AutoFixPhase::Sending { head, .. } = &step.run.phase else {
                    panic!("a send is always Sending");
                };
                self.sent.push(head.clone());
                sent(&step.run, now)
            } else {
                step.run.clone()
            });
            step
        }

        fn phase(&self) -> &AutoFixPhase {
            &self.run.as_ref().unwrap().phase
        }

        fn paused(&self) -> Option<PauseReason> {
            match self.phase() {
                AutoFixPhase::Paused { reason, .. } => Some(*reason),
                _ => None,
            }
        }
    }

    #[test]
    fn it_asks_once_per_head_commit() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        assert_eq!(host.sent, [A]);
        // Every sweep until the turn ends asks nothing more.
        host.step(Some(&seen(A, Checks::Failed, 20)), busy(), 20);
        host.step(Some(&seen(A, Checks::Failed, 30)), busy(), 30);
        assert_eq!(host.sent, [A]);
        // The agent pushed B; its checks run, then fail too.
        host.step(Some(&seen(B, Checks::Running, 50)), ended(40, true), 50);
        assert_eq!(host.sent, [A]);
        host.step(Some(&seen(B, Checks::Failed, 60)), ended(40, true), 60);
        assert_eq!(host.sent, [A, B]);
        assert_eq!(host.run.as_ref().unwrap().attempts, 2);
    }

    #[test]
    fn it_never_asks_while_checks_run_or_before_any_fail() {
        let mut host = Host::new();
        for checks in [Checks::None, Checks::Running, Checks::Passed] {
            let step = host.step(Some(&seen(A, checks, 10)), idle(), 10);
            assert!(!step.send);
        }
        host.step(None, idle(), 10);
        assert!(host.sent.is_empty());
    }

    #[test]
    fn a_busy_session_waits_and_is_asked_once_idle() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), busy(), 10);
        assert_eq!(host.phase(), &AutoFixPhase::Waiting { head: A.into() });
        assert!(host.sent.is_empty());
        host.step(Some(&seen(A, Checks::Failed, 10)), ended(5, true), 20);
        assert_eq!(host.sent, [A]);
    }

    #[test]
    fn a_waiting_request_is_dropped_when_a_new_commit_arrives() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), busy(), 10);
        host.step(Some(&seen(B, Checks::Running, 20)), busy(), 20);
        assert_eq!(host.phase(), &AutoFixPhase::Watching);
        host.step(Some(&seen(B, Checks::Passed, 30)), idle(), 30);
        assert!(host.sent.is_empty());
    }

    #[test]
    fn it_pauses_after_three_tries() {
        let mut host = Host::new();
        let mut now = 0;
        for head in [A, B, C] {
            now += 10;
            host.step(
                Some(&seen(head, Checks::Failed, now)),
                ended(now - 20, true),
                now,
            );
            now += 10;
            // The turn ends; the read after it still sees `head`'s failure
            // until the push lands, which the next round's head stands for.
        }
        assert_eq!(host.sent, [A, B, C]);
        now += 10;
        host.step(
            Some(&seen(D, Checks::Failed, now)),
            ended(now - 5, true),
            now,
        );
        assert_eq!(host.paused(), Some(PauseReason::OutOfAttempts));
        assert_eq!(host.sent.len(), 3);
    }

    #[test]
    fn passing_checks_start_the_count_again() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        host.step(Some(&seen(B, Checks::Failed, 30)), ended(20, true), 30);
        assert_eq!(host.run.as_ref().unwrap().attempts, 2);
        host.step(Some(&seen(C, Checks::Passed, 50)), ended(40, true), 50);
        let run = host.run.clone().unwrap();
        assert_eq!((run.attempts, run.phase), (0, AutoFixPhase::Watching));
        host.step(Some(&seen(D, Checks::Failed, 60)), idle(), 60);
        assert_eq!(host.run.as_ref().unwrap().attempts, 1);
    }

    #[test]
    fn a_turn_that_didnt_push_pauses() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        // A read from before the turn ended can't tell: it asks for a new one.
        let step = host.step(Some(&seen(A, Checks::Failed, 15)), ended(20, true), 21);
        assert!(step.read);
        assert_eq!(host.paused(), None);
        host.step(Some(&seen(A, Checks::Failed, 25)), ended(20, true), 25);
        assert_eq!(host.paused(), Some(PauseReason::NoPush));
        assert_eq!(host.sent, [A]);
    }

    #[test]
    fn a_rerun_on_the_same_commit_that_passes_is_fine() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        host.step(Some(&seen(A, Checks::Running, 25)), ended(20, true), 25);
        assert_eq!(host.paused(), None);
        host.step(Some(&seen(A, Checks::Passed, 35)), ended(20, true), 35);
        assert_eq!(host.phase(), &AutoFixPhase::Watching);
    }

    #[test]
    fn a_failed_turn_pauses() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        host.step(Some(&seen(A, Checks::Failed, 25)), ended(20, false), 25);
        assert_eq!(host.paused(), Some(PauseReason::TurnFailed));
    }

    #[test]
    fn a_turn_from_before_the_request_doesnt_count() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        // The last turn ended before the request went out, and the session
        // hasn't started one yet.
        host.step(Some(&seen(A, Checks::Failed, 20)), ended(5, false), 20);
        assert_eq!(
            host.phase(),
            &AutoFixPhase::Fixing {
                head: A.into(),
                sent_at_ms: 10
            }
        );
    }

    #[test]
    fn a_request_that_never_started_a_turn_pauses() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        host.step(
            Some(&seen(A, Checks::Failed, 20)),
            idle(),
            10 + START_GRACE_MS - 1,
        );
        assert_eq!(host.paused(), None);
        host.step(
            Some(&seen(A, Checks::Failed, 20)),
            idle(),
            10 + START_GRACE_MS,
        );
        assert_eq!(host.paused(), Some(PauseReason::SendUnknown));
    }

    #[test]
    fn a_restart_mid_send_pauses_instead_of_asking_twice() {
        let step = next(None, 1, Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        assert!(step.send);
        // The engine stopped before it could save `sent`: what's on disk is
        // the Sending run.
        let saved = serde_json::to_string(&step.run).unwrap();
        let restored: AutoFixRun = serde_json::from_str(&saved).unwrap();
        let after = next(
            Some(&restored),
            1,
            Some(&seen(A, Checks::Failed, 20)),
            idle(),
            20,
        );
        assert!(!after.send);
        assert!(matches!(
            after.run.phase,
            AutoFixPhase::Paused {
                reason: PauseReason::SendUnknown,
                ..
            }
        ));
    }

    #[test]
    fn a_restart_keeps_the_count_and_the_head_asked_about() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        host.step(Some(&seen(B, Checks::Failed, 30)), ended(20, true), 30);
        let saved = serde_json::to_string(host.run.as_ref().unwrap()).unwrap();
        let mut restarted = Host {
            run: Some(serde_json::from_str(&saved).unwrap()),
            sent: Vec::new(),
        };
        // The same failure read again after the restart asks nothing.
        restarted.step(Some(&seen(B, Checks::Failed, 40)), busy(), 40);
        assert!(restarted.sent.is_empty());
        assert_eq!(restarted.run.as_ref().unwrap().attempts, 2);
    }

    #[test]
    fn paused_stays_paused_until_the_switch_turns_on_again() {
        let mut host = Host::new();
        host.step(Some(&seen(A, Checks::Failed, 10)), idle(), 10);
        host.step(Some(&seen(A, Checks::Failed, 25)), ended(20, false), 25);
        host.step(Some(&seen(B, Checks::Failed, 35)), ended(20, true), 35);
        host.step(Some(&seen(B, Checks::Passed, 45)), ended(20, true), 45);
        assert_eq!(host.paused(), Some(PauseReason::TurnFailed));
        // Resuming is a new generation: a fresh count, and it asks again.
        let step = next(
            host.run.as_ref(),
            2,
            Some(&seen(B, Checks::Failed, 50)),
            idle(),
            50,
        );
        assert!(step.send);
        assert_eq!(step.run.attempts, 1);
    }

    #[test]
    fn checks_are_failed_only_once_all_have_finished() {
        let check = |name: &str, conclusion: &str, status: &str| ChangeRequestCheck {
            name: name.into(),
            conclusion: conclusion.into(),
            status: status.into(),
            details_url: format!("https://github.com/acme/app/actions/runs/1/job/{name}"),
            ..Default::default()
        };
        let lint = check("lint", "FAILURE", "COMPLETED");
        let test = check("test", "", "IN_PROGRESS");
        let build = check("build", "SUCCESS", "COMPLETED");
        assert_eq!(Checks::of(&[]), Checks::None);
        assert_eq!(Checks::of(&[lint.clone(), test.clone()]), Checks::Running);
        assert_eq!(Checks::of(&[lint.clone(), build.clone()]), Checks::Failed);
        assert_eq!(Checks::of(&[build.clone(), test]), Checks::Running);
        assert_eq!(Checks::of(&[build.clone()]), Checks::Passed);
        let status = ChangeRequestCheck {
            context: "ci/legacy".into(),
            state: "ERROR".into(),
            target_url: "https://ci.example/1".into(),
            ..Default::default()
        };
        assert_eq!(Checks::of(&[build, status.clone()]), Checks::Failed);
        assert_eq!(
            failed_checks(&[lint, status]),
            [
                FailedCheck {
                    name: "lint".into(),
                    link: "https://github.com/acme/app/actions/runs/1/job/lint".into()
                },
                FailedCheck {
                    name: "ci/legacy".into(),
                    link: "https://ci.example/1".into()
                },
            ]
        );
    }

    #[test]
    fn the_request_names_the_checks_and_the_rules() {
        let failed = [FailedCheck {
            name: "lint".into(),
            link: "https://github.com/acme/app/actions/runs/1".into(),
        }];
        let text = request(
            "https://github.com/acme/app/pull/12",
            "feat/x",
            A,
            &failed,
            2,
        );
        assert!(text.contains("- lint: https://github.com/acme/app/actions/runs/1"));
        assert!(text.contains("commit aaaaaaa"));
        assert!(text.contains("push it to the pull request’s branch, `feat/x`"));
        for rule in ["Never merge", "never force-push", "skipping, disabling"] {
            assert!(text.contains(rule), "{rule}");
        }
        assert!(text.contains("Attempt 2 of 3"));
        let many: Vec<_> = (0..12)
            .map(|n| FailedCheck {
                name: format!("job {n}"),
                link: String::new(),
            })
            .collect();
        let text = request("https://github.com/acme/app/pull/12", "", A, &many, 1);
        assert!(text.contains("- job 9\n- and 2 more"));
    }

    fn link(linked_at_ms: i64) -> SessionPullRequest {
        SessionPullRequest {
            session_id: "c".into(),
            url: "https://github.com/Acme/App/pull/12".into(),
            source: crate::session_pull_requests::PullRequestLinkSource::Created,
            linked_at_ms,
            summary: None,
        }
    }

    #[test]
    fn the_default_covers_pull_requests_linked_after_it_was_turned_on() {
        let mut preferences = AutoFixCiPreferences::default();
        assert_eq!(preferences.status(&link(5)), AutoFixStatus::Off);
        preferences.on = true;
        preferences.on_since_ms = 10;
        assert!(!preferences.is_on(&link(5)));
        assert_eq!(preferences.generation(&link(10)), Some(10));

        // Its own answer wins either way, matched however the URL is spelled.
        preferences.links.push(PullRequestAutoFix {
            session_id: "c".into(),
            url: "https://github.com/acme/app/pull/12".into(),
            on: Some(true),
            since_ms: 7,
            run: None,
        });
        assert_eq!(preferences.generation(&link(5)), Some(7));
        preferences.links[0].on = Some(false);
        assert!(!preferences.is_on(&link(20)));
    }

    #[test]
    fn the_status_reads_the_run_of_the_current_switch() {
        let mut preferences = AutoFixCiPreferences {
            links: vec![PullRequestAutoFix {
                session_id: "c".into(),
                url: "https://github.com/acme/app/pull/12".into(),
                on: Some(true),
                since_ms: 7,
                run: Some(AutoFixRun {
                    generation: 7,
                    attempts: 2,
                    asked_head: Some(A.into()),
                    phase: AutoFixPhase::Fixing {
                        head: A.into(),
                        sent_at_ms: 1,
                    },
                }),
            }],
            ..Default::default()
        };
        assert_eq!(
            preferences.status(&link(1)),
            AutoFixStatus::Fixing { attempt: 2 }
        );
        preferences.links[0].run.as_mut().unwrap().phase = AutoFixPhase::Paused {
            reason: PauseReason::NoPush,
            at_ms: 2,
        };
        assert_eq!(
            preferences.status(&link(1)),
            AutoFixStatus::Paused(PauseReason::NoPush)
        );
        // Turned off and on again: the old run is over.
        preferences.links[0].since_ms = 9;
        assert_eq!(preferences.status(&link(1)), AutoFixStatus::Watching);
    }

    #[test]
    fn an_engine_without_the_setting_reads_as_off() {
        let preferences: AutoFixCiPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(preferences, AutoFixCiPreferences::default());
        let reason: PauseReason = serde_json::from_str("\"somethingNew\"").unwrap();
        assert_eq!(reason, PauseReason::Unknown);
    }
}
