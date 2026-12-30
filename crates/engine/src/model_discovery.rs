//! When an agent is asked for its models (DAN-152).
//!
//! Asking one starts its CLI, often with helpers of its own, and an app asks for every agent it
//! offers at once. So a saved list ([`crate::model_catalogs`]) is reused for [`FRESH`]; at most
//! [`AT_ONCE`] agents are asked at a time; requests for the same list share one answer; and an
//! agent that couldn't answer is left alone for a while. A list is known by its agent, binary,
//! version, account and settings (`ModelContext::hash`), so changing any of them asks again, and
//! so does a sign-in ([`credentials_changed`]): some agents keep theirs in the system's
//! credential store, where the hash can't see it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use halterio_harness::{CatalogFailure, CatalogFailureCode, Harness, ModelCatalog, ModelContext};
use halterio_proto::HarnessId;

/// How long a list an agent gave is used without asking again.
pub(crate) const FRESH: Duration = Duration::from_secs(30 * 60);
/// Agents asked at the same time.
const AT_ONCE: usize = 2;
/// Waits after each failure in a row, for whoever loads lists ahead of time.
const RETRY: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(10 * 60),
];
/// The same for somebody who has the picker open and looks at the failure. Short of the six
/// seconds over which the app asks OpenCode again by itself, for its slow first starts.
const OPENED_RETRY: Duration = Duration::from_secs(5);
/// And at a missing sign-in, which may have been made up for in a terminal.
const OPENED_SIGN_IN_RETRY: Duration = Duration::from_secs(60);

/// Why a list is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// Ahead of time: an older saved list answers at once and is renewed behind it.
    Prefetch,
    /// Somebody opened the picker: an older list is renewed first.
    Opened,
    /// Somebody asked for a new list.
    Refresh,
}

/// What to do about a request.
#[derive(Debug, Clone)]
pub(crate) enum Plan {
    /// The saved list is recent enough.
    Saved,
    /// Not now: what the agent said last time still stands.
    Failed(CatalogFailure),
    /// Ask the agent. `wait`: the saved list, if there is one, isn't good enough meanwhile.
    Discover { wait: bool },
}

#[derive(Debug, Clone)]
pub(crate) enum Outcome {
    Listed(ModelCatalog),
    Failed(CatalogFailure),
    /// The login or the binary changed while the agent was answering.
    Changed,
}

type Running = Shared<BoxFuture<'static, Outcome>>;

#[derive(Debug, Clone)]
struct Failed {
    harness: HarnessId,
    failure: CatalogFailure,
    at: Instant,
    in_a_row: usize,
}

#[derive(Default)]
struct Entry {
    /// The sign-in count ([`Book::sign_ins`]) the fields below belong to.
    sign_ins: u64,
    running: Option<(u64, Running)>,
    listed: bool,
    failed: Option<Failed>,
}

impl Entry {
    fn failed(&mut self, harness: HarnessId, failure: CatalogFailure) {
        self.listed = false;
        self.failed = Some(Failed {
            harness,
            failure,
            at: Instant::now(),
            in_a_row: self.failed.take().map_or(0, |failed| failed.in_a_row) + 1,
        });
    }
}

#[derive(Default)]
struct Book {
    /// By the saved list's path, which has the context's hash in it.
    lists: HashMap<PathBuf, Entry>,
    sign_ins: HashMap<HarnessId, u64>,
}

static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(Mutex::default);
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(AT_ONCE);

fn book() -> MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Somebody signed in to `harness`, or picked another of its accounts: nothing it said before
/// says anything about now.
pub(crate) fn credentials_changed(harness: HarnessId) {
    *book().sign_ins.entry(harness).or_default() += 1;
}

/// `harness` finished a turn, so it is signed in: made up for in a terminal, for one, where
/// neither the hash nor [`credentials_changed`] may tell. Phones and the web app have no other
/// way to get its list then. Agents with several accounts are left out: a turn says nothing about
/// the others, and their hash names the login.
pub(crate) fn worked(harness: HarnessId) {
    if halterio_proto::runs_accounts_side_by_side(harness) {
        return;
    }
    for entry in book().lists.values_mut() {
        if entry.failed.as_ref().is_some_and(|failed| {
            failed.harness == harness && failed.failure.code == CatalogFailureCode::AuthRequired
        }) {
            entry.failed = None;
        }
    }
}

/// `saved`: the age of the saved list.
pub(crate) fn plan(path: &Path, harness: HarnessId, ask: Ask, saved: Option<Duration>) -> Plan {
    let book = book();
    let sign_ins = book.sign_ins.get(&harness).copied().unwrap_or(0);
    let entry = book
        .lists
        .get(path)
        .filter(|entry| entry.sign_ins == sign_ins);
    // Saved before a sign-in of this run of the engine: it can be another plan's.
    let outdated = sign_ins != 0 && !entry.is_some_and(|entry| entry.listed);
    decide(
        ask,
        saved,
        outdated,
        entry.and_then(|entry| entry.failed.as_ref()),
        Instant::now(),
    )
}

fn decide(
    ask: Ask,
    saved: Option<Duration>,
    outdated: bool,
    failed: Option<&Failed>,
    now: Instant,
) -> Plan {
    if ask == Ask::Refresh {
        return Plan::Discover { wait: true };
    }
    if saved.is_some_and(|age| age < FRESH) && !outdated {
        return Plan::Saved;
    }
    if let Some(failed) = failed
        && retry_after(failed, ask).is_none_or(|wait| now < failed.at + wait)
    {
        return Plan::Failed(failed.failure.clone());
    }
    Plan::Discover {
        wait: ask == Ask::Opened || outdated || saved.is_none(),
    }
}

/// `None`: not until the credentials change.
fn retry_after(failed: &Failed, ask: Ask) -> Option<Duration> {
    let signed_out = failed.failure.code == CatalogFailureCode::AuthRequired;
    match ask {
        Ask::Refresh => Some(Duration::ZERO),
        Ask::Opened if signed_out => Some(OPENED_SIGN_IN_RETRY),
        Ask::Opened => Some(OPENED_RETRY),
        Ask::Prefetch if signed_out => None,
        Ask::Prefetch => Some(RETRY[failed.in_a_row.min(RETRY.len()) - 1]),
    }
}

/// Ask `harness` for its models, or join whoever is asking for the same list already. It goes on
/// when nobody waits any more, and `keep` (the lease against an update) lives as long as it does.
/// `store` runs once with the answer, before anybody gets it.
pub(crate) fn discover<K: Send + 'static>(
    path: &Path,
    harness: Arc<dyn Harness>,
    context: ModelContext,
    keep: K,
    store: impl FnOnce(&Outcome) + Send + 'static,
) -> Running {
    let id = harness.id();
    let mut book = book();
    let sign_ins = book.sign_ins.get(&id).copied().unwrap_or(0);
    let entry = book.lists.entry(path.to_path_buf()).or_default();
    // Asked before a sign-in: its answer is about the login before.
    let earlier = match &entry.running {
        Some((asked, running)) if *asked == sign_ins && running.peek().is_none() => {
            return running.clone();
        }
        Some((_, running)) => Some(running.clone()),
        None => None,
    };
    let key = path.to_path_buf();
    let task = tokio::spawn(async move {
        let _keep = keep;
        if let Some(earlier) = earlier {
            earlier.await;
        }
        let outcome = {
            let _slot = SLOTS.acquire().await;
            // Forced: whether to ask was decided here, not by the adapter's own cooldown.
            let result = harness.model_catalog(true).await;
            if !crate::model_catalogs::unchanged(harness.as_ref(), &context) {
                Outcome::Changed
            } else {
                match result {
                    Ok(catalog) => Outcome::Listed(catalog),
                    Err(error) => Outcome::Failed(error.into()),
                }
            }
        };
        store(&outcome);
        finish(&key, id, sign_ins, &outcome);
        outcome
    });
    let running = async move {
        task.await.unwrap_or_else(|error| {
            Outcome::Failed(CatalogFailure {
                code: CatalogFailureCode::Failed,
                message: format!("model discovery task failed: {error}"),
            })
        })
    }
    .boxed()
    .shared();
    entry.running = Some((sign_ins, running.clone()));
    running
}

fn finish(path: &Path, harness: HarnessId, sign_ins: u64, outcome: &Outcome) {
    let mut book = book();
    let Some(entry) = book.lists.get_mut(path) else {
        return;
    };
    if entry
        .running
        .as_ref()
        .is_some_and(|(asked, _)| *asked == sign_ins)
    {
        entry.running = None;
    }
    if entry.sign_ins != sign_ins {
        entry.failed = None;
        entry.sign_ins = sign_ins;
    }
    match outcome {
        Outcome::Listed(catalog) if catalog.source == "live" => {
            entry.listed = true;
            entry.failed = None;
        }
        // Its adapter stood in with the last list it had: the agent didn't answer.
        Outcome::Listed(_) => entry.failed(
            harness,
            CatalogFailure {
                code: CatalogFailureCode::Failed,
                message: "the agent didn’t answer; its last list stands".into(),
            },
        ),
        Outcome::Failed(failure) => entry.failed(harness, failure.clone()),
        // Whoever waits asks again, as the account it is now.
        Outcome::Changed => {
            if entry.running.is_none() && !entry.listed && entry.failed.is_none() {
                book.lists.remove(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(code: CatalogFailureCode, in_a_row: usize, at: Instant) -> Failed {
        Failed {
            harness: HarnessId::Mock,
            failure: CatalogFailure {
                code,
                message: "no".into(),
            },
            at,
            in_a_row,
        }
    }

    #[test]
    fn a_saved_list_is_reused_until_it_is_old_or_a_sign_in_outdates_it() {
        let now = Instant::now();
        let old = FRESH + Duration::from_secs(1);
        let plan = |ask, saved, outdated| decide(ask, saved, outdated, None, now);
        let recent = Some(Duration::from_secs(60));
        for ask in [Ask::Prefetch, Ask::Opened] {
            assert!(matches!(plan(ask, recent, false), Plan::Saved), "{ask:?}");
            assert!(matches!(
                plan(ask, recent, true),
                Plan::Discover { wait: true }
            ));
            assert!(matches!(
                plan(ask, None, false),
                Plan::Discover { wait: true }
            ));
        }
        assert!(matches!(
            plan(Ask::Prefetch, Some(old), false),
            Plan::Discover { wait: false }
        ));
        assert!(matches!(
            plan(Ask::Opened, Some(old), false),
            Plan::Discover { wait: true }
        ));
        assert!(matches!(
            plan(Ask::Refresh, recent, false),
            Plan::Discover { wait: true }
        ));
    }

    #[test]
    fn a_missing_sign_in_is_not_asked_about_ahead_of_time_again() {
        let now = Instant::now();
        let later = |seconds| now + Duration::from_secs(seconds);
        let signed_out = failed(CatalogFailureCode::AuthRequired, 1, now);
        let plan = |ask, at| decide(ask, None, false, Some(&signed_out), at);
        assert!(matches!(
            plan(Ask::Prefetch, later(86_400)),
            Plan::Failed(_)
        ));
        assert!(matches!(plan(Ask::Opened, later(30)), Plan::Failed(_)));
        assert!(matches!(
            plan(Ask::Opened, later(61)),
            Plan::Discover { .. }
        ));
        assert!(matches!(plan(Ask::Refresh, now), Plan::Discover { .. }));
    }

    #[test]
    fn other_failures_wait_longer_each_time_up_to_ten_minutes() {
        let now = Instant::now();
        for (in_a_row, wait) in [(1, 5), (2, 30), (3, 120), (4, 600), (40, 600)] {
            let offline = failed(CatalogFailureCode::Failed, in_a_row, now);
            let plan = |ask, seconds| {
                decide(
                    ask,
                    None,
                    false,
                    Some(&offline),
                    now + Duration::from_secs(seconds),
                )
            };
            assert!(matches!(plan(Ask::Prefetch, wait - 1), Plan::Failed(_)));
            assert!(matches!(plan(Ask::Prefetch, wait), Plan::Discover { .. }));
            assert!(matches!(plan(Ask::Opened, 4), Plan::Failed(_)));
            // The app's own second retry (`Pickers::ensure_models`).
            assert!(matches!(plan(Ask::Opened, 6), Plan::Discover { .. }));
        }
    }
}
